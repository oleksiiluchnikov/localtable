use anyhow::{Context, Result};
use reqwest::RequestBuilder;

use crate::types::AirtableRecord;

use super::client::{AirtableClient, BASE_URL};
use super::MutationOptions;

impl AirtableClient {
    /// Create a single record in a table.
    pub async fn create_record(
        &self,
        base_id: &str,
        table_id: &str,
        fields: &serde_json::Value,
        options: &MutationOptions,
        api_key_override: Option<&str>,
    ) -> Result<AirtableRecord> {
        let key = self.resolve_key(api_key_override)?;
        self.rate_limiter.acquire(base_id).await?;

        let response = apply_mutation_options(
            self.client
                .post(format!("{}/{}/{}", BASE_URL, base_id, table_id))
                .header("Authorization", format!("Bearer {}", key))
                .header("Content-Type", "application/json")
                .json(&serde_json::json!({ "fields": fields })),
            options,
        )
        .send()
        .await
        .context("Failed to send create request to Airtable")?;

        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "Airtable create error ({}): {}",
                status,
                text
            ));
        }

        response
            .json::<AirtableRecord>()
            .await
            .context("Failed to parse create response")
    }

    /// Create multiple records in chunks of 10.
    pub async fn create_records(
        &self,
        base_id: &str,
        table_id: &str,
        fields_list: &[serde_json::Value],
        options: &MutationOptions,
        api_key_override: Option<&str>,
    ) -> Result<Vec<AirtableRecord>> {
        let key = self.resolve_key(api_key_override)?;
        let mut created = Vec::new();

        for chunk in fields_list.chunks(10) {
            self.rate_limiter.acquire(base_id).await?;

            let records_body: Vec<serde_json::Value> = chunk
                .iter()
                .map(|fields| serde_json::json!({ "fields": fields }))
                .collect();
            let response = apply_mutation_options(
                self.client
                    .post(format!("{}/{}/{}", BASE_URL, base_id, table_id))
                    .header("Authorization", format!("Bearer {}", key))
                    .header("Content-Type", "application/json")
                    .json(&serde_json::json!({ "records": records_body })),
                options,
            )
            .send()
            .await
            .context("Failed to send batch create request to Airtable")?;

            let status = response.status();
            if !status.is_success() {
                let text = response.text().await.unwrap_or_default();
                return Err(anyhow::anyhow!(
                    "Airtable batch create error ({}): {}",
                    status,
                    text
                ));
            }

            #[derive(serde::Deserialize)]
            struct BatchCreateResponse {
                records: Vec<AirtableRecord>,
            }

            let payload: BatchCreateResponse = response
                .json()
                .await
                .context("Failed to parse batch create response")?;
            created.extend(payload.records);
        }

        Ok(created)
    }

    /// Update a single record with partial fields.
    pub async fn update_record(
        &self,
        base_id: &str,
        table_id: &str,
        record_id: &str,
        fields: &serde_json::Value,
        options: &MutationOptions,
        api_key_override: Option<&str>,
    ) -> Result<AirtableRecord> {
        let key = self.resolve_key(api_key_override)?;
        self.rate_limiter.acquire(base_id).await?;

        let response = apply_mutation_options(
            self.client
                .patch(format!(
                    "{}/{}/{}/{}",
                    BASE_URL, base_id, table_id, record_id
                ))
                .header("Authorization", format!("Bearer {}", key))
                .header("Content-Type", "application/json")
                .json(&serde_json::json!({ "fields": fields })),
            options,
        )
        .send()
        .await
        .context("Failed to send update request to Airtable")?;

        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "Airtable update error ({}): {}",
                status,
                text
            ));
        }

        response
            .json::<AirtableRecord>()
            .await
            .context("Failed to parse update response")
    }

    /// Batch-update records in chunks of 10.
    pub async fn update_records(
        &self,
        base_id: &str,
        table_id: &str,
        updates: &[(String, serde_json::Value)],
        options: &MutationOptions,
        api_key_override: Option<&str>,
    ) -> Result<Vec<AirtableRecord>> {
        let key = self.resolve_key(api_key_override)?;
        let mut updated = Vec::new();

        for chunk in updates.chunks(10) {
            self.rate_limiter.acquire(base_id).await?;

            let records_body: Vec<serde_json::Value> = chunk
                .iter()
                .map(|(id, fields)| serde_json::json!({ "id": id, "fields": fields }))
                .collect();
            let response = apply_mutation_options(
                self.client
                    .patch(format!("{}/{}/{}", BASE_URL, base_id, table_id))
                    .header("Authorization", format!("Bearer {}", key))
                    .header("Content-Type", "application/json")
                    .json(&serde_json::json!({ "records": records_body })),
                options,
            )
            .send()
            .await
            .context("Failed to send batch update request to Airtable")?;

            let status = response.status();
            if !status.is_success() {
                let text = response.text().await.unwrap_or_default();
                return Err(anyhow::anyhow!(
                    "Airtable batch update error ({}): {}",
                    status,
                    text
                ));
            }

            #[derive(serde::Deserialize)]
            struct BatchUpdateResponse {
                records: Vec<AirtableRecord>,
            }

            let payload: BatchUpdateResponse = response
                .json()
                .await
                .context("Failed to parse batch update response")?;
            updated.extend(payload.records);
        }

        Ok(updated)
    }

    /// Delete a single record.
    pub async fn delete_record(
        &self,
        base_id: &str,
        table_id: &str,
        record_id: &str,
        api_key_override: Option<&str>,
    ) -> Result<()> {
        let key = self.resolve_key(api_key_override)?;
        self.rate_limiter.acquire(base_id).await?;

        let response = self
            .client
            .delete(format!(
                "{}/{}/{}/{}",
                BASE_URL, base_id, table_id, record_id
            ))
            .header("Authorization", format!("Bearer {}", key))
            .send()
            .await
            .context("Failed to send delete request to Airtable")?;

        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "Airtable delete error ({}): {}",
                status,
                text
            ));
        }

        Ok(())
    }
}

fn apply_mutation_options(request: RequestBuilder, options: &MutationOptions) -> RequestBuilder {
    let mut request = request;
    if options.typecast {
        request = request.query(&[("typecast", true)]);
    }
    if options.return_fields_by_field_id {
        request = request.query(&[("returnFieldsByFieldId", true)]);
    }
    request
}
