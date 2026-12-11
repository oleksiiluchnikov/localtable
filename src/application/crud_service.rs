use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use tracing::info;

use crate::adapters::airtable::MutationOptions;

use super::{cache_service::invalidate_table_cache, AppState};

/// Airtable-compatible single-create body.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateRecordRequest {
    pub fields: Value,
    #[serde(flatten)]
    pub options: MutationOptions,
}

/// Airtable-compatible batch-create item.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateRecordItem {
    pub fields: Value,
}

/// Airtable-compatible batch-create body.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BatchCreateRequest {
    pub records: Vec<CreateRecordItem>,
    #[serde(flatten)]
    pub options: MutationOptions,
}

/// Airtable-compatible single-update body.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UpdateRecordRequest {
    pub fields: Value,
    #[serde(flatten)]
    pub options: MutationOptions,
}

/// Airtable-compatible batch-update item.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BatchUpdateItem {
    pub id: String,
    pub fields: Value,
}

/// Airtable-compatible batch-update body.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BatchUpdateRequest {
    pub records: Vec<BatchUpdateItem>,
    #[serde(flatten)]
    pub options: MutationOptions,
}

pub async fn get_record(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    record_id: &str,
    api_key: Option<&str>,
) -> Result<Value> {
    info!(
        "GET Airtable record {}: {}/{}",
        record_id, base_id, table_id
    );

    let record = state
        .airtable
        .fetch_record_with_key(base_id, table_id, record_id, api_key)
        .await?;

    Ok(serde_json::to_value(record)?)
}

pub async fn create_single_record(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    payload: CreateRecordRequest,
    api_key: Option<&str>,
) -> Result<Value> {
    info!("CREATE record: {}/{}", base_id, table_id);

    let record = state
        .airtable
        .create_record(
            base_id,
            table_id,
            &payload.fields,
            &payload.options,
            api_key,
        )
        .await?;
    invalidate_table_cache(&state, base_id, table_id).await;
    Ok(serde_json::to_value(record)?)
}

pub async fn create_batch_records(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    payload: BatchCreateRequest,
    api_key: Option<&str>,
) -> Result<Value> {
    info!(
        "BATCH CREATE {} records: {}/{}",
        payload.records.len(),
        base_id,
        table_id
    );

    let fields_list: Vec<Value> = payload
        .records
        .into_iter()
        .map(|record| record.fields)
        .collect();
    let records = state
        .airtable
        .create_records(base_id, table_id, &fields_list, &payload.options, api_key)
        .await?;
    invalidate_table_cache(&state, base_id, table_id).await;
    Ok(serde_json::json!({ "records": records }))
}

pub async fn update_single_record(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    record_id: &str,
    payload: UpdateRecordRequest,
    api_key: Option<&str>,
) -> Result<Value> {
    info!("UPDATE record {}: {}/{}", record_id, base_id, table_id);

    let record = state
        .airtable
        .update_record(
            base_id,
            table_id,
            record_id,
            &payload.fields,
            &payload.options,
            api_key,
        )
        .await?;
    invalidate_table_cache(&state, base_id, table_id).await;
    Ok(serde_json::to_value(record)?)
}

pub async fn update_batch_records(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    payload: BatchUpdateRequest,
    api_key: Option<&str>,
) -> Result<Value> {
    info!(
        "BATCH UPDATE {} records: {}/{}",
        payload.records.len(),
        base_id,
        table_id
    );

    let updates: Vec<(String, Value)> = payload
        .records
        .into_iter()
        .map(|record| (record.id, record.fields))
        .collect();
    let records = state
        .airtable
        .update_records(base_id, table_id, &updates, &payload.options, api_key)
        .await?;
    invalidate_table_cache(&state, base_id, table_id).await;
    Ok(serde_json::json!({ "records": records }))
}

pub async fn delete_record(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    record_id: &str,
    api_key: Option<&str>,
) -> Result<Value> {
    info!(
        "DELETE Airtable record {}: {}/{}",
        record_id, base_id, table_id
    );

    state
        .airtable
        .delete_record(base_id, table_id, record_id, api_key)
        .await?;
    invalidate_table_cache(&state, base_id, table_id).await;

    Ok(serde_json::json!({ "id": record_id, "deleted": true }))
}
