use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};
use tracing::{debug, warn};

use crate::types::AirtableRecord;

use super::client::{AirtableClient, CachedJsonValue};
use super::FetchParams;

const SCHEMA_TTL_SECS: u64 = 300;
const LINK_BATCH_SIZE: usize = 50;

impl AirtableClient {
    /// Fetch schema for base.
    pub async fn fetch_schema(&self, base_id: &str) -> Result<serde_json::Value> {
        self.fetch_schema_with_key(base_id, None).await
    }

    /// Fetch schema with an explicit per-request API key.
    pub async fn fetch_schema_with_key(
        &self,
        base_id: &str,
        api_key_override: Option<&str>,
    ) -> Result<serde_json::Value> {
        let key = self.resolve_key(api_key_override)?;
        self.rate_limiter.acquire(base_id).await?;

        let url = format!("{}/meta/bases/{}/tables", super::client::BASE_URL, base_id);

        debug!("Fetching schema from Airtable: {}", base_id);

        let response = self
            .client
            .get(&url)
            .header("Authorization", format!("Bearer {}", key))
            .send()
            .await
            .context("Failed to send schema request to Airtable")?;

        let status = response.status();

        if !status.is_success() {
            let error_body: String = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "Airtable schema API error ({}): {}",
                status,
                error_body
            ));
        }

        let schema = response
            .json::<serde_json::Value>()
            .await
            .context("Failed to parse Airtable schema response")?;

        Ok(schema)
    }

    /// Fetch schema with in-memory caching.
    pub async fn fetch_schema_cached(&self, base_id: &str) -> Result<serde_json::Value> {
        self.fetch_schema_cached_with_key(base_id, None).await
    }

    /// Fetch schema with in-memory caching and optional per-request key.
    pub async fn fetch_schema_cached_with_key(
        &self,
        base_id: &str,
        api_key_override: Option<&str>,
    ) -> Result<serde_json::Value> {
        {
            let cache = self.schema_cache.read().await;
            if let Some(entry) = cache.get(base_id) {
                if entry.fetched_at.elapsed().as_secs() < SCHEMA_TTL_SECS {
                    debug!("Schema cache hit for base {}", base_id);
                    return Ok(entry.value.clone());
                }
            }
        }

        let schema = self
            .fetch_schema_with_key(base_id, api_key_override)
            .await?;

        {
            let mut cache = self.schema_cache.write().await;
            cache.insert(
                base_id.to_string(),
                CachedJsonValue {
                    value: schema.clone(),
                    fetched_at: std::time::Instant::now(),
                },
            );
        }

        Ok(schema)
    }

    /// Drop cached schema for a base after metadata mutations.
    pub async fn invalidate_schema_cache(&self, base_id: &str) {
        self.schema_cache.write().await.remove(base_id);
    }

    /// Return table_id -> primary field name for all tables in the base schema.
    pub fn primary_field_names(schema: &serde_json::Value) -> HashMap<String, String> {
        let mut map = HashMap::new();
        if let Some(tables) = schema["tables"].as_array() {
            for table in tables {
                let table_id = match table["id"].as_str() {
                    Some(id) => id,
                    None => continue,
                };
                let fields = match table["fields"].as_array() {
                    Some(fields) => fields,
                    None => continue,
                };

                if let Some(primary_field_id) = table["primaryFieldId"].as_str() {
                    if let Some(field) = fields
                        .iter()
                        .find(|candidate| candidate["id"].as_str() == Some(primary_field_id))
                    {
                        if let Some(name) = field["name"].as_str() {
                            map.insert(table_id.to_string(), name.to_string());
                            continue;
                        }
                    }
                }

                if let Some(first_field) = fields.first() {
                    if let Some(name) = first_field["name"].as_str() {
                        map.insert(table_id.to_string(), name.to_string());
                    }
                }
            }
        }
        map
    }

    /// Return table_id -> (field_id, linked_table_id) for link fields.
    pub fn link_field_targets(
        schema: &serde_json::Value,
    ) -> HashMap<String, Vec<(String, String)>> {
        let mut map: HashMap<String, Vec<(String, String)>> = HashMap::new();
        if let Some(tables) = schema["tables"].as_array() {
            for table in tables {
                let table_id = match table["id"].as_str() {
                    Some(id) => id,
                    None => continue,
                };
                if let Some(fields) = table["fields"].as_array() {
                    for field in fields {
                        if field["type"].as_str() == Some("multipleRecordLinks") {
                            if let (Some(field_id), Some(linked_table_id)) = (
                                field["id"].as_str(),
                                field["options"]["linkedTableId"].as_str(),
                            ) {
                                map.entry(table_id.to_string())
                                    .or_default()
                                    .push((field_id.to_string(), linked_table_id.to_string()));
                            }
                        }
                    }
                }
            }
        }
        map
    }

    /// Resolve a batch of linked record IDs to primary-field values.
    pub async fn fetch_primary_field_names(
        &self,
        base_id: &str,
        linked_table_id: &str,
        primary_field_name: &str,
        record_ids: &[String],
    ) -> Result<HashMap<String, String>> {
        let mut result = HashMap::new();

        for chunk in record_ids.chunks(LINK_BATCH_SIZE) {
            let clauses: Vec<String> = chunk
                .iter()
                .map(|id| format!("RECORD_ID()='{}'", id))
                .collect();
            let params = FetchParams {
                filter: Some(format!("OR({})", clauses.join(","))),
                max_records: Some(LINK_BATCH_SIZE as u32),
                ..Default::default()
            };

            match self.fetch_records(base_id, linked_table_id, &params).await {
                Ok(records) => {
                    for record in records {
                        if let Some(value) = record.fields.get(primary_field_name) {
                            let name = match value {
                                serde_json::Value::String(text) => text.clone(),
                                other => other.to_string(),
                            };
                            result.insert(record.id, name);
                        }
                    }
                }
                Err(error) => {
                    warn!(
                        "Failed to resolve linked records from {}/{}: {}",
                        base_id, linked_table_id, error
                    );
                }
            }
        }

        Ok(result)
    }

    /// Resolve multipleRecordLinks fields in-place to primary-field names.
    pub async fn resolve_linked_records(
        &self,
        base_id: &str,
        table_id: &str,
        records: &mut [AirtableRecord],
    ) -> Result<()> {
        if records.is_empty() {
            return Ok(());
        }

        let schema = self.fetch_schema_cached(base_id).await?;
        let link_map = Self::link_field_targets(&schema);
        let primary_map = Self::primary_field_names(&schema);

        let link_fields = match link_map.get(table_id) {
            Some(fields) if !fields.is_empty() => fields,
            _ => return Ok(()),
        };

        let field_to_linked: HashMap<&str, &str> = link_fields
            .iter()
            .map(|(field_id, linked_table_id)| (field_id.as_str(), linked_table_id.as_str()))
            .collect();

        let field_name_to_id: HashMap<String, String> = schema["tables"]
            .as_array()
            .and_then(|tables| {
                tables
                    .iter()
                    .find(|table| table["id"].as_str() == Some(table_id))
            })
            .and_then(|table| table["fields"].as_array())
            .map(|fields| {
                fields
                    .iter()
                    .filter_map(|field| {
                        Some((
                            field["name"].as_str()?.to_string(),
                            field["id"].as_str()?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mut ids_to_resolve: HashMap<String, HashSet<String>> = HashMap::new();

        for record in records.iter() {
            for (field_name, value) in &record.fields {
                let field_id = match field_name_to_id.get(field_name) {
                    Some(id) => id.as_str(),
                    None => continue,
                };
                let linked_table_id = match field_to_linked.get(field_id) {
                    Some(id) => *id,
                    None => continue,
                };
                if let Some(values) = value.as_array() {
                    for item in values {
                        let record_id = if let Some(id) = item.as_str() {
                            id.to_string()
                        } else if let Some(id) = item["id"].as_str() {
                            id.to_string()
                        } else {
                            continue;
                        };
                        ids_to_resolve
                            .entry(linked_table_id.to_string())
                            .or_default()
                            .insert(record_id);
                    }
                }
            }
        }

        if ids_to_resolve.is_empty() {
            return Ok(());
        }

        let mut resolved: HashMap<String, HashMap<String, String>> = HashMap::new();
        for (linked_table_id, record_ids) in &ids_to_resolve {
            let primary_field_name = match primary_map.get(linked_table_id) {
                Some(name) => name.as_str(),
                None => {
                    warn!(
                        "Cannot determine primary field for linked table {}",
                        linked_table_id
                    );
                    continue;
                }
            };
            let record_ids_vec: Vec<String> = record_ids.iter().cloned().collect();
            let names = self
                .fetch_primary_field_names(
                    base_id,
                    linked_table_id,
                    primary_field_name,
                    &record_ids_vec,
                )
                .await?;
            resolved.insert(linked_table_id.clone(), names);
        }

        for record in records.iter_mut() {
            for (field_name, value) in record.fields.iter_mut() {
                let field_id = match field_name_to_id.get(field_name) {
                    Some(id) => id.as_str(),
                    None => continue,
                };
                let linked_table_id = match field_to_linked.get(field_id) {
                    Some(id) => *id,
                    None => continue,
                };
                let name_map = match resolved.get(linked_table_id) {
                    Some(names) => names,
                    None => continue,
                };

                if let Some(values) = value.as_array() {
                    let resolved_names: Vec<serde_json::Value> = values
                        .iter()
                        .map(|item| {
                            let record_id = if let Some(id) = item.as_str() {
                                id
                            } else if let Some(id) = item["id"].as_str() {
                                id
                            } else {
                                return item.clone();
                            };
                            let resolved_name = name_map
                                .get(record_id)
                                .map(|name| name.as_str())
                                .unwrap_or(record_id);
                            serde_json::Value::String(resolved_name.to_string())
                        })
                        .collect();
                    *value = serde_json::Value::Array(resolved_names);
                }
            }
        }

        Ok(())
    }
}
