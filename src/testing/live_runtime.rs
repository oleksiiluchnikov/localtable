use anyhow::{Context, Result};
use reqwest::Method;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UnixStream};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use crate::adapters::{
    airtable::Record,
    http,
    unix::{
        self,
        protocol::{Request, Response, ResponseBody},
    },
};
use crate::application::{build_cache_key, AppState, ParsedQueryParams};

use super::test_config;

const DEFAULT_TTL_SECONDS: u32 = 3600;
const READY_POLL_ATTEMPTS: usize = 80;
const READY_POLL_DELAY: Duration = Duration::from_millis(25);

pub struct PreparedLiveRuntime {
    base_url: String,
    http_client: reqwest::Client,
    http_task: JoinHandle<()>,
    socket_path: PathBuf,
    state: Arc<AppState>,
    temp_dir: PathBuf,
    unix_stream: Mutex<Option<UnixStream>>,
    unix_task: JoinHandle<()>,
}

#[derive(Debug, Clone)]
pub struct TransportResponse {
    pub body: Value,
    pub encoded_len: usize,
    pub status: u16,
}

#[derive(Debug, Clone)]
pub struct TransportSummary {
    pub encoded_len: usize,
    pub record_count: usize,
    pub status: u16,
}

pub async fn prepare_live_runtime() -> Result<PreparedLiveRuntime> {
    let temp_dir = create_unique_temp_dir()?;
    let config = test_config(&temp_dir);
    let state = Arc::new(AppState::new(config.clone())?);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .context("failed to bind live benchmark listener")?;
    let port = listener
        .local_addr()
        .context("missing live benchmark listener address")?
        .port();
    let base_url = format!("http://127.0.0.1:{port}");

    let http_state = state.clone();
    let http_task = tokio::spawn(async move {
        let _ = http::serve_listener(http_state, listener).await;
    });

    let unix_state = state.clone();
    let unix_config = config.clone();
    let unix_task = tokio::spawn(async move {
        let _ = unix::serve(unix_config.socket_path, unix_state).await;
    });

    let runtime = PreparedLiveRuntime {
        base_url,
        http_client: reqwest::Client::new(),
        http_task,
        socket_path: config.socket_path.clone(),
        state,
        temp_dir,
        unix_stream: Mutex::new(None),
        unix_task,
    };
    runtime.wait_until_ready().await?;
    runtime.ensure_unix_stream_connected().await?;
    Ok(runtime)
}

