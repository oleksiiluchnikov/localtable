use anyhow::Result;
use axum::{
    http::HeaderValue,
    routing::{delete, get, patch, post},
};
use std::sync::Arc;
use tower_http::cors::CorsLayer;
use tracing::info;

mod routes;

use crate::application::AppState;

/// Start HTTP server with a shared AppState (daemon mode).
pub async fn serve(state: Arc<AppState>, port: u16) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    serve_listener(state, listener).await
}

/// Start HTTP server with a pre-bound TcpListener.
pub async fn serve_listener(state: Arc<AppState>, listener: tokio::net::TcpListener) -> Result<()> {
    let addr = listener.local_addr()?;
    let app = build_router(state, addr.port());
    info!("HTTP server listening on {}", addr);
    axum::serve(listener, app).await?;
    Ok(())
}

pub(crate) fn build_router(state: Arc<AppState>, port: u16) -> axum::Router {
    let cors = CorsLayer::new()
        .allow_origin(localhost_origins(port))
        .allow_methods([
            axum::http::Method::GET,
            axum::http::Method::POST,
            axum::http::Method::PATCH,
            axum::http::Method::DELETE,
        ])
        .allow_headers(tower_http::cors::Any);

    axum::Router::new()
        .route("/_local/health", get(routes::health))
        .route("/_local/stats", get(routes::stats))
        .route("/_local/cache/clear", post(routes::clear))
        .route(
            "/_local/cache/bases/:base_id/tables/:table_id",
            post(routes::seed_cache),
        )
        .route(
            "/_local/cache/bases/:base_id/tables/:table_id",
            delete(routes::invalidate_cache),
        )
        .route(
            "/_local/search/bases/:base_id/tables/:table_id",
            get(routes::search_records),
        )
        .route("/v0/meta/bases/:base_id/tables", get(routes::get_schema))
        .route("/v0/meta/bases/:base_id", get(routes::get_base_metadata))
        .route(
            "/v0/meta/bases/:base_id/tables/:table_id/fields",
            post(routes::create_field),
        )
        .route("/v0/:base_id/:table_id", get(routes::get_records))
        .route("/v0/:base_id/:table_id", post(routes::create_record))
        .route(
            "/v0/:base_id/:table_id",
            patch(routes::update_records_batch),
        )
        .route("/v0/:base_id/:table_id/:record_id", get(routes::get_record))
        .route(
            "/v0/:base_id/:table_id/:record_id",
            patch(routes::update_record),
        )
        .route(
            "/v0/:base_id/:table_id/:record_id",
            delete(routes::delete_record),
        )
        .with_state(state)
        .layer(cors)
}

fn localhost_origins(port: u16) -> Vec<HeaderValue> {
    let mut origins = vec![
        HeaderValue::from_static("http://localhost"),
        HeaderValue::from_static("http://127.0.0.1"),
    ];
    if let Ok(origin) = HeaderValue::from_str(&format!("http://localhost:{port}")) {
        origins.push(origin);
    }
    if let Ok(origin) = HeaderValue::from_str(&format!("http://127.0.0.1:{port}")) {
        origins.push(origin);
    }
    origins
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
        build_router(state, 8899)
    }

    async fn response_body(response: axum::response::Response) -> serde_json::Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn test_health_returns_ok() {
        let dir = TempDir::new().unwrap();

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

        let app = make_app(dir.path());

        let req = HttpRequest::builder()
            .method(http::Method::GET)
            .uri("/_local/stats")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let body = response_body(resp).await;
        assert!(body.get("memory").is_some());
        assert!(body.get("storage").is_some());
        assert!(body.get("hit_rate").is_some());
        assert!(body.get("total_requests").is_some());
    }

    #[tokio::test]
    async fn test_clear_all_returns_success() {
        let dir = TempDir::new().unwrap();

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
        // A cold cache without credentials fails before making an upstream request.
        let dir = TempDir::new().unwrap();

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

        // Share state between two router instances so POST and GET see the same cache.
        let config = test_config(dir.path());
        let state = Arc::new(AppState::new(config).unwrap());

        let make_router = || build_router(state.clone(), 8899);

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

    #[tokio::test]
    async fn malformed_post_record_payload_returns_400() {
        let dir = TempDir::new().unwrap();
        let app = make_app(dir.path());

        let req = HttpRequest::builder()
            .method(http::Method::POST)
            .uri("/v0/appTEST/tblTEST")
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"unexpected":true}"#))
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn cors_allows_configured_custom_port_origin() {
        let dir = TempDir::new().unwrap();
        let state = Arc::new(AppState::new(test_config(dir.path())).unwrap());
        let app = build_router(state, 9911);

        let req = HttpRequest::builder()
            .method(http::Method::GET)
            .uri("/_local/health")
            .header(http::header::ORIGIN, "http://127.0.0.1:9911")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(http::header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some("http://127.0.0.1:9911")
        );
    }
}
