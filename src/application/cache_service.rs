use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use tracing::{debug, info, warn};

use crate::adapters::airtable::{ListRecordsResponse, Record};

use super::{build_cache_key, AppState, ParsedQueryParams};

#[derive(Serialize)]
struct BorrowedListRecordsResponse<'a> {
    records: &'a [Record],
    #[serde(skip_serializing_if = "Option::is_none")]
    offset: Option<&'a str>,
}

struct RefreshCacheTargets {
    records_cache_key: String,
    http_json_cache_key: Option<String>,
    ttl: u32,
}

struct RefreshGuard {
    refreshing_keys: Arc<dashmap::DashMap<String, ()>>,
    key: String,
}

impl RefreshGuard {
    fn new(refreshing_keys: Arc<dashmap::DashMap<String, ()>>, key: String) -> Self {
        Self {
            refreshing_keys,
            key,
        }
    }
}

impl Drop for RefreshGuard {
    fn drop(&mut self) {
        self.refreshing_keys.remove(&self.key);
    }
}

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

fn decode_cached_records(data: &[u8]) -> Result<Vec<Record>> {
    rmp_serde::from_slice(data).map_err(anyhow::Error::from)
}

fn records_response(records: Vec<Record>) -> ListRecordsResponse {
    ListRecordsResponse {
        records,
        offset: None,
    }
}

fn build_http_json_cache_key(cache_key: &str) -> String {
    format!("{cache_key}:http_json")
}

fn encode_records_response_bytes(records: &[Record]) -> Result<Vec<u8>> {
    serde_json::to_vec(&BorrowedListRecordsResponse {
        records,
        offset: None,
    })
    .map_err(anyhow::Error::from)
}

async fn cache_http_response_bytes(
    state: &AppState,
    http_json_cache_key: &str,
    ttl: u32,
    records: &[Record],
) -> Result<Vec<u8>> {
    let bytes = encode_records_response_bytes(records)?;
    state
        .cache
        .set(http_json_cache_key.to_string(), bytes.clone(), ttl)
        .await?;
    Ok(bytes)
}

async fn invalidate_derived_response_caches(state: &AppState, cache_key: &str) -> Result<()> {
    state
        .cache
        .delete(&build_http_json_cache_key(cache_key))
        .await?;
    Ok(())
}

async fn resolve_records_in_place(
    state: &AppState,
    base_id: &str,
    table_id: &str,
    records: &mut [Record],
    api_key: Option<&str>,
) -> bool {
    if let Err(error) = state
        .airtable
        .resolve_linked_records_with_key(base_id, table_id, records, api_key)
        .await
    {
        warn!(
            "Link resolution failed for {}/{}: {}",
            base_id, table_id, error
        );
        return false;
    }
    true
}

async fn try_resolved_cache_reuse(
    state: &AppState,
    base_id: &str,
    table_id: &str,
    params: &ParsedQueryParams,
    resolved_cache_key: &str,
    api_key: Option<&str>,
) -> Result<Option<(Vec<Record>, u32, bool)>> {
    let Some(unresolved_params) = params.unresolved_variant() else {
        return Ok(None);
    };

    let unresolved_cache_key = build_cache_key(base_id, table_id, &unresolved_params);
    let Some((data, remaining_ttl)) = state
        .cache
        .get_with_remaining_ttl(&unresolved_cache_key)
        .await?
    else {
        return Ok(None);
    };

    let mut records = decode_cached_records(data.as_slice())?;
    let resolved_ok =
        resolve_records_in_place(state, base_id, table_id, &mut records, api_key).await;

    if resolved_ok {
        let encoded = rmp_serde::to_vec(&records)?;
        state
            .cache
            .set(resolved_cache_key.to_string(), encoded, remaining_ttl)
            .await?;
        invalidate_derived_response_caches(state, resolved_cache_key).await?;
    }

    Ok(Some((records, remaining_ttl, resolved_ok)))
}

struct RecordCacheTarget<'a> {
    base_id: &'a str,
    table_id: &'a str,
    cache_key: &'a str,
    ttl: u32,
}

