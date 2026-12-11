use anyhow::Result;
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Json, Response},
};
use serde_json::Value;
use std::sync::Arc;

use crate::adapters::{airtable::CreateFieldRequest, query::parse_query};
use crate::application::{
    cache_service, crud_service, metadata_service, AppState, ParsedQueryParams, SearchQueryParams,
};

pub async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

pub async fn stats(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let stats = state.cache.stats().await.map_err(internal_error)?;
    serde_json::to_value(stats)
        .map(Json)
        .map_err(internal_error)
}

pub async fn clear(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<cache_service::ClearCacheRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    cache_service::clear(state, payload)
        .await
        .map(Json)
        .map_err(map_error)
}

pub async fn get_records(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((base_id, table_id)): Path<(String, String)>,
    uri: Uri,
) -> Result<Response, (StatusCode, String)> {
    let mut params = records_query_params_from_uri(&uri);
    params.apply_local_controls(
        header_value(&headers, "x-localtable-cache-control"),
        header_value(&headers, "x-localtable-resolve-links"),
    );

    cache_service::get_records_http_bytes(
        state,
        &base_id,
        &table_id,
        &params,
        extract_upstream_token(&headers).as_deref(),
    )
    .await
    .map(|body| ([(header::CONTENT_TYPE, "application/json")], body).into_response())
    .map_err(map_error)
}

pub async fn seed_cache(
    State(state): State<Arc<AppState>>,
    Path((base_id, table_id)): Path<(String, String)>,
    Json(payload): Json<cache_service::SetRecordsRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    cache_service::set_records(
        state,
        &base_id,
        &table_id,
        &ParsedQueryParams::default(),
        payload,
    )
    .await
    .map(Json)
    .map_err(map_error)
}

