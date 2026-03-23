use anyhow::{Context, Result};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tracing::{debug, error, info, warn};

use crate::config::Config;
use crate::server::{handle_request, AppState};
use crate::types::Request;

/// Start Unix socket server with a shared AppState (daemon mode)
pub async fn start_with_state(config: Config, state: Arc<AppState>) -> Result<()> {
    let socket_path = config.socket_path.clone();

    // Remove existing socket if present
    if socket_path.exists() {
        std::fs::remove_file(&socket_path)?;
    }

    let listener = UnixListener::bind(&socket_path).context("Failed to bind Unix socket")?;

    // Restrict socket access to the owner only (0600).
    std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))
        .context("Failed to set socket permissions")?;

    info!("Unix socket server listening on {}", socket_path.display());

    loop {
        match listener.accept().await {
            Ok((stream, _addr)) => {
                let state = state.clone();
                tokio::spawn(async move {
                    if let Err(e) = handle_connection(stream, state).await {
                        error!("Connection error: {}", e);
                    }
                });
            }
            Err(e) => {
                error!("Accept error: {}", e);
            }
        }
    }
}

async fn handle_connection(mut stream: UnixStream, state: Arc<AppState>) -> Result<()> {
    loop {
        // Read length prefix (4 bytes, big-endian)
        let mut len_buf = [0u8; 4];
        match stream.read_exact(&mut len_buf).await {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                debug!("Client disconnected");
                return Ok(());
            }
            Err(e) => {
                return Err(e.into());
            }
        }

        let len = u32::from_be_bytes(len_buf) as usize;

        // Guard against excessively large frames
        const MAX_FRAME_SIZE: usize = 10 * 1024 * 1024; // 10 MB
        if len > MAX_FRAME_SIZE {
            warn!("Frame too large: {} bytes, max {}", len, MAX_FRAME_SIZE);
            return Err(anyhow::anyhow!(
                "Frame size {} exceeds maximum {}",
                len,
                MAX_FRAME_SIZE
            ));
        }

        // Read message
        let mut msg_buf = vec![0u8; len];
        stream.read_exact(&mut msg_buf).await?;

        // Deserialize request
        let request: Request =
            rmp_serde::from_slice(&msg_buf).context("Failed to deserialize request")?;

        debug!("Received request: {} {}", request.method, request.path);

        // Handle request
        let response = handle_request(state.clone(), request).await;

        // Serialize response as named map (not compact array) so Lua/msgpack
        // clients can access fields by name (response.id, response.status, etc.)
        let response_data =
            rmp_serde::to_vec_named(&response).context("Failed to serialize response")?;

        // Write length prefix
        let len_bytes = (response_data.len() as u32).to_be_bytes();
        stream.write_all(&len_bytes).await?;

        // Write response
        stream.write_all(&response_data).await?;

        debug!("Sent response: {} bytes", response_data.len());
    }
}

/// Send a length-prefixed MessagePack request and read back the response.
/// Used in tests.
#[cfg(test)]
async fn send_request(stream: &mut UnixStream, req: &Request) -> crate::types::Response {
    let data = rmp_serde::to_vec(req).unwrap();
    let len = (data.len() as u32).to_be_bytes();
    stream.write_all(&len).await.unwrap();
    stream.write_all(&data).await.unwrap();

    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).await.unwrap();
    let resp_len = u32::from_be_bytes(len_buf) as usize;

    let mut resp_buf = vec![0u8; resp_len];
    stream.read_exact(&mut resp_buf).await.unwrap();

    rmp_serde::from_slice(&resp_buf).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use tokio::net::UnixStream;

    use crate::airtable::RateLimiter;
    use crate::cache::CacheManager;
    use crate::testing::test_config;
    use crate::types::Request;

    async fn spawn_server(dir: &std::path::Path) -> std::path::PathBuf {
        let config = test_config(dir);
        let socket_path = config.socket_path.clone();

        let cache = Arc::new(CacheManager::new(config.clone()).unwrap());
        let rate_limiter = Arc::new(RateLimiter::new(
            config.global_rate_per_second,
            config.per_base_rate_per_second,
        ));
        let airtable = Arc::new(
            crate::airtable::AirtableClient::new(config.api_key.clone(), rate_limiter).unwrap(),
        );
        let state = Arc::new(AppState {
            cache,
            airtable,
            config: config.clone(),
        });

        tokio::spawn(async move {
            start_with_state(config, state).await.unwrap();
        });

        // Give the server a moment to bind
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        socket_path
    }

    #[tokio::test]
    async fn test_unix_health_request() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();

        let socket_path = spawn_server(dir.path()).await;

        let mut stream = UnixStream::connect(&socket_path).await.unwrap();

        let req = Request {
            id: Some("test-1".to_string()),
            method: "GET".to_string(),
            path: "/_local/health".to_string(),
            body: None,
            headers: Default::default(),
        };

        let resp = send_request(&mut stream, &req).await;

        assert_eq!(resp.status, 200);
        assert_eq!(resp.body["status"], "ok");
        assert_eq!(resp.id, Some("test-1".to_string()));
    }

    #[tokio::test]
    async fn test_unix_set_then_get_records() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();

        let socket_path = spawn_server(dir.path()).await;

        let mut stream = UnixStream::connect(&socket_path).await.unwrap();

        // SET
        let records = serde_json::json!([
            {"id": "rec1", "fields": {"Name": "Alice"}, "createdTime": "2024-01-01T00:00:00.000Z"}
        ]);
        let set_req = Request {
            id: Some("set-1".to_string()),
            method: "POST".to_string(),
            path: "/_local/cache/bases/appSOCKET/tables/tblSOCKET".to_string(),
            body: Some(serde_json::json!({"records": records, "ttl": 3600})),
            headers: Default::default(),
        };
        let set_resp = send_request(&mut stream, &set_req).await;
        assert_eq!(set_resp.status, 200);
        assert_eq!(set_resp.body["success"], true);

        // Small delay for async L2 write
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        // GET
        let get_req = Request {
            id: Some("get-1".to_string()),
            method: "GET".to_string(),
            path: "/v0/appSOCKET/tblSOCKET".to_string(),
            body: None,
            headers: Default::default(),
        };
        let get_resp = send_request(&mut stream, &get_req).await;
        assert_eq!(get_resp.status, 200);
        assert_eq!(get_resp.body["records"].as_array().unwrap().len(), 1);
        assert_eq!(get_resp.body["records"][0]["id"], "rec1");
    }

    #[tokio::test]
    async fn test_unix_stats_request() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();

        let socket_path = spawn_server(dir.path()).await;

        let mut stream = UnixStream::connect(&socket_path).await.unwrap();

        let req = Request {
            id: None,
            method: "GET".to_string(),
            path: "/_local/stats".to_string(),
            body: None,
            headers: Default::default(),
        };

        let resp = send_request(&mut stream, &req).await;
        assert_eq!(resp.status, 200);
        assert!(resp.body.get("l1").is_some());
        assert!(resp.body.get("l2").is_some());
        assert!(resp.body.get("hit_rate").is_some());
    }

    #[tokio::test]
    async fn test_unix_clear_request() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();

        let socket_path = spawn_server(dir.path()).await;

        let mut stream = UnixStream::connect(&socket_path).await.unwrap();

        let req = Request {
            id: None,
            method: "POST".to_string(),
            path: "/_local/cache/clear".to_string(),
            body: Some(serde_json::json!({"scope": "all"})),
            headers: Default::default(),
        };

        let resp = send_request(&mut stream, &req).await;
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body["success"], true);
    }
}
