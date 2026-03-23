use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::airtable::CreateFieldRequest;

use super::AppState;

/// Shared field-creation payload used by HTTP and Unix transports.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateFieldPayload {
    pub name: String,
    #[serde(rename = "type")]
    pub field_type: String,
    pub description: Option<String>,
    #[serde(default)]
    pub options: Option<serde_json::Value>,
}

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
    payload: CreateFieldPayload,
    api_key: Option<&str>,
) -> Result<serde_json::Value> {
    state
        .airtable
        .create_field_with_key(
            base_id,
            table_id,
            &CreateFieldRequest {
                name: payload.name,
                field_type: payload.field_type,
                description: payload.description,
                options: payload.options,
            },
            api_key,
        )
        .await
}
