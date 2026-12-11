use anyhow::{Context, Result};
use reqwest::{Client, StatusCode};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::debug;

use crate::adapters::airtable::RateLimiter;
use crate::adapters::airtable::{ListRecordsResponse, Record};

use crate::adapters::airtable::FetchParams;

pub(crate) const BASE_URL: &str = "https://api.airtable.com/v0";

/// In-memory schema cache entry
pub(crate) struct CachedJsonValue {
    pub(crate) value: serde_json::Value,
    pub(crate) fetched_at: std::time::Instant,
}

/// In-memory linked-name cache entry.
pub(crate) struct CachedLinkedNames {
    pub(crate) names: HashMap<String, String>,
    pub(crate) fetched_at: std::time::Instant,
}

/// Airtable API client plus schema cache and shared rate limiter.
pub struct AirtableClient {
    pub(crate) client: Client,
    /// Default API key loaded from AIRTABLE_API_KEY.
    /// Empty string when the daemon was started without a key — consumers
    /// must supply Authorization: Bearer <token> on every request in that case.
    pub(crate) api_key: String,
    pub(crate) rate_limiter: Arc<RateLimiter>,
    /// Schema cache: base_id -> (schema, fetched_at)
    pub(crate) schema_cache: RwLock<HashMap<String, CachedJsonValue>>,
    /// Base metadata cache: base_id -> (metadata, fetched_at)
    pub(crate) metadata_cache: RwLock<HashMap<String, CachedJsonValue>>,
    /// Linked primary-field cache: base/table/primary -> (record_id -> name, fetched_at)
    pub(crate) linked_name_cache: RwLock<HashMap<String, CachedLinkedNames>>,
}

impl AirtableClient {
    /// Build a new Airtable client.
    pub fn new(client: Client, api_key: String, rate_limiter: Arc<RateLimiter>) -> Self {
        Self {
            client,
            api_key,
            rate_limiter,
            schema_cache: RwLock::new(HashMap::new()),
            metadata_cache: RwLock::new(HashMap::new()),
            linked_name_cache: RwLock::new(HashMap::new()),
        }
    }

    /// Clear all in-memory Airtable schema, base metadata, and linked-name caches.
    pub async fn clear_all_caches(&self) {
        self.schema_cache.write().await.clear();
        self.metadata_cache.write().await.clear();
        self.linked_name_cache.write().await.clear();
    }

    /// Clear in-memory schema, metadata, and linked-name caches for one base.
    pub async fn clear_base_caches(&self, base_id: &str) {
        self.schema_cache.write().await.remove(base_id);
        self.metadata_cache.write().await.remove(base_id);
        let prefix = format!("{base_id}:");
        self.linked_name_cache
            .write()
            .await
            .retain(|key, _| !key.starts_with(&prefix));
    }

    /// Clear cached linked-record primary names for one table.
    pub async fn clear_table_linked_names(&self, base_id: &str, table_id: &str) {
        let prefix = format!("{base_id}:{table_id}:");
        self.linked_name_cache
            .write()
            .await
            .retain(|key, _| !key.starts_with(&prefix));
    }

    /// Resolve the effective API key for a request.
    /// Per-request key takes priority over the daemon's global key.
    /// Returns an error if neither is set.
    pub(crate) fn resolve_key<'a>(&'a self, per_request_key: Option<&'a str>) -> Result<&'a str> {
        if let Some(k) = per_request_key {
            if !k.is_empty() {
                return Ok(k);
            }
        }
        if !self.api_key.is_empty() {
            return Ok(&self.api_key);
        }
        Err(anyhow::anyhow!(
            "No Airtable API key available. \
             Pass Authorization: Bearer <token> in the request headers or set AIRTABLE_API_KEY \
             when starting the daemon."
        ))
    }

    /// Fetch records from Airtable API, following pagination automatically.
    pub async fn fetch_records(
        &self,
        base_id: &str,
        table_id: &str,
        params: &FetchParams,
    ) -> Result<Vec<Record>> {
        self.fetch_records_with_key(base_id, table_id, params, None)
            .await
    }

    /// Fetch records using an explicit per-request API key (overrides global).
    pub async fn fetch_records_with_key(
        &self,
        base_id: &str,
        table_id: &str,
        params: &FetchParams,
        api_key_override: Option<&str>,
    ) -> Result<Vec<Record>> {
        let key = self.resolve_key(api_key_override)?;
        let url = format!("{}/{}/{}", BASE_URL, base_id, table_id);
        let mut all_records: Vec<Record> = Vec::new();
        let mut offset: Option<String> = params.offset.clone();

        debug!("Fetching records from Airtable: {}/{}", base_id, table_id);

        loop {
            // Rate limit each page request independently.
            self.rate_limiter.acquire(base_id).await?;

            let mut request = self
                .client
                .get(&url)
                .header("Authorization", format!("Bearer {}", key));

            // Add query parameters
            if let Some(view) = &params.view {
                request = request.query(&[("view", view)]);
            }
            if let Some(filter) = &params.filter {
                request = request.query(&[("filterByFormula", filter)]);
            }
            if let Some(max_records) = params.max_records {
                request = request.query(&[("maxRecords", max_records)]);
            }
            // sort[N][field] / sort[N][direction]
            for (i, spec) in params.sort.iter().enumerate() {
                request = request.query(&[(format!("sort[{}][field]", i), spec.field.clone())]);
                request =
                    request.query(&[(format!("sort[{}][direction]", i), spec.direction.clone())]);
            }
            // Field projection: only return specific fields
            for field in &params.fields {
                request = request.query(&[("fields[]", field)]);
            }
            // Return field IDs as keys instead of field names
            if params.return_fields_by_field_id {
                request = request.query(&[("returnFieldsByFieldId", "1")]);
            }
            if let Some(ref off) = offset {
                request = request.query(&[("offset", off)]);
            }

            let response = request
                .send()
                .await
                .context("Failed to send request to Airtable")?;

            let status = response.status();

            if status == StatusCode::TOO_MANY_REQUESTS {
                self.rate_limiter.record_rate_limit(base_id);
                tracing::warn!("Rate limited by Airtable API (429) for base {}", base_id);
                return Err(anyhow::anyhow!("Rate limited by Airtable"));
            }

            if !status.is_success() {
                let error_body = response.text().await.unwrap_or_default();
                return Err(anyhow::anyhow!(
                    "Airtable API error ({}): {}",
                    status,
                    error_body
                ));
            }

            let page: ListRecordsResponse = response
                .json()
                .await
                .context("Failed to parse Airtable response")?;

            let page_count = page.records.len();
            all_records.extend(page.records);

            debug!(
                "Fetched page of {} records (total so far: {})",
                page_count,
                all_records.len()
            );

            // If max_records is set and we already have enough, truncate and stop.
            if let Some(max) = params.max_records {
                if all_records.len() >= max as usize {
                    all_records.truncate(max as usize);
                    break;
                }
            }

            // Follow pagination offset if present.
            match page.offset {
                Some(off) if !off.is_empty() => offset = Some(off),
                _ => break,
            }
        }

        debug!(
            "Fetched {} total records from Airtable {}/{}",
            all_records.len(),
            base_id,
            table_id
        );

        Ok(all_records)
    }
}
