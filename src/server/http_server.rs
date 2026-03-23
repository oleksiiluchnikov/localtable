use anyhow::Result;
use axum::{
    http::HeaderValue,
    routing::{delete, get, patch, post},
};
use std::sync::Arc;
use tower_http::cors::CorsLayer;
use tracing::info;

use crate::config::Config;
use crate::server::{http_routes, AppState};

/// Start HTTP server with a shared AppState (daemon mode).
pub async fn start_with_state(_config: Config, state: Arc<AppState>, port: u16) -> Result<()> {
    start_with_state_inner(state, port).await
}

/// Start HTTP server with a pre-bound TcpListener.
#[cfg_attr(not(test), allow(dead_code))]
pub async fn start_with_listener(
    _config: Config,
    state: Arc<AppState>,
    listener: tokio::net::TcpListener,
) -> Result<()> {
    let app = build_router(state);
    info!("HTTP server listening on {}", listener.local_addr()?);
    axum::serve(listener, app).await?;
    Ok(())
}

pub(crate) fn build_router(state: Arc<AppState>) -> axum::Router {
    let cors = CorsLayer::new()
        .allow_origin(localhost_origins())
        .allow_methods([
            axum::http::Method::GET,
            axum::http::Method::POST,
            axum::http::Method::PATCH,
            axum::http::Method::DELETE,
        ])
        .allow_headers(tower_http::cors::Any);

    axum::Router::new()
        .route("/_local/health", get(http_routes::health))
        .route("/_local/stats", get(http_routes::stats))
        .route("/_local/cache/clear", post(http_routes::clear))
        .route(
            "/_local/cache/bases/:base_id/tables/:table_id",
            post(http_routes::seed_cache),
        )
        .route(
            "/_local/cache/bases/:base_id/tables/:table_id",
            delete(http_routes::invalidate_cache),
        )
        .route(
            "/_local/search/bases/:base_id/tables/:table_id",
            get(http_routes::search_records),
        )
        .route(
            "/v0/meta/bases/:base_id/tables",
            get(http_routes::get_schema),
        )
        .route(
            "/v0/meta/bases/:base_id",
            get(http_routes::get_base_metadata),
        )
        .route(
            "/v0/meta/bases/:base_id/tables/:table_id/fields",
            post(http_routes::create_field),
        )
        .route("/v0/:base_id/:table_id", get(http_routes::get_records))
        .route("/v0/:base_id/:table_id", post(http_routes::create_record))
        .route(
            "/v0/:base_id/:table_id",
            patch(http_routes::update_records_batch),
        )
        .route(
            "/v0/:base_id/:table_id/:record_id",
            get(http_routes::get_record),
        )
        .route(
            "/v0/:base_id/:table_id/:record_id",
            patch(http_routes::update_record),
        )
        .route(
            "/v0/:base_id/:table_id/:record_id",
            delete(http_routes::delete_record),
        )
        .with_state(state)
        .layer(cors)
}

async fn start_with_state_inner(state: Arc<AppState>, port: u16) -> Result<()> {
    let app = build_router(state);
    let addr = format!("127.0.0.1:{}", port);

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    info!("HTTP server listening on {}", addr);
    axum::serve(listener, app).await?;

    Ok(())
}

fn localhost_origins() -> [HeaderValue; 5] {
    [
        HeaderValue::from_static("http://localhost"),
        HeaderValue::from_static("http://localhost:8899"),
        HeaderValue::from_static("http://127.0.0.1"),
        HeaderValue::from_static("http://127.0.0.1:8899"),
        HeaderValue::from_static("app://obsidian.md"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{self, Request as HttpRequest, StatusCode};
    use axum::Router;
    use http_body_util::BodyExt;
    use tempfile::TempDir;
    use tower::ServiceExt;

    use crate::testing::test_config;

    fn make_app(dir: &std::path::Path) -> Router {
        let config = test_config(dir);
        let state = Arc::new(AppState::new(config).unwrap());
        build_router(state)
    }

    async fn response_body(response: axum::response::Response) -> serde_json::Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn test_health_returns_ok() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();
        let app = make_app(dir.path());

        let req = HttpRequest::builder()
            .method(http::Method::GET)
            .uri("/_local/health")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let body = response_body(resp).await;
        assert_eq!(body["status"], "ok");
    }

    #[tokio::test]
    async fn test_stats_returns_valid_json() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();
        let app = make_app(dir.path());

        let req = HttpRequest::builder()
            .method(http::Method::GET)
            .uri("/_local/stats")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let body = response_body(resp).await;
        assert!(body.get("l1").is_some());
        assert!(body.get("l2").is_some());
        assert!(body.get("hit_rate").is_some());
        assert!(body.get("total_requests").is_some());
    }

    #[tokio::test]
    async fn test_clear_all_returns_success() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();
        let app = make_app(dir.path());

        let req = HttpRequest::builder()
            .method(http::Method::POST)
            .uri("/_local/cache/clear")
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"scope":"all"}"#))
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let body = response_body(resp).await;
        assert_eq!(body["success"], true);
    }

    #[tokio::test]
    async fn test_get_records_cold_cache_returns_error() {
        // Cold cache: no pre-stored data, AirtableClient has a fake key so it
        // will return an error from the real API call. Handler maps that to 500.
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();
        let app = make_app(dir.path());

        let req = HttpRequest::builder()
            .method(http::Method::GET)
            .uri("/v0/appTEST/tblTEST")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        // No real API key — expect 500 from the Airtable call
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[tokio::test]
    async fn test_post_then_get_records_roundtrip() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();

        // Share state between two router instances so POST and GET see the same cache.
        let config = test_config(dir.path());
        let state = Arc::new(AppState::new(config).unwrap());

        let make_router = || build_router(state.clone());

        let records_json = serde_json::json!([
            {"id": "rec1", "fields": {"Name": "Alice"}, "createdTime": "2024-01-01T00:00:00.000Z"},
            {"id": "rec2", "fields": {"Name": "Bob"},   "createdTime": "2024-01-01T00:00:00.000Z"}
        ]);

        // POST to store records
        let post_body = serde_json::json!({"records": records_json, "ttl": 3600});
        let post_req = HttpRequest::builder()
            .method(http::Method::POST)
            .uri("/_local/cache/bases/appTEST/tables/tblTEST")
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(Body::from(post_body.to_string()))
            .unwrap();

        let post_resp = make_router().oneshot(post_req).await.unwrap();
        assert_eq!(post_resp.status(), StatusCode::OK);
        let post_body_val = response_body(post_resp).await;
        assert_eq!(post_body_val["success"], true);

        // Small delay to let async L2 write complete (not required for L1, but safer)
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        // GET should return the cached records
        let get_req = HttpRequest::builder()
            .method(http::Method::GET)
            .uri("/v0/appTEST/tblTEST")
            .body(Body::empty())
            .unwrap();

        let get_resp = make_router().oneshot(get_req).await.unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);

        let get_body = response_body(get_resp).await;
        let returned_records = &get_body["records"];
        assert_eq!(returned_records.as_array().unwrap().len(), 2);
        assert_eq!(returned_records[0]["id"], "rec1");
        assert_eq!(returned_records[1]["id"], "rec2");
    }
}
