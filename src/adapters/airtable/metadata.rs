use anyhow::{Context, Result};

use super::client::{AirtableClient, CachedJsonValue, BASE_URL};
use super::CreateFieldRequest;

const METADATA_TTL_SECS: u64 = 300;

impl AirtableClient {
    /// Fetch base metadata from Airtable Meta API.
    pub async fn fetch_base_metadata_with_key(
        &self,
        base_id: &str,
        api_key_override: Option<&str>,
    ) -> Result<serde_json::Value> {
        let key = self.resolve_key(api_key_override)?;
        self.rate_limiter.acquire(base_id).await?;

        let response = self
            .client
            .get(format!("{}/meta/bases/{}", BASE_URL, base_id))
            .header("Authorization", format!("Bearer {}", key))
            .send()
            .await
            .context("Failed to send base metadata request to Airtable")?;

        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            self.rate_limiter.record_rate_limit(base_id);
            return Err(anyhow::anyhow!("Rate limited by Airtable"));
        }
        if !status.is_success() {
            let error_body = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "Airtable base metadata error ({}): {}",
                status,
                error_body
            ));
        }

        response
            .json::<serde_json::Value>()
            .await
            .context("Failed to parse Airtable base metadata response")
    }

    /// Fetch base metadata with in-memory caching.
    pub async fn fetch_base_metadata_cached_with_key(
        &self,
        base_id: &str,
        api_key_override: Option<&str>,
    ) -> Result<serde_json::Value> {
        {
            let cache = self.metadata_cache.read().await;
            if let Some(entry) = cache.get(base_id) {
                if entry.fetched_at.elapsed().as_secs() < METADATA_TTL_SECS {
                    return Ok(entry.value.clone());
                }
            }
        }

        let metadata = self
            .fetch_base_metadata_with_key(base_id, api_key_override)
            .await?;

        {
            let mut cache = self.metadata_cache.write().await;
            cache.insert(
                base_id.to_string(),
                CachedJsonValue {
                    value: metadata.clone(),
                    fetched_at: std::time::Instant::now(),
                },
            );
        }

        Ok(metadata)
    }

    /// Fetch a single record by Airtable record ID.
    pub async fn fetch_record_with_key(
        &self,
        base_id: &str,
        table_id: &str,
        record_id: &str,
        api_key_override: Option<&str>,
    ) -> Result<crate::adapters::airtable::Record> {
        let key = self.resolve_key(api_key_override)?;
        self.rate_limiter.acquire(base_id).await?;

        let response = self
            .client
            .get(format!(
                "{}/{}/{}/{}",
                BASE_URL, base_id, table_id, record_id
            ))
            .header("Authorization", format!("Bearer {}", key))
            .send()
            .await
            .context("Failed to send record fetch request to Airtable")?;

        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            self.rate_limiter.record_rate_limit(base_id);
            return Err(anyhow::anyhow!("Rate limited by Airtable"));
        }
        if !status.is_success() {
            let error_body = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "Airtable record fetch error ({}): {}",
                status,
                error_body
            ));
        }

        response
            .json::<crate::adapters::airtable::Record>()
            .await
            .context("Failed to parse Airtable record response")
    }

    /// Create a field via Airtable Meta API.
    pub async fn create_field_with_key(
        &self,
        base_id: &str,
        table_id: &str,
        request: &CreateFieldRequest,
        api_key_override: Option<&str>,
    ) -> Result<serde_json::Value> {
        let key = self.resolve_key(api_key_override)?;
        self.rate_limiter.acquire(base_id).await?;

        let response = self
            .client
            .post(format!(
                "{}/meta/bases/{}/tables/{}/fields",
                BASE_URL, base_id, table_id
            ))
            .header("Authorization", format!("Bearer {}", key))
            .header("Content-Type", "application/json")
            .json(request)
            .send()
            .await
            .context("Failed to send field creation request to Airtable")?;

        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            self.rate_limiter.record_rate_limit(base_id);
            return Err(anyhow::anyhow!("Rate limited by Airtable"));
        }
        if !status.is_success() {
            let error_body = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "Airtable field creation error ({}): {}",
                status,
                error_body
            ));
        }

        self.invalidate_base_metadata_cache(base_id).await;
        self.invalidate_schema_cache(base_id).await;

        response
            .json::<serde_json::Value>()
            .await
            .context("Failed to parse Airtable field creation response")
    }

    /// Drop cached base metadata for a base after metadata mutations.
    pub async fn invalidate_base_metadata_cache(&self, base_id: &str) {
        self.metadata_cache.write().await.remove(base_id);
    }
}
