use anyhow::Result;
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Json,
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

use super::{cache_service, crud_service, metadata_service, AppState, ParsedQueryParams};

#[derive(Deserialize)]
pub struct RecordsQuery {
    view: Option<String>,
    #[serde(rename = "filterByFormula")]
    filter_by_formula: Option<String>,
    #[serde(rename = "maxRecords")]
    max_records: Option<u32>,
    #[serde(rename = "fields[]", default)]
    fields: Vec<String>,
    #[serde(rename = "returnFieldsByFieldId")]
    return_fields_by_field_id: Option<bool>,
}

impl From<RecordsQuery> for ParsedQueryParams {
    fn from(query: RecordsQuery) -> Self {
        let mut pairs = Vec::new();
        if let Some(view) = query.view {
            pairs.push(("view".to_string(), view));
        }
        if let Some(filter) = query.filter_by_formula {
            pairs.push(("filterByFormula".to_string(), filter));
        }
        if let Some(max_records) = query.max_records {
            pairs.push(("maxRecords".to_string(), max_records.to_string()));
        }
        for field in query.fields {
            pairs.push(("fields[]".to_string(), field));
        }
        if let Some(true) = query.return_fields_by_field_id {
            pairs.push(("returnFieldsByFieldId".to_string(), "true".to_string()));
        }

        ParsedQueryParams::from_pairs(&pairs)
    }
}

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
    #[serde(rename = "fields[]", default)]
    fields: Vec<String>,
}

pub async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

pub async fn stats(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    serde_json::to_value(state.cache.get_stats().await)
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
    Query(query): Query<RecordsQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let mut params = ParsedQueryParams::from(query);
    params.apply_local_controls(
        header_value(&headers, "x-localtable-cache-control"),
        header_value(&headers, "x-localtable-resolve-links"),
    );

    cache_service::get_records(
        state,
        &base_id,
        &table_id,
        &params,
        extract_upstream_token(&headers).as_deref(),
    )
    .await
    .map(Json)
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
    Query(query): Query<SearchQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    cache_service::search_records(
        state,
        &base_id,
        &table_id,
        &query.q,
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
            serde_json::from_value(payload).map_err(internal_error)?;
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
            serde_json::from_value(payload).map_err(internal_error)?;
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
    Json(payload): Json<metadata_service::CreateFieldPayload>,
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
    if let Some(token) = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Some(token.to_string());
    }

    headers
        .get("x-airtable-api-key")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

fn header_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn map_error(error: anyhow::Error) -> (StatusCode, String) {
    let message = error.to_string();
    if message.contains("Missing request body")
        || message.contains("Missing required query parameter")
    {
        return (StatusCode::BAD_REQUEST, message);
    }
    if message.contains("Invalid path") || message.contains("must not be empty") {
        return (StatusCode::BAD_REQUEST, message);
    }
    (StatusCode::INTERNAL_SERVER_ERROR, message)
}

fn internal_error(error: impl ToString) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}
