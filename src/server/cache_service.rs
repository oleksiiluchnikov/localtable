use anyhow::Result;
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
use tracing::{debug, info};

use crate::types::AirtableResponse;

use super::{build_cache_key, AppState, ParsedQueryParams};

/// Shared clear-cache payload used by both transports.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct ClearCacheRequest {
    pub scope: Option<String>,
}

/// Shared set-records payload used by both transports.
#[derive(Debug, Clone, Deserialize)]
pub struct SetRecordsRequest {
    pub records: Value,
    pub ttl: Option<u32>,
}

pub async fn get_records(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    params: &ParsedQueryParams,
    api_key: Option<&str>,
) -> Result<Value> {
    let cache_key = build_cache_key(base_id, table_id, params);
    let ttl = state.config.ttl_for(base_id, table_id);

    info!("GET records: {}/{} key={}", base_id, table_id, cache_key);

    if !params.force_refresh {
        if let Ok(Some(data)) = state.cache.get(&cache_key).await {
            if let Ok(records) = rmp_serde::from_slice::<Vec<Value>>(&data) {
                if state.config.stale_while_revalidate {
                    let cache = state.cache.clone();
                    let airtable = state.airtable.clone();
                    let key = cache_key.clone();
                    let base_id = base_id.to_string();
                    let table_id = table_id.to_string();
                    let threshold = state.config.revalidate_threshold;
                    let fetch_params = params.to_fetch_params();
                    let background_api_key = api_key.map(str::to_string);
                    tokio::spawn(async move {
                        if cache.should_revalidate(&key, threshold).await {
                            debug!("Background revalidation for {}", key);
                            if let Ok(fresh) = airtable
                                .fetch_records_with_key(
                                    &base_id,
                                    &table_id,
                                    &fetch_params,
                                    background_api_key.as_deref(),
                                )
                                .await
                            {
                                if let Ok(data) = rmp_serde::to_vec(&fresh) {
                                    let _ = cache.set(key, data, ttl).await;
                                }
                            }
                        }
                    });
                }

                return serde_json::to_value(AirtableResponse {
                    records: records
                        .into_iter()
                        .map(serde_json::from_value)
                        .collect::<std::result::Result<_, _>>()?,
                    offset: None,
                })
                .map_err(anyhow::Error::from);
            }
        }
    }

    let mut records = state
        .airtable
        .fetch_records_with_key(base_id, table_id, &params.to_fetch_params(), api_key)
        .await?;

    if params.resolve_links {
        if let Err(error) = state
            .airtable
            .resolve_linked_records(base_id, table_id, &mut records)
            .await
        {
            tracing::warn!(
                "Link resolution failed for {}/{}: {}",
                base_id,
                table_id,
                error
            );
        }
    }

    let data = rmp_serde::to_vec(&records)?;
    state.cache.set(cache_key, data, ttl).await?;

    serde_json::to_value(AirtableResponse {
        records,
        offset: None,
    })
    .map_err(anyhow::Error::from)
}

pub async fn set_records(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    params: &ParsedQueryParams,
    payload: SetRecordsRequest,
) -> Result<Value> {
    let cache_key = build_cache_key(base_id, table_id, params);
    let ttl = payload
        .ttl
        .unwrap_or_else(|| state.config.ttl_for(base_id, table_id));

    info!("SET records: {}/{} key={}", base_id, table_id, cache_key);

    let data = rmp_serde::to_vec(&payload.records)?;
    state.cache.set(cache_key, data, ttl).await?;

    Ok(serde_json::json!({ "success": true }))
}

pub async fn delete_records(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    params: &ParsedQueryParams,
) -> Result<Value> {
    let cache_key = build_cache_key(base_id, table_id, params);
    info!("DELETE records: {}/{} key={}", base_id, table_id, cache_key);
    state.cache.delete(&cache_key).await?;
    Ok(serde_json::json!({ "success": true }))
}

pub async fn clear(state: Arc<AppState>, payload: ClearCacheRequest) -> Result<Value> {
    let scope = payload.scope.unwrap_or_else(|| "all".to_string());
    info!("CLEAR cache: {}", scope);
    let deleted = state.cache.clear_scope(&scope).await?;
    Ok(serde_json::json!({ "success": true, "deleted_entries": deleted }))
}

pub async fn search_records(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    query: &str,
    fields: &[String],
    api_key: Option<&str>,
) -> Result<Value> {
    let query_lower = query.to_lowercase();
    let cache_key = build_cache_key(base_id, table_id, &ParsedQueryParams::default());
    let ttl = state.config.ttl_for(base_id, table_id);

    info!("SEARCH records: {}/{} q={}", base_id, table_id, query);

    let records: Vec<Value> = if let Ok(Some(data)) = state.cache.get(&cache_key).await {
        rmp_serde::from_slice::<Vec<Value>>(&data).unwrap_or_default()
    } else {
        let fetch_params = crate::airtable::FetchParams::default();
        let fresh = state
            .airtable
            .fetch_records_with_key(base_id, table_id, &fetch_params, api_key)
            .await?;
        if let Ok(data) = rmp_serde::to_vec(&fresh) {
            let _ = state.cache.set(cache_key, data, ttl).await;
        }
        fresh
            .into_iter()
            .map(|record| serde_json::to_value(record).unwrap_or(Value::Null))
            .collect()
    };

    let matched: Vec<&Value> = records
        .iter()
        .filter(|record| {
            let record_fields = match record["fields"].as_object() {
                Some(record_fields) => record_fields,
                None => return false,
            };

            let entries: Box<dyn Iterator<Item = (&String, &Value)>> = if fields.is_empty() {
                Box::new(record_fields.iter())
            } else {
                Box::new(
                    fields
                        .iter()
                        .filter_map(|field_name| record_fields.get_key_value(field_name.as_str())),
                )
            };

            for (_, value) in entries {
                if value_to_search_text(value)
                    .to_lowercase()
                    .contains(&query_lower)
                {
                    return true;
                }
            }
            false
        })
        .collect();

    Ok(serde_json::json!({
        "records": matched,
        "total": matched.len(),
        "query": query,
    }))
}

pub async fn invalidate_table_cache(state: &Arc<AppState>, base_id: &str, table_id: &str) {
    let scope = format!("table:{}:{}", base_id, table_id);
    if let Err(error) = state.cache.clear_scope(&scope).await {
        tracing::warn!(
            "Cache invalidation failed for {}/{}: {}",
            base_id,
            table_id,
            error
        );
    }
}

/// Flatten a JSON value into a searchable string.
pub fn value_to_search_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(boolean) => boolean.to_string(),
        Value::Array(items) => items
            .iter()
            .map(value_to_search_text)
            .collect::<Vec<_>>()
            .join(" "),
        Value::Object(object) => {
            if let Some(name) = object.get("name").and_then(Value::as_str) {
                return name.to_string();
            }
            if let Some(email) = object.get("email").and_then(Value::as_str) {
                return email.to_string();
            }
            object
                .values()
                .map(value_to_search_text)
                .collect::<Vec<_>>()
                .join(" ")
        }
        Value::Null => String::new(),
    }
}