async fn cache_fetched_records(
    state: &AppState,
    target: RecordCacheTarget<'_>,
    resolve_links: bool,
    api_key: Option<&str>,
    mut records: Vec<Record>,
) -> Result<(Vec<Record>, bool)> {
    let cacheable = if resolve_links {
        resolve_records_in_place(
            state,
            target.base_id,
            target.table_id,
            &mut records,
            api_key,
        )
        .await
    } else {
        true
    };

    if cacheable {
        let data = rmp_serde::to_vec(&records)?;
        state
            .cache
            .set(target.cache_key.to_string(), data, target.ttl)
            .await?;
        invalidate_derived_response_caches(state, target.cache_key).await?;
    }
    Ok((records, cacheable))
}

fn spawn_background_refresh(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    params: &ParsedQueryParams,
    api_key: Option<&str>,
    cache_targets: RefreshCacheTargets,
) {
    if !state.config.refresh_ahead {
        return;
    }

    let background_state = state;
    let key = cache_targets.records_cache_key;
    if background_state
        .refreshing_keys
        .insert(key.clone(), ())
        .is_some()
    {
        return;
    }

    let base_id = base_id.to_string();
    let table_id = table_id.to_string();
    let threshold = background_state.config.refresh_threshold;
    let refresh_params = params.clone();
    let background_api_key = api_key.map(str::to_string);
    let http_json_cache_key = cache_targets.http_json_cache_key;
    let ttl = cache_targets.ttl;
    let refreshing_keys = background_state.refreshing_keys.clone();

    tokio::spawn(async move {
        let _guard = RefreshGuard::new(refreshing_keys, key.clone());

        if background_state.cache.should_refresh(&key, threshold).await {
            debug!("Background refresh for {}", key);
            if let Ok(fresh) = background_state
                .airtable
                .fetch_records_with_key(
                    &base_id,
                    &table_id,
                    &refresh_params.to_fetch_params(),
                    background_api_key.as_deref(),
                )
                .await
            {
                match cache_fetched_records(
                    background_state.as_ref(),
                    RecordCacheTarget {
                        base_id: &base_id,
                        table_id: &table_id,
                        cache_key: &key,
                        ttl,
                    },
                    refresh_params.resolve_links,
                    background_api_key.as_deref(),
                    fresh,
                )
                .await
                {
                    Ok((records, cacheable)) => {
                        if cacheable {
                            if let Some(http_json_cache_key) = http_json_cache_key.as_deref() {
                                let _ = cache_http_response_bytes(
                                    background_state.as_ref(),
                                    http_json_cache_key,
                                    ttl,
                                    &records,
                                )
                                .await;
                            }
                        }
                    }
                    Err(error) => {
                        debug!("Background cache refresh failed for {}: {}", key, error);
                    }
                }
            }
        }
    });
}

pub async fn get_records_response(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    params: &ParsedQueryParams,
    api_key: Option<&str>,
) -> Result<ListRecordsResponse> {
    let cache_key = build_cache_key(base_id, table_id, params);
    let ttl = state.config.ttl_for(base_id, table_id);

    info!("GET records: {}/{} key={}", base_id, table_id, cache_key);

    if !params.force_refresh {
        if let Ok(Some(data)) = state.cache.get(&cache_key).await {
            if let Ok(records) = decode_cached_records(data.as_slice()) {
                spawn_background_refresh(
                    state.clone(),
                    base_id,
                    table_id,
                    params,
                    api_key,
                    RefreshCacheTargets {
                        records_cache_key: cache_key.clone(),
                        http_json_cache_key: None,
                        ttl,
                    },
                );

                return Ok(records_response(records));
            }
        }

        if let Some((records, _, _)) = try_resolved_cache_reuse(
            state.as_ref(),
            base_id,
            table_id,
            params,
            &cache_key,
            api_key,
        )
        .await?
        {
            spawn_background_refresh(
                state.clone(),
                base_id,
                table_id,
                params,
                api_key,
                RefreshCacheTargets {
                    records_cache_key: cache_key.clone(),
                    http_json_cache_key: None,
                    ttl,
                },
            );
            return Ok(records_response(records));
        }
    }

    let records = state
        .airtable
        .fetch_records_with_key(base_id, table_id, &params.to_fetch_params(), api_key)
        .await?;

    let (records, _) = cache_fetched_records(
        state.as_ref(),
        RecordCacheTarget {
            base_id,
            table_id,
            cache_key: &cache_key,
            ttl,
        },
        params.resolve_links,
        api_key,
        records,
    )
    .await?;

    Ok(records_response(records))
}