impl PreparedLiveRuntime {
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub async fn http_json(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<TransportResponse> {
        let url = format!("{}{}", self.base_url, path);
        let mut request = self.http_client.request(method, url);
        if let Some(body) = body {
            request = request.json(&body);
        }

        let response = request.send().await?;
        let status = response.status().as_u16();
        let bytes = response.bytes().await?;
        let body = if bytes.is_empty() {
            serde_json::json!({})
        } else {
            serde_json::from_slice(&bytes)?
        };

        Ok(TransportResponse {
            body,
            encoded_len: bytes.len(),
            status,
        })
    }

    pub async fn http_summary(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<TransportSummary> {
        let response = self.http_json(method, path, body).await?;
        Ok(TransportSummary {
            encoded_len: response.encoded_len,
            record_count: count_records_in_json(&response.body),
            status: response.status,
        })
    }

    pub async fn seed_cached_records(
        &self,
        base_id: &str,
        table_id: &str,
        params: &ParsedQueryParams,
        records: Vec<Record>,
    ) -> Result<()> {
        let cache_key = build_cache_key(base_id, table_id, params);
        let encoded = rmp_serde::to_vec(&records)?;
        self.state
            .cache
            .set(cache_key, encoded, DEFAULT_TTL_SECONDS)
            .await
    }

    pub async fn unix_request(&self, request: Request) -> Result<TransportResponse> {
        let (response, encoded_len) = self.send_unix_request(&request).await?;
        Ok(TransportResponse {
            body: response.body.into_json_value()?,
            encoded_len,
            status: response.status,
        })
    }

    pub async fn unix_summary(&self, request: Request) -> Result<TransportSummary> {
        let (response, encoded_len) = self.send_unix_request(&request).await?;
        Ok(TransportSummary {
            encoded_len,
            record_count: count_records_in_body(&response.body),
            status: response.status,
        })
    }

    pub async fn unix_request_isolated(&self, request: Request) -> Result<TransportResponse> {
        let (response, encoded_len) = self.send_unix_request_isolated(&request).await?;
        Ok(TransportResponse {
            body: response.body.into_json_value()?,
            encoded_len,
            status: response.status,
        })
    }

    pub async fn unix_summary_isolated(&self, request: Request) -> Result<TransportSummary> {
        let (response, encoded_len) = self.send_unix_request_isolated(&request).await?;
        Ok(TransportSummary {
            encoded_len,
            record_count: count_records_in_body(&response.body),
            status: response.status,
        })
    }

    async fn ensure_unix_stream_connected(&self) -> Result<()> {
        let mut stream = self.unix_stream.lock().await;
        if stream.is_none() {
            *stream = Some(self.connect_unix_stream().await?);
        }
        Ok(())
    }

    async fn connect_unix_stream(&self) -> Result<UnixStream> {
        UnixStream::connect(&self.socket_path)
            .await
            .with_context(|| {
                format!(
                    "failed to connect to live benchmark socket {}",
                    self.socket_path.display()
                )
            })
    }

    async fn send_unix_request(&self, request: &Request) -> Result<(Response, usize)> {
        let mut stream = self.unix_stream.lock().await;
        if stream.is_none() {
            *stream = Some(self.connect_unix_stream().await?);
        }

        let result = match stream.as_mut() {
            Some(stream) => send_request_on_stream(stream, request).await,
            None => unreachable!("unix stream should be connected"),
        };

        if result.is_err() {
            *stream = None;
        }

        result
    }

    async fn send_unix_request_isolated(&self, request: &Request) -> Result<(Response, usize)> {
        let mut stream = self.connect_unix_stream().await?;
        send_request_on_stream(&mut stream, request).await
    }

    async fn wait_until_ready(&self) -> Result<()> {
        self.wait_for_http_health().await?;
        self.wait_for_unix_socket().await?;
        Ok(())
    }

    async fn wait_for_http_health(&self) -> Result<()> {
        for _ in 0..READY_POLL_ATTEMPTS {
            if self.http_task.is_finished() {
                anyhow::bail!("HTTP live benchmark server exited before becoming healthy");
            }

            if let Ok(response) = self
                .http_client
                .get(format!("{}/_local/health", self.base_url))
                .send()
                .await
            {
                if response.status().is_success() {
                    return Ok(());
                }
            }

            tokio::time::sleep(READY_POLL_DELAY).await;
        }

        anyhow::bail!("timed out waiting for HTTP live benchmark runtime")
    }

    async fn wait_for_unix_socket(&self) -> Result<()> {
        for _ in 0..READY_POLL_ATTEMPTS {
            if self.unix_task.is_finished() {
                anyhow::bail!("Unix live benchmark server exited before becoming ready");
            }

            if self.socket_path.exists() && UnixStream::connect(&self.socket_path).await.is_ok() {
                return Ok(());
            }

            tokio::time::sleep(READY_POLL_DELAY).await;
        }

        anyhow::bail!(
            "timed out waiting for Unix live benchmark runtime at {}",
            self.socket_path.display()
        )
    }
}

async fn send_request_on_stream(
    stream: &mut UnixStream,
    request: &Request,
) -> Result<(Response, usize)> {
    let encoded_request = rmp_serde::to_vec(request)?;
    let request_len = (encoded_request.len() as u32).to_be_bytes();
    stream.write_all(&request_len).await?;
    stream.write_all(&encoded_request).await?;

    let mut response_len = [0u8; 4];
    stream.read_exact(&mut response_len).await?;
    let encoded_len = u32::from_be_bytes(response_len) as usize;
    let mut response_buffer = vec![0u8; encoded_len];
    stream.read_exact(&mut response_buffer).await?;

    let response: Response = rmp_serde::from_slice(&response_buffer)?;
    Ok((response, encoded_len))
}

impl Drop for PreparedLiveRuntime {
    fn drop(&mut self) {
        self.http_task.abort();
        self.unix_task.abort();
        let _ = std::fs::remove_file(&self.socket_path);
        let _ = std::fs::remove_dir_all(&self.temp_dir);
    }
}

fn create_unique_temp_dir() -> Result<PathBuf> {
    let nanos = chrono::Utc::now()
        .timestamp_nanos_opt()
        .unwrap_or_else(|| chrono::Utc::now().timestamp_micros() * 1000);
    let temp_dir = std::env::temp_dir().join(format!("lt-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&temp_dir)?;
    Ok(temp_dir)
}

fn count_records_in_body(body: &ResponseBody) -> usize {
    match body {
        ResponseBody::Records(response) => response.records.len(),
        ResponseBody::Json(value) => count_records_in_json(value),
    }
}

fn count_records_in_json(body: &Value) -> usize {
    body["records"].as_array().map_or(0, Vec::len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::airtable::Record;
    use crate::application::ParsedQueryParams;
    use std::collections::HashMap;

    fn sample_records() -> Vec<Record> {
        vec![Record {
            id: "rec1".to_string(),
            fields: HashMap::from([("Name".to_string(), serde_json::json!("Alice"))]),
            created_time: "2024-01-01T00:00:00.000Z".to_string(),
        }]
    }

    #[tokio::test]
    async fn prepared_runtime_serves_health_checks() {
        let runtime = prepare_live_runtime().await.expect("runtime should start");

        let http = runtime
            .http_json(Method::GET, "/_local/health", None)
            .await
            .expect("HTTP health should succeed");
        assert_eq!(http.status, 200);
        assert_eq!(http.body["status"], "ok");

        let unix = runtime
            .unix_request(Request {
                id: None,
                method: "GET".to_string(),
                path: "/_local/health".to_string(),
                body: None,
                headers: Default::default(),
            })
            .await
            .expect("Unix health should succeed");
        assert_eq!(unix.status, 200);
        assert_eq!(unix.body["status"], "ok");
    }

    #[tokio::test]
    async fn seeded_cache_is_visible_to_http_and_unix_reads() {
        let runtime = prepare_live_runtime().await.expect("runtime should start");
        runtime
            .seed_cached_records(
                "appTEST",
                "tblTEST",
                &ParsedQueryParams::default(),
                sample_records(),
            )
            .await
            .expect("seed should succeed");

        let http = runtime
            .http_json(Method::GET, "/v0/appTEST/tblTEST", None)
            .await
            .expect("HTTP cached read should succeed");
        assert_eq!(http.status, 200);
        assert_eq!(http.body["records"].as_array().map_or(0, Vec::len), 1);

        let unix = runtime
            .unix_request(Request {
                id: None,
                method: "GET".to_string(),
                path: "/v0/appTEST/tblTEST".to_string(),
                body: None,
                headers: Default::default(),
            })
            .await
            .expect("Unix cached read should succeed");
        assert_eq!(unix.status, 200);
        assert_eq!(unix.body["records"].as_array().map_or(0, Vec::len), 1);
    }
}
