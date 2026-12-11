use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};
use tracing::{debug, warn};

use crate::adapters::airtable::Record;

use super::client::{AirtableClient, CachedJsonValue, CachedLinkedNames};
use super::FetchParams;

const SCHEMA_TTL_SECS: u64 = 300;
const LINK_BATCH_SIZE: usize = 50;
const LINK_NAME_TTL_SECS: u64 = 300;

fn primary_field_fetch_params(primary_field_name: &str, record_ids: &[String]) -> FetchParams {
    let clauses: Vec<String> = record_ids
        .iter()
        .map(|id| format!("RECORD_ID()='{}'", id))
        .collect();

    FetchParams {
        filter: Some(format!("OR({})", clauses.join(","))),
        max_records: Some(LINK_BATCH_SIZE as u32),
        fields: vec![primary_field_name.to_string()],
        ..Default::default()
    }
}

fn linked_name_cache_key(base_id: &str, linked_table_id: &str, primary_field_name: &str) -> String {
    format!("{}:{}:{}", base_id, linked_table_id, primary_field_name)
}

fn split_cached_primary_field_names(
    cached_names: &HashMap<String, String>,
    record_ids: &[String],
) -> (HashMap<String, String>, Vec<String>) {
    let mut resolved = HashMap::new();
    let mut missing = Vec::new();

    for record_id in record_ids {
        if let Some(name) = cached_names.get(record_id) {
            resolved.insert(record_id.clone(), name.clone());
        } else {
            missing.push(record_id.clone());
        }
    }

    (resolved, missing)
}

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

        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            self.rate_limiter.record_rate_limit(base_id);
            return Err(anyhow::anyhow!("Rate limited by Airtable"));
        }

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

    async fn get_cached_primary_field_names(
        &self,
        base_id: &str,
        linked_table_id: &str,
        primary_field_name: &str,
        record_ids: &[String],
    ) -> (HashMap<String, String>, Vec<String>) {
        let cache_key = linked_name_cache_key(base_id, linked_table_id, primary_field_name);
        let cache = self.linked_name_cache.read().await;
        let Some(entry) = cache.get(&cache_key) else {
            return (HashMap::new(), record_ids.to_vec());
        };

        if entry.fetched_at.elapsed().as_secs() >= LINK_NAME_TTL_SECS {
            return (HashMap::new(), record_ids.to_vec());
        }

        split_cached_primary_field_names(&entry.names, record_ids)
    }

    async fn update_cached_primary_field_names(
        &self,
        base_id: &str,
        linked_table_id: &str,
        primary_field_name: &str,
        names: HashMap<String, String>,
    ) {
        if names.is_empty() {
            return;
        }

        let cache_key = linked_name_cache_key(base_id, linked_table_id, primary_field_name);
        let mut cache = self.linked_name_cache.write().await;
        let entry = cache.entry(cache_key).or_insert_with(|| CachedLinkedNames {
            names: HashMap::new(),
            fetched_at: std::time::Instant::now(),
        });

        if entry.fetched_at.elapsed().as_secs() >= LINK_NAME_TTL_SECS {
            entry.names.clear();
        }

        entry.names.extend(names);
        entry.fetched_at = std::time::Instant::now();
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

    fn resolve_safe_link_target(
        table_id: &str,
        field_id: &str,
        tables_by_id: &HashMap<&str, &serde_json::Value>,
        visited: &mut HashSet<(String, String)>,
    ) -> Option<String> {
        let visit_key = (table_id.to_string(), field_id.to_string());
        if !visited.insert(visit_key) {
            return None;
        }

        let table = tables_by_id.get(table_id)?;
        let fields = table["fields"].as_array()?;
        let field = fields
            .iter()
            .find(|candidate| candidate["id"].as_str() == Some(field_id))?;

        if field["type"].as_str() == Some("multipleRecordLinks") {
            return field["options"]["linkedTableId"]
                .as_str()
                .map(str::to_string);
        }

        if field["type"].as_str() != Some("multipleLookupValues") {
            return None;
        }
        if field["options"]["result"]["type"].as_str() != Some("multipleRecordLinks") {
            return None;
        }

        let record_link_field_id = field["options"]["recordLinkFieldId"].as_str()?;
        let field_id_in_linked_table = field["options"]["fieldIdInLinkedTable"].as_str()?;
        let source_link_field = fields
            .iter()
            .find(|candidate| candidate["id"].as_str() == Some(record_link_field_id))?;

        if source_link_field["type"].as_str() != Some("multipleRecordLinks") {
            return None;
        }

        let intermediate_table_id = source_link_field["options"]["linkedTableId"].as_str()?;
        Self::resolve_safe_link_target(
            intermediate_table_id,
            field_id_in_linked_table,
            tables_by_id,
            visited,
        )
    }

    fn safe_lookup_link_targets(
        schema: &serde_json::Value,
    ) -> HashMap<String, Vec<(String, String)>> {
        let mut map: HashMap<String, Vec<(String, String)>> = HashMap::new();
        let Some(tables) = schema["tables"].as_array() else {
            return map;
        };

        let tables_by_id: HashMap<&str, &serde_json::Value> = tables
            .iter()
            .filter_map(|table| Some((table["id"].as_str()?, table)))
            .collect();

        for table in tables {
            let Some(table_id) = table["id"].as_str() else {
                continue;
            };
            let Some(fields) = table["fields"].as_array() else {
                continue;
            };

            for field in fields {
                if field["type"].as_str() != Some("multipleLookupValues") {
                    continue;
                }

                if field["options"]["result"]["type"].as_str() != Some("multipleRecordLinks") {
                    continue;
                }

                let Some(field_id) = field["id"].as_str() else {
                    continue;
                };
                let mut visited = HashSet::new();
                let Some(target_linked_table_id) =
                    Self::resolve_safe_link_target(table_id, field_id, &tables_by_id, &mut visited)
                else {
                    continue;
                };

                map.entry(table_id.to_string())
                    .or_default()
                    .push((field_id.to_string(), target_linked_table_id));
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
        self.fetch_primary_field_names_with_key(
            base_id,
            linked_table_id,
            primary_field_name,
            record_ids,
            None,
        )
        .await
    }

    /// Resolve a batch of linked record IDs to primary-field values using an optional per-request key.
    pub async fn fetch_primary_field_names_with_key(
        &self,
        base_id: &str,
        linked_table_id: &str,
        primary_field_name: &str,
        record_ids: &[String],
        api_key_override: Option<&str>,
    ) -> Result<HashMap<String, String>> {
        let (mut result, missing_record_ids) = self
            .get_cached_primary_field_names(
                base_id,
                linked_table_id,
                primary_field_name,
                record_ids,
            )
            .await;

        for chunk in missing_record_ids.chunks(LINK_BATCH_SIZE) {
            let params = primary_field_fetch_params(primary_field_name, chunk);
            let mut fetched_names = HashMap::new();

            let records = self
                .fetch_records_with_key(base_id, linked_table_id, &params, api_key_override)
                .await
                .with_context(|| {
                    format!(
                        "Failed to resolve linked records from {}/{}",
                        base_id, linked_table_id
                    )
                })?;

            for record in records {
                if let Some(value) = record.fields.get(primary_field_name) {
                    let name = match value {
                        serde_json::Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                    fetched_names.insert(record.id.clone(), name.clone());
                    result.insert(record.id, name);
                }
            }
            self.update_cached_primary_field_names(
                base_id,
                linked_table_id,
                primary_field_name,
                fetched_names,
            )
            .await;
        }

        Ok(result)
    }

    /// Resolve multipleRecordLinks fields in-place to primary-field names.
    pub async fn resolve_linked_records(
        &self,
        base_id: &str,
        table_id: &str,
        records: &mut [Record],
    ) -> Result<()> {
        self.resolve_linked_records_with_key(base_id, table_id, records, None)
            .await
    }

    /// Resolve multipleRecordLinks fields in-place to primary-field names using an optional per-request key.
    pub async fn resolve_linked_records_with_key(
        &self,
        base_id: &str,
        table_id: &str,
        records: &mut [Record],
        api_key_override: Option<&str>,
    ) -> Result<()> {
        if records.is_empty() {
            return Ok(());
        }

        let schema = self
            .fetch_schema_cached_with_key(base_id, api_key_override)
            .await?;
        let mut link_map = Self::link_field_targets(&schema);
        for (table, fields) in Self::safe_lookup_link_targets(&schema) {
            link_map.entry(table).or_default().extend(fields);
        }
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
            for (field_key, value) in &record.fields {
                let field_id =
                    match field_name_to_id
                        .get(field_key)
                        .map(String::as_str)
                        .or_else(|| {
                            field_to_linked
                                .contains_key(field_key.as_str())
                                .then_some(field_key.as_str())
                        }) {
                        Some(id) => id,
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
        let mut first_error: Option<anyhow::Error> = None;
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
            match self
                .fetch_primary_field_names_with_key(
                    base_id,
                    linked_table_id,
                    primary_field_name,
                    &record_ids_vec,
                    api_key_override,
                )
                .await
            {
                Ok(names) => {
                    resolved.insert(linked_table_id.clone(), names);
                }
                Err(error) => {
                    warn!(
                        "Failed to resolve linked records from {}/{}: {}",
                        base_id, linked_table_id, error
                    );
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }

        for record in records.iter_mut() {
            for (field_key, value) in record.fields.iter_mut() {
                let field_id =
                    match field_name_to_id
                        .get(field_key)
                        .map(String::as_str)
                        .or_else(|| {
                            field_to_linked
                                .contains_key(field_key.as_str())
                                .then_some(field_key.as_str())
                        }) {
                        Some(id) => id,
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

        if let Some(error) = first_error {
            return Err(error);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::airtable::client::CachedJsonValue;
    use crate::adapters::airtable::RateLimiter;
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Instant;

    #[test]
    fn primary_field_fetch_params_projects_only_primary_field() {
        let record_ids = vec!["recOne".to_string(), "recTwo".to_string()];
        let params = primary_field_fetch_params("Name", &record_ids);

        assert_eq!(params.fields, vec!["Name".to_string()]);
        assert_eq!(params.max_records, Some(LINK_BATCH_SIZE as u32));
        assert_eq!(
            params.filter.as_deref(),
            Some("OR(RECORD_ID()='recOne',RECORD_ID()='recTwo')")
        );
    }

    #[test]
    fn safe_lookup_link_targets_maps_lookup_field_to_final_linked_table() {
        let schema = json!({
            "tables": [
                {
                    "id": "tblTasks",
                    "fields": [
                        {
                            "id": "fldFeature",
                            "name": "Feature",
                            "type": "multipleRecordLinks",
                            "options": { "linkedTableId": "tblFeatures" }
                        },
                        {
                            "id": "fldProjectsLookup",
                            "name": "Projects (from Features)",
                            "type": "multipleLookupValues",
                            "options": {
                                "recordLinkFieldId": "fldFeature",
                                "fieldIdInLinkedTable": "fldProject",
                                "result": { "type": "multipleRecordLinks" }
                            }
                        }
                    ]
                },
                {
                    "id": "tblFeatures",
                    "fields": [
                        {
                            "id": "fldProject",
                            "name": "Project",
                            "type": "multipleRecordLinks",
                            "options": { "linkedTableId": "tblProjects" }
                        }
                    ]
                }
            ]
        });

        let targets = AirtableClient::safe_lookup_link_targets(&schema);
        assert_eq!(
            targets.get("tblTasks"),
            Some(&vec![(
                "fldProjectsLookup".to_string(),
                "tblProjects".to_string()
            )])
        );
    }

    #[test]
    fn safe_lookup_link_targets_resolves_multi_hop_lookup_chain() {
        let schema = json!({
            "tables": [
                {
                    "id": "tblTasks",
                    "fields": [
                        {
                            "id": "fldFeature",
                            "name": "Feature",
                            "type": "multipleRecordLinks",
                            "options": { "linkedTableId": "tblFeatures" }
                        },
                        {
                            "id": "fldInitiativeLookup",
                            "name": "Initiative (from Feature)",
                            "type": "multipleLookupValues",
                            "options": {
                                "recordLinkFieldId": "fldFeature",
                                "fieldIdInLinkedTable": "fldInitiativeLookupOnFeature",
                                "result": { "type": "multipleRecordLinks" }
                            }
                        }
                    ]
                },
                {
                    "id": "tblFeatures",
                    "fields": [
                        {
                            "id": "fldProject",
                            "name": "Project",
                            "type": "multipleRecordLinks",
                            "options": { "linkedTableId": "tblProjects" }
                        },
                        {
                            "id": "fldInitiativeLookupOnFeature",
                            "name": "Initiative (from Project)",
                            "type": "multipleLookupValues",
                            "options": {
                                "recordLinkFieldId": "fldProject",
                                "fieldIdInLinkedTable": "fldInitiative",
                                "result": { "type": "multipleRecordLinks" }
                            }
                        }
                    ]
                },
                {
                    "id": "tblProjects",
                    "fields": [
                        {
                            "id": "fldInitiative",
                            "name": "Initiative",
                            "type": "multipleRecordLinks",
                            "options": { "linkedTableId": "tblInitiatives" }
                        }
                    ]
                }
            ]
        });

        let targets = AirtableClient::safe_lookup_link_targets(&schema);
        assert_eq!(
            targets.get("tblTasks"),
            Some(&vec![(
                "fldInitiativeLookup".to_string(),
                "tblInitiatives".to_string()
            )])
        );
    }

    #[tokio::test]
    async fn cached_primary_field_names_return_hits_and_missing_ids() {
        let client = AirtableClient::new(
            reqwest::Client::new(),
            String::new(),
            Arc::new(RateLimiter::new(10, 10)),
        );
        client
            .update_cached_primary_field_names(
                "appTEST",
                "tblLinked",
                "Name",
                HashMap::from([("recOne".to_string(), "Todo".to_string())]),
            )
            .await;

        let record_ids = vec!["recOne".to_string(), "recTwo".to_string()];
        let (resolved, missing) = client
            .get_cached_primary_field_names("appTEST", "tblLinked", "Name", &record_ids)
            .await;

        assert_eq!(resolved.get("recOne"), Some(&"Todo".to_string()));
        assert_eq!(missing, vec!["recTwo".to_string()]);
    }

    #[tokio::test]
    async fn resolve_linked_records_resolves_lookup_derived_record_ids() {
        let client = AirtableClient::new(
            reqwest::Client::new(),
            String::new(),
            Arc::new(RateLimiter::new(10, 10)),
        );
        let schema = json!({
            "tables": [
                {
                    "id": "tblTasks",
                    "primaryFieldId": "fldAction",
                    "fields": [
                        {
                            "id": "fldAction",
                            "name": "Action",
                            "type": "singleLineText"
                        },
                        {
                            "id": "fldFeature",
                            "name": "Feature",
                            "type": "multipleRecordLinks",
                            "options": { "linkedTableId": "tblFeatures" }
                        },
                        {
                            "id": "fldProjectsLookup",
                            "name": "Projects (from Features)",
                            "type": "multipleLookupValues",
                            "options": {
                                "recordLinkFieldId": "fldFeature",
                                "fieldIdInLinkedTable": "fldProject",
                                "result": { "type": "multipleRecordLinks" }
                            }
                        },
                        {
                            "id": "fldDoneLookup",
                            "name": "is Completed?",
                            "type": "multipleLookupValues",
                            "options": {
                                "recordLinkFieldId": "fldFeature",
                                "fieldIdInLinkedTable": "fldDone",
                                "result": { "type": "checkbox" }
                            }
                        }
                    ]
                },
                {
                    "id": "tblFeatures",
                    "primaryFieldId": "fldTitle",
                    "fields": [
                        {
                            "id": "fldTitle",
                            "name": "Title",
                            "type": "singleLineText"
                        },
                        {
                            "id": "fldProject",
                            "name": "Project",
                            "type": "multipleRecordLinks",
                            "options": { "linkedTableId": "tblProjects" }
                        },
                        {
                            "id": "fldDone",
                            "name": "Done",
                            "type": "checkbox"
                        }
                    ]
                },
                {
                    "id": "tblProjects",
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

        client.schema_cache.write().await.insert(
            "appTEST".to_string(),
            CachedJsonValue {
                value: schema,
                fetched_at: Instant::now(),
            },
        );

        client
            .update_cached_primary_field_names(
                "appTEST",
                "tblFeatures",
                "Title",
                HashMap::from([("recFeature".to_string(), "Feature One".to_string())]),
            )
            .await;
        client
            .update_cached_primary_field_names(
                "appTEST",
                "tblProjects",
                "Name",
                HashMap::from([("recProject".to_string(), "Project Alpha".to_string())]),
            )
            .await;

        let mut records = vec![Record {
            id: "recTask".to_string(),
            fields: HashMap::from([
                ("Action".to_string(), json!("Test task")),
                ("Feature".to_string(), json!(["recFeature"])),
                (
                    "Projects (from Features)".to_string(),
                    json!(["recProject"]),
                ),
                ("is Completed?".to_string(), json!([true])),
            ]),
            created_time: "2024-01-01T00:00:00.000Z".to_string(),
        }];

        client
            .resolve_linked_records("appTEST", "tblTasks", &mut records)
            .await
            .expect("lookup-derived links should resolve");

        assert_eq!(
            records[0].fields.get("Projects (from Features)"),
            Some(&json!(["Project Alpha"]))
        );
        assert_eq!(records[0].fields.get("is Completed?"), Some(&json!([true])));
    }

    #[tokio::test]
    async fn resolve_linked_records_resolves_multi_hop_lookup_derived_record_ids() {
        let client = AirtableClient::new(
            reqwest::Client::new(),
            String::new(),
            Arc::new(RateLimiter::new(10, 10)),
        );
        let schema = json!({
            "tables": [
                {
                    "id": "tblTasks",
                    "primaryFieldId": "fldAction",
                    "fields": [
                        { "id": "fldAction", "name": "Action", "type": "singleLineText" },
                        {
                            "id": "fldFeature",
                            "name": "Feature",
                            "type": "multipleRecordLinks",
                            "options": { "linkedTableId": "tblFeatures" }
                        },
                        {
                            "id": "fldInitiativeLookup",
                            "name": "Initiative (from Feature)",
                            "type": "multipleLookupValues",
                            "options": {
                                "recordLinkFieldId": "fldFeature",
                                "fieldIdInLinkedTable": "fldInitiativeLookupOnFeature",
                                "result": { "type": "multipleRecordLinks" }
                            }
                        }
                    ]
                },
                {
                    "id": "tblFeatures",
                    "primaryFieldId": "fldTitle",
                    "fields": [
                        { "id": "fldTitle", "name": "Title", "type": "singleLineText" },
                        {
                            "id": "fldProject",
                            "name": "Project",
                            "type": "multipleRecordLinks",
                            "options": { "linkedTableId": "tblProjects" }
                        },
                        {
                            "id": "fldInitiativeLookupOnFeature",
                            "name": "Initiative (from Project)",
                            "type": "multipleLookupValues",
                            "options": {
                                "recordLinkFieldId": "fldProject",
                                "fieldIdInLinkedTable": "fldInitiative",
                                "result": { "type": "multipleRecordLinks" }
                            }
                        }
                    ]
                },
                {
                    "id": "tblProjects",
                    "primaryFieldId": "fldName",
                    "fields": [
                        { "id": "fldName", "name": "Name", "type": "singleLineText" },
                        {
                            "id": "fldInitiative",
                            "name": "Initiative",
                            "type": "multipleRecordLinks",
                            "options": { "linkedTableId": "tblInitiatives" }
                        }
                    ]
                },
                {
                    "id": "tblInitiatives",
                    "primaryFieldId": "fldInitiativeName",
                    "fields": [
                        { "id": "fldInitiativeName", "name": "Name", "type": "singleLineText" }
                    ]
                }
            ]
        });

        client.schema_cache.write().await.insert(
            "appTEST".to_string(),
            CachedJsonValue {
                value: schema,
                fetched_at: Instant::now(),
            },
        );

        client
            .update_cached_primary_field_names(
                "appTEST",
                "tblFeatures",
                "Title",
                HashMap::from([("recFeature".to_string(), "Feature One".to_string())]),
            )
            .await;
        client
            .update_cached_primary_field_names(
                "appTEST",
                "tblInitiatives",
                "Name",
                HashMap::from([("recInitiative".to_string(), "Publish".to_string())]),
            )
            .await;

        let mut records = vec![Record {
            id: "recTask".to_string(),
            fields: HashMap::from([
                ("Action".to_string(), json!("Test task")),
                ("Feature".to_string(), json!(["recFeature"])),
                (
                    "Initiative (from Feature)".to_string(),
                    json!(["recInitiative"]),
                ),
            ]),
            created_time: "2024-01-01T00:00:00.000Z".to_string(),
        }];

        client
            .resolve_linked_records("appTEST", "tblTasks", &mut records)
            .await
            .expect("multi-hop lookup-derived links should resolve");

        assert_eq!(
            records[0].fields.get("Initiative (from Feature)"),
            Some(&json!(["Publish"]))
        );
    }

    #[tokio::test]
    async fn resolve_linked_records_supports_records_keyed_by_field_id() {
        let client = AirtableClient::new(
            reqwest::Client::new(),
            String::new(),
            Arc::new(RateLimiter::new(10, 10)),
        );
        let schema = json!({
            "tables": [
                {
                    "id": "tblTasks",
                    "primaryFieldId": "fldTitle",
                    "fields": [
                        { "id": "fldTitle", "name": "Title", "type": "singleLineText" },
                        {
                            "id": "fldStatus",
                            "name": "Status",
                            "type": "multipleRecordLinks",
                            "options": { "linkedTableId": "tblStatuses" }
                        }
                    ]
                },
                {
                    "id": "tblStatuses",
                    "primaryFieldId": "fldName",
                    "fields": [
                        { "id": "fldName", "name": "Name", "type": "singleLineText" }
                    ]
                }
            ]
        });

        client.schema_cache.write().await.insert(
            "appTEST".to_string(),
            CachedJsonValue {
                value: schema,
                fetched_at: Instant::now(),
            },
        );
        client
            .update_cached_primary_field_names(
                "appTEST",
                "tblStatuses",
                "Name",
                HashMap::from([("recOpen".to_string(), "Open".to_string())]),
            )
            .await;

        let mut records = vec![Record {
            id: "recTask".to_string(),
            fields: HashMap::from([
                ("fldTitle".to_string(), json!("Ship")),
                ("fldStatus".to_string(), json!(["recOpen"])),
            ]),
            created_time: "2024-01-01T00:00:00.000Z".to_string(),
        }];

        client
            .resolve_linked_records("appTEST", "tblTasks", &mut records)
            .await
            .expect("field-id keyed linked records should resolve");

        assert_eq!(records[0].fields.get("fldStatus"), Some(&json!(["Open"])));
    }
}