pub async fn get_records_http_bytes(
    state: Arc<AppState>,
    base_id: &str,
    table_id: &str,
    params: &ParsedQueryParams,
    api_key: Option<&str>,
) -> Result<Vec<u8>> {
    let cache_key = build_cache_key(base_id, table_id, params);
    let http_json_cache_key = build_http_json_cache_key(&cache_key);
    let ttl = state.config.ttl_for(base_id, table_id);

    if !params.force_refresh {
        if let Ok(Some(bytes)) = state.cache.get(&http_json_cache_key).await {
            spawn_background_refresh(
                state.clone(),
                base_id,
                table_id,
                params,
                api_key,
                RefreshCacheTargets {
                    records_cache_key: cache_key.clone(),
                    http_json_cache_key: Some(http_json_cache_key.clone()),
                    ttl,
                },
            );
            return Ok(bytes.as_slice().to_vec());
        }

        if let Ok(Some((data, remaining_ttl))) =
            state.cache.get_with_remaining_ttl(&cache_key).await
        {
            if let Ok(records) = decode_cached_records(data.as_slice()) {
                spawn_background_refresh(
                    state.clone(),
                    base_id,
                    table_id,
                    params,
                    api_key,
                    RefreshCacheTargets {
                        records_cache_key: cache_key.clone(),
                        http_json_cache_key: Some(http_json_cache_key.clone()),
                        ttl,
                    },
                );
                return cache_http_response_bytes(
                    state.as_ref(),
                    &http_json_cache_key,
                    remaining_ttl,
                    &records,
                )
                .await;
            }
        }

        if let Some((records, remaining_ttl, resolved_ok)) = try_resolved_cache_reuse(
            state.as_ref(),
            base_id,
            table_id,
            params,
            &cache_key,
            api_key,
        )
        .await?
        {
            if resolved_ok {
                spawn_background_refresh(
                    state.clone(),
                    base_id,
                    table_id,
                    params,
                    api_key,
                    RefreshCacheTargets {
                        records_cache_key: cache_key.clone(),
                        http_json_cache_key: Some(http_json_cache_key.clone()),
                        ttl,
                    },
                );
                return cache_http_response_bytes(
                    state.as_ref(),
                    &http_json_cache_key,
                    remaining_ttl,
                    &records,
                )
                .await;
            }
            return encode_records_response_bytes(&records);
        }
    }

    let records = state
        .airtable
        .fetch_records_with_key(base_id, table_id, &params.to_fetch_params(), api_key)
        .await?;
    let (records, cacheable) = cache_fetched_records(
        state.as_ref(),
        RecordCacheTarget {
            base_id,
            table_id,
            cache_key: &cache_key,
            ttl,
        },
        params.resolve_links,
        api_key,
        records,
    )
    .await?;

    if cacheable {
        cache_http_response_bytes(state.as_ref(), &http_json_cache_key, ttl, &records).await
    } else {
        encode_records_response_bytes(&records)
    }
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
    state.cache.set(cache_key.clone(), data, ttl).await?;
    invalidate_derived_response_caches(state.as_ref(), &cache_key).await?;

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
    invalidate_derived_response_caches(state.as_ref(), &cache_key).await?;
    Ok(serde_json::json!({ "success": true }))
}