pub async fn invalidate_cache(
    State(state): State<Arc<AppState>>,
    Path((base_id, table_id)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    cache_service::delete_records(state, &base_id, &table_id, &ParsedQueryParams::default())
        .await
        .map(Json)
        .map_err(map_error)
}

pub async fn search_records(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((base_id, table_id)): Path<(String, String)>,
    uri: Uri,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let query = search_query_params_from_uri(&uri).map_err(map_error)?;
    cache_service::search_records(
        state,
        &base_id,
        &table_id,
        &query.query,
        &query.fields,
        extract_upstream_token(&headers).as_deref(),
    )
    .await
    .map(Json)
    .map_err(map_error)
}

pub async fn get_schema(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(base_id): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    metadata_service::get_schema(state, &base_id, extract_upstream_token(&headers).as_deref())
        .await
        .map(Json)
        .map_err(map_error)
}

pub async fn get_base_metadata(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(base_id): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    metadata_service::get_base_metadata(
        state,
        &base_id,
        extract_upstream_token(&headers).as_deref(),
    )
    .await
    .map(Json)
    .map_err(map_error)
}

pub async fn create_record(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((base_id, table_id)): Path<(String, String)>,
    Json(payload): Json<Value>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if payload.get("records").is_some() {
        let payload: crud_service::BatchCreateRequest =
            serde_json::from_value(payload).map_err(bad_request)?;
        crud_service::create_batch_records(
            state,
            &base_id,
            &table_id,
            payload,
            extract_upstream_token(&headers).as_deref(),
        )
        .await
        .map(Json)
        .map_err(map_error)
    } else {
        let payload: crud_service::CreateRecordRequest =
            serde_json::from_value(payload).map_err(bad_request)?;
        crud_service::create_single_record(
            state,
            &base_id,
            &table_id,
            payload,
            extract_upstream_token(&headers).as_deref(),
        )
        .await
        .map(Json)
        .map_err(map_error)
    }
}

pub async fn get_record(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((base_id, table_id, record_id)): Path<(String, String, String)>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    crud_service::get_record(
        state,
        &base_id,
        &table_id,
        &record_id,
        extract_upstream_token(&headers).as_deref(),
    )
    .await
    .map(Json)
    .map_err(map_error)
}

pub async fn update_record(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((base_id, table_id, record_id)): Path<(String, String, String)>,
    Json(payload): Json<crud_service::UpdateRecordRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    crud_service::update_single_record(
        state,
        &base_id,
        &table_id,
        &record_id,
        payload,
        extract_upstream_token(&headers).as_deref(),
    )
    .await
    .map(Json)
    .map_err(map_error)
}

pub async fn update_records_batch(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((base_id, table_id)): Path<(String, String)>,
    Json(payload): Json<crud_service::BatchUpdateRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    crud_service::update_batch_records(
        state,
        &base_id,
        &table_id,
        payload,
        extract_upstream_token(&headers).as_deref(),
    )
    .await
    .map(Json)
    .map_err(map_error)
}

pub async fn delete_record(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((base_id, table_id, record_id)): Path<(String, String, String)>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    crud_service::delete_record(
        state,
        &base_id,
        &table_id,
        &record_id,
        extract_upstream_token(&headers).as_deref(),
    )
    .await
    .map(Json)
    .map_err(map_error)
}

pub async fn create_field(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((base_id, table_id)): Path<(String, String)>,
    Json(payload): Json<CreateFieldRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    metadata_service::create_field(
        state,
        &base_id,
        &table_id,
        payload,
        extract_upstream_token(&headers).as_deref(),
    )
    .await
    .map(Json)
    .map_err(map_error)
}

fn extract_upstream_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn header_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn records_query_params_from_uri(uri: &Uri) -> ParsedQueryParams {
    ParsedQueryParams::from_pairs(&parse_query(uri.query().unwrap_or_default()))
}

fn search_query_params_from_uri(uri: &Uri) -> Result<SearchQueryParams> {
    SearchQueryParams::from_pairs(&parse_query(uri.query().unwrap_or_default()))
}

fn map_error(error: anyhow::Error) -> (StatusCode, String) {
    let message = error.to_string();
    if message.contains("Missing request body")
        || message.contains("Missing required query parameter")
    {
        return (StatusCode::BAD_REQUEST, message);
    }
    if message.contains("Invalid path")
        || message.contains("Invalid cache scope")
        || message.contains("must not be empty")
    {
        return (StatusCode::BAD_REQUEST, message);
    }
    (StatusCode::INTERNAL_SERVER_ERROR, message)
}

fn bad_request(error: impl ToString) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, error.to_string())
}

fn internal_error(error: impl ToString) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_uses_only_the_standard_bearer_header() {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer test-token".parse().unwrap());
        assert_eq!(
            extract_upstream_token(&headers).as_deref(),
            Some("test-token")
        );
        headers.clear();
        headers.insert("x-airtable-api-key", "test-token".parse().unwrap());
        assert!(extract_upstream_token(&headers).is_none());
    }

    #[test]
    fn records_query_params_from_uri_supports_repeated_fields_and_sort() {
        let uri: Uri = "/v0/appTEST/tblTEST?fields%5B%5D=Action&fields%5B%5D=Brief&sort%5B0%5D%5Bfield%5D=Action&sort%5B0%5D%5Bdirection%5D=desc&returnFieldsByFieldId=1"
            .parse()
            .expect("valid uri");

        let params = records_query_params_from_uri(&uri);
        assert_eq!(params.fields, vec!["Action", "Brief"]);
        assert_eq!(params.sort.len(), 1);
        assert_eq!(params.sort[0].field, "Action");
        assert_eq!(params.sort[0].direction, "desc");
        assert!(params.return_fields_by_field_id);
    }

    #[test]
    fn search_query_params_from_uri_supports_repeated_fields() {
        let uri: Uri =
            "/_local/search/bases/appTEST/tables/tblTEST?q=vault&fields%5B%5D=Action&fields%5B%5D=Brief"
                .parse()
                .expect("valid uri");

        let params = search_query_params_from_uri(&uri).expect("valid search params");
        assert_eq!(params.query, "vault");
        assert_eq!(params.fields, vec!["Action", "Brief"]);
    }
}
