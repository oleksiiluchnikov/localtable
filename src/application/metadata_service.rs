use anyhow::Result;
use std::sync::Arc;

use crate::adapters::airtable::CreateFieldRequest;

use super::AppState;

pub async fn get_schema(
    state: Arc<AppState>,
    base_id: &str,
    api_key: Option<&str>,
) -> Result<serde_json::Value> {
    state
        .airtable
        .fetch_schema_cached_with_key(base_id, api_key)
        .await
}

pub async fn get_base_metadata(
    state: Arc<AppState>,
    base_id: &str,
    api_key: Option<&str>,
) -> Result<serde_json::Value> {
    state
        .airtable
        .fetch_base_metadata_cached_with_key(base_id, api_key)
        .await
}

pub async fn create_field(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    request: CreateFieldRequest,
    api_key: Option<&str>,
) -> Result<serde_json::Value> {
    state
        .airtable
        .create_field_with_key(base_id, table_id, &request, api_key)
        .await
}