pub async fn clear(state: Arc<AppState>, payload: ClearCacheRequest) -> Result<Value> {
    let scope = payload.scope.unwrap_or_else(|| "all".to_string());
    info!("CLEAR cache: {}", scope);
    let parsed_scope = parse_cache_scope(&scope)?;
    let deleted = state.cache.clear_prefix(parsed_scope.prefix()).await?;
    match parsed_scope {
        CacheScope::All => state.airtable.clear_all_caches().await,
        CacheScope::Base { base, .. } => state.airtable.clear_base_caches(&base).await,
        CacheScope::Table { base, table, .. } => {
            state.airtable.clear_table_linked_names(&base, &table).await;
        }
    }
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

    let records: Vec<Record> = if let Ok(Some(data)) = state.cache.get(&cache_key).await {
        decode_cached_records(data.as_slice()).unwrap_or_default()
    } else {
        let fetch_params = crate::adapters::airtable::FetchParams::default();
        let fresh = state
            .airtable
            .fetch_records_with_key(base_id, table_id, &fetch_params, api_key)
            .await?;
        if let Ok(data) = rmp_serde::to_vec(&fresh) {
            let _ = state.cache.set(cache_key.clone(), data, ttl).await;
            let _ = invalidate_derived_response_caches(state.as_ref(), &cache_key).await;
        }
        fresh
    };

    let matched: Vec<&Record> = records
        .iter()
        .filter(|record| {
            let entries: Box<dyn Iterator<Item = (&String, &Value)>> = if fields.is_empty() {
                Box::new(record.fields.iter())
            } else {
                Box::new(
                    fields
                        .iter()
                        .filter_map(|field_name| record.fields.get_key_value(field_name.as_str())),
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
    let prefix = format!("base:{}:table:{}:", base_id, table_id);
    if let Err(error) = state.cache.clear_prefix(&prefix).await {
        tracing::warn!(
            "Cache invalidation failed for {}/{}: {}",
            base_id,
            table_id,
            error
        );
    }
    state
        .airtable
        .clear_table_linked_names(base_id, table_id)
        .await;
}

enum CacheScope {
    All,
    Base {
        base: String,
        prefix: String,
    },
    Table {
        base: String,
        table: String,
        prefix: String,
    },
}

impl CacheScope {
    fn prefix(&self) -> &str {
        match self {
            Self::All => "",
            Self::Base { prefix, .. } | Self::Table { prefix, .. } => prefix,
        }
    }
}

fn parse_cache_scope(scope: &str) -> Result<CacheScope> {
    match scope.split(':').collect::<Vec<_>>().as_slice() {
        ["all"] => Ok(CacheScope::All),
        ["base", base] if !base.is_empty() => Ok(CacheScope::Base {
            base: (*base).to_string(),
            prefix: format!("base:{base}:"),
        }),
        ["table", base, table] if !base.is_empty() && !table.is_empty() => Ok(CacheScope::Table {
            base: (*base).to_string(),
            table: (*table).to_string(),
            prefix: format!("base:{base}:table:{table}:"),
        }),
        _ => anyhow::bail!("Invalid cache scope: expected all, base:<id> or table:<base>:<table>"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::airtable::client::{CachedJsonValue, CachedLinkedNames};
    use crate::testing::test_config;
    use serde_json::json;
    use std::collections::HashMap;
    use std::time::Instant;
    use tempfile::TempDir;

    fn make_state_without_api_key(dir: &std::path::Path) -> Arc<AppState> {
        let mut config = test_config(dir);
        config.api_key.clear();

        Arc::new(AppState::new(config).unwrap())
    }

    fn sample_records() -> Vec<Record> {
        vec![Record {
            id: "rec1".to_string(),
            fields: HashMap::from([("Name".to_string(), json!("Alice"))]),
            created_time: "2024-01-01T00:00:00.000Z".to_string(),
        }]
    }

    async fn preload_schema_without_links(state: &Arc<AppState>, base_id: &str, table_id: &str) {
        let schema = json!({
            "tables": [
                {
                    "id": table_id,
                    "primaryFieldId": "fldName",
                    "fields": [
                        {
                            "id": "fldName",
                            "name": "Name",
                            "type": "singleLineText"
                        }
                    ]
                }
            ]
        });

        state.airtable.schema_cache.write().await.insert(
            base_id.to_string(),
            CachedJsonValue {
                value: schema,
                fetched_at: Instant::now(),
            },
        );
    }

    async fn preload_schema_with_link(
        state: &Arc<AppState>,
        base_id: &str,
        table_id: &str,
        linked_table_id: &str,
    ) {
        let schema = json!({
            "tables": [
                {
                    "id": table_id,
                    "primaryFieldId": "fldName",
                    "fields": [
                        {
                            "id": "fldName",
                            "name": "Name",
                            "type": "singleLineText"
                        },
                        {
                            "id": "fldStatus",
                            "name": "Status",
                            "type": "multipleRecordLinks",
                            "options": {
                                "linkedTableId": linked_table_id
                            }
                        }
                    ]
                },
                {
                    "id": linked_table_id,
                    "primaryFieldId": "fldLinkedName",
                    "fields": [
                        {
                            "id": "fldLinkedName",
                            "name": "Name",
                            "type": "singleLineText"
                        }
                    ]
                }
            ]
        });

        state.airtable.schema_cache.write().await.insert(
            base_id.to_string(),
            CachedJsonValue {
                value: schema,
                fetched_at: Instant::now(),
            },
        );
    }

    #[tokio::test]
    async fn resolved_request_reuses_compatible_unresolved_cache_entry() {
        let dir = TempDir::new().expect("temp dir should exist");

        let state = make_state_without_api_key(dir.path());
        let base_id = "appTEST";
        let table_id = "tblTEST";

        preload_schema_without_links(&state, base_id, table_id).await;

        let unresolved_params = ParsedQueryParams::default();
        let unresolved_key = build_cache_key(base_id, table_id, &unresolved_params);
        let encoded = rmp_serde::to_vec(&sample_records()).expect("records should encode");
        state
            .cache
            .set(unresolved_key, encoded, 3600)
            .await
            .expect("unresolved cache should seed");

        let resolved_params = ParsedQueryParams {
            resolve_links: true,
            ..ParsedQueryParams::default()
        };

        let response =
            get_records_response(state.clone(), base_id, table_id, &resolved_params, None)
                .await
                .expect("resolved request should reuse unresolved cache entry");

        assert_eq!(response.records.len(), 1);
        assert_eq!(response.records[0].id, "rec1");
        assert_eq!(
            response.records[0].fields.get("Name"),
            Some(&json!("Alice"))
        );

        let resolved_key = build_cache_key(base_id, table_id, &resolved_params);
        let cached_resolved = state
            .cache
            .get(&resolved_key)
            .await
            .expect("resolved cache lookup should succeed")
            .expect("resolved cache entry should be written");
        let decoded: Vec<Record> = rmp_serde::from_slice(cached_resolved.as_slice())
            .expect("resolved cache should decode");

        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].id, "rec1");
    }

    #[tokio::test]
    async fn cache_fetched_records_keeps_resolved_cache_entries_resolved() {
        let dir = TempDir::new().expect("temp dir should exist");

        let state = make_state_without_api_key(dir.path());
        let base_id = "appTEST";
        let table_id = "tblTEST";
        let linked_table_id = "tblStatuses";
        let linked_cache_key = format!("{}:{}:{}", base_id, linked_table_id, "Name");

        preload_schema_with_link(&state, base_id, table_id, linked_table_id).await;
        state.airtable.linked_name_cache.write().await.insert(
            linked_cache_key,
            CachedLinkedNames {
                names: HashMap::from([("recStatus".to_string(), "Todo".to_string())]),
                fetched_at: Instant::now(),
            },
        );

        let resolved_params = ParsedQueryParams {
            resolve_links: true,
            ..ParsedQueryParams::default()
        };
        let resolved_key = build_cache_key(base_id, table_id, &resolved_params);
        let fetched_records = vec![Record {
            id: "recTask".to_string(),
            fields: HashMap::from([
                ("Name".to_string(), json!("Task A")),
                ("Status".to_string(), json!(["recStatus"])),
            ]),
            created_time: "2024-01-01T00:00:00.000Z".to_string(),
        }];

        let (cached_records, cacheable) = cache_fetched_records(
            state.as_ref(),
            RecordCacheTarget {
                base_id,
                table_id,
                cache_key: &resolved_key,
                ttl: 3600,
            },
            resolved_params.resolve_links,
            None,
            fetched_records,
        )
        .await
        .expect("resolved cache write should succeed");
        assert!(cacheable);

        assert_eq!(
            cached_records[0].fields.get("Status"),
            Some(&json!(["Todo"]))
        );

        let encoded = state
            .cache
            .get(&resolved_key)
            .await
            .expect("resolved cache lookup should succeed")
            .expect("resolved cache entry should exist");
        let decoded: Vec<Record> =
            rmp_serde::from_slice(encoded.as_slice()).expect("resolved cache should decode");

        assert_eq!(decoded[0].fields.get("Status"), Some(&json!(["Todo"])));
    }

    #[tokio::test]
    async fn http_bytes_are_cached_for_repeated_large_payload_reads() {
        let dir = TempDir::new().expect("temp dir should exist");

        let state = make_state_without_api_key(dir.path());
        let base_id = "appTEST";
        let table_id = "tblTEST";
        let params = ParsedQueryParams::default();
        let records_key = build_cache_key(base_id, table_id, &params);
        let encoded = rmp_serde::to_vec(&sample_records()).expect("records should encode");

        state
            .cache
            .set(records_key.clone(), encoded, 3600)
            .await
            .expect("records cache should seed");

        let response_bytes =
            get_records_http_bytes(state.clone(), base_id, table_id, &params, None)
                .await
                .expect("HTTP bytes should be shaped from cached records");
        let parsed: ListRecordsResponse =
            serde_json::from_slice(&response_bytes).expect("HTTP bytes should decode");
        assert_eq!(parsed.records.len(), 1);
        assert_eq!(parsed.records[0].id, "rec1");

        let http_json_cache_key = build_http_json_cache_key(&records_key);
        let cached_bytes = state
            .cache
            .get(&http_json_cache_key)
            .await
            .expect("HTTP response cache lookup should succeed")
            .expect("HTTP response cache entry should exist");
        assert_eq!(cached_bytes.as_slice(), response_bytes.as_slice());
    }

    #[tokio::test]
    async fn set_records_invalidates_cached_http_response_variant() {
        let dir = TempDir::new().expect("temp dir should exist");

        let state = make_state_without_api_key(dir.path());
        let base_id = "appTEST";
        let table_id = "tblTEST";
        let params = ParsedQueryParams::default();
        let records_key = build_cache_key(base_id, table_id, &params);
        let http_json_cache_key = build_http_json_cache_key(&records_key);

        state
            .cache
            .set(http_json_cache_key.clone(), b"stale-http".to_vec(), 3600)
            .await
            .expect("HTTP response cache should seed");

        set_records(
            state.clone(),
            base_id,
            table_id,
            &params,
            SetRecordsRequest {
                records: serde_json::to_value(sample_records()).expect("records should serialize"),
                ttl: Some(3600),
            },
        )
        .await
        .expect("set_records should succeed");

        assert!(state
            .cache
            .get(&http_json_cache_key)
            .await
            .expect("HTTP response cache lookup should succeed")
            .is_none());
    }

    #[tokio::test]
    async fn delete_records_invalidates_cached_http_response_variant() {
        let dir = TempDir::new().expect("temp dir should exist");

        let state = make_state_without_api_key(dir.path());
        let base_id = "appTEST";
        let table_id = "tblTEST";
        let params = ParsedQueryParams::default();
        let records_key = build_cache_key(base_id, table_id, &params);
        let http_json_cache_key = build_http_json_cache_key(&records_key);

        state
            .cache
            .set(records_key.clone(), b"records".to_vec(), 3600)
            .await
            .expect("records cache should seed");
        state
            .cache
            .set(http_json_cache_key.clone(), b"stale-http".to_vec(), 3600)
            .await
            .expect("HTTP response cache should seed");

        delete_records(state.clone(), base_id, table_id, &params)
            .await
            .expect("delete_records should succeed");

        assert!(state
            .cache
            .get(&records_key)
            .await
            .expect("records cache lookup should succeed")
            .is_none());
        assert!(state
            .cache
            .get(&http_json_cache_key)
            .await
            .expect("HTTP response cache lookup should succeed")
            .is_none());
    }

    #[tokio::test]
    async fn search_records_matches_records_encoded_as_typed_structs() {
        let dir = TempDir::new().expect("temp dir should exist");
        let state = make_state_without_api_key(dir.path());
        let base_id = "appSRCH";
        let table_id = "tblSRCH";
        let cache_key = build_cache_key(base_id, table_id, &ParsedQueryParams::default());
        let encoded = rmp_serde::to_vec(&sample_records()).expect("records should encode");
        state
            .cache
            .set(cache_key, encoded, 3600)
            .await
            .expect("cache should seed");

        let result = search_records(state.clone(), base_id, table_id, "alice", &[], None)
            .await
            .expect("search should succeed");
        assert_eq!(result["total"], 1);
        assert_eq!(result["records"][0]["id"], "rec1");

        let all = search_records(state, base_id, table_id, "", &[], None)
            .await
            .expect("empty search should succeed");
        assert_eq!(all["total"], 1);
    }

    #[tokio::test]
    async fn cache_fetched_records_invalidates_stale_http_json_entry() {
        let dir = TempDir::new().expect("temp dir should exist");
        let state = make_state_without_api_key(dir.path());
        let base_id = "appTEST";
        let table_id = "tblTEST";
        let params = ParsedQueryParams::default();
        let cache_key = build_cache_key(base_id, table_id, &params);
        let http_json_cache_key = build_http_json_cache_key(&cache_key);

        state
            .cache
            .set(http_json_cache_key.clone(), b"stale-http".to_vec(), 3600)
            .await
            .expect("http json cache should seed");

        let (_, cacheable) = cache_fetched_records(
            state.as_ref(),
            RecordCacheTarget {
                base_id,
                table_id,
                cache_key: &cache_key,
                ttl: 3600,
            },
            params.resolve_links,
            None,
            sample_records(),
        )
        .await
        .expect("cache_fetched_records should succeed");
        assert!(cacheable);

        assert!(state
            .cache
            .get(&http_json_cache_key)
            .await
            .expect("http json lookup should succeed")
            .is_none());
    }

    #[tokio::test]
    async fn failed_link_resolution_does_not_cache_unresolved_records_under_resolved_key() {
        let dir = TempDir::new().expect("temp dir should exist");
        let state = make_state_without_api_key(dir.path());
        let base_id = "appTEST";
        let table_id = "tblTEST";
        let resolved_params = ParsedQueryParams {
            resolve_links: true,
            ..ParsedQueryParams::default()
        };
        let resolved_key = build_cache_key(base_id, table_id, &resolved_params);

        // No schema cached and no API key, so link resolution fails.
        let (records, cacheable) = cache_fetched_records(
            state.as_ref(),
            RecordCacheTarget {
                base_id,
                table_id,
                cache_key: &resolved_key,
                ttl: 3600,
            },
            resolved_params.resolve_links,
            None,
            sample_records(),
        )
        .await
        .expect("call should return unresolved records without panicking");
        assert_eq!(records.len(), 1);
        assert!(!cacheable);
        assert!(state
            .cache
            .get(&resolved_key)
            .await
            .expect("lookup should succeed")
            .is_none());
    }

    #[tokio::test]
    async fn derived_http_json_preserves_remaining_ttl_of_source_entry() {
        let dir = TempDir::new().expect("temp dir should exist");
        let state = make_state_without_api_key(dir.path());
        let base_id = "appTTL";
        let table_id = "tblTTL";
        let params = ParsedQueryParams::default();
        let records_key = build_cache_key(base_id, table_id, &params);
        let http_json_cache_key = build_http_json_cache_key(&records_key);
        let encoded = rmp_serde::to_vec(&sample_records()).expect("records should encode");

        // Seed source with a short 2-second TTL while config default is 3600s.
        state
            .cache
            .set(records_key, encoded, 2)
            .await
            .expect("source cache should seed");

        let _ = get_records_http_bytes(state.clone(), base_id, table_id, &params, None)
            .await
            .expect("derived http json should succeed");

        let (_, remaining) = state
            .cache
            .get_with_remaining_ttl(&http_json_cache_key)
            .await
            .expect("lookup should succeed")
            .expect("derived http json entry should exist");
        assert!(
            remaining <= 2,
            "derived entry must not reset TTL to full default (got {remaining}s)"
        );
    }

    #[tokio::test]
    async fn clear_and_table_invalidation_evict_airtable_in_memory_caches() {
        let dir = TempDir::new().expect("temp dir should exist");
        let state = make_state_without_api_key(dir.path());
        let base_id = "appCLR";
        let table_id = "tblCLR";
        let linked_key = format!("{base_id}:{table_id}:Name");

        preload_schema_without_links(&state, base_id, table_id).await;
        state.airtable.metadata_cache.write().await.insert(
            base_id.to_string(),
            CachedJsonValue {
                value: json!({ "id": base_id }),
                fetched_at: Instant::now(),
            },
        );
        state.airtable.linked_name_cache.write().await.insert(
            linked_key.clone(),
            CachedLinkedNames {
                names: HashMap::from([("rec1".to_string(), "Alpha".to_string())]),
                fetched_at: Instant::now(),
            },
        );

        invalidate_table_cache(&state, base_id, table_id).await;
        assert!(state
            .airtable
            .linked_name_cache
            .read()
            .await
            .get(&linked_key)
            .is_none());

        // Clearing by base evicts schema and metadata caches for that base.
        clear(
            state.clone(),
            ClearCacheRequest {
                scope: Some(format!("base:{base_id}")),
            },
        )
        .await
        .expect("base clear should succeed");
        assert!(state
            .airtable
            .schema_cache
            .read()
            .await
            .get(base_id)
            .is_none());
        assert!(state
            .airtable
            .metadata_cache
            .read()
            .await
            .get(base_id)
            .is_none());
    }
}
