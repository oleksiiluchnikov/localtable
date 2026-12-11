use anyhow::{Context, Result};

use crate::adapters::airtable::Record;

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
    ) -> Result<Record> {
        let key = self.resolve_key(api_key_override)?;
        self.rate_limiter.acquire(base_id).await?;

        let body = with_mutation_options(serde_json::json!({ "fields": fields }), options);
        let response = self
            .client
            .post(format!("{}/{}/{}", BASE_URL, base_id, table_id))
            .header("Authorization", format!("Bearer {}", key))
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await
            .context("Failed to send create request to Airtable")?;

        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            self.rate_limiter.record_rate_limit(base_id);
            return Err(anyhow::anyhow!("Rate limited by Airtable"));
        }
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "Airtable create error ({}): {}",
                status,
                text
            ));
        }

        response
            .json::<Record>()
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
    ) -> Result<Vec<Record>> {
        let key = self.resolve_key(api_key_override)?;
        let mut created = Vec::new();

        for chunk in fields_list.chunks(10) {
            self.rate_limiter.acquire(base_id).await?;

            let records_body: Vec<serde_json::Value> = chunk
                .iter()
                .map(|fields| serde_json::json!({ "fields": fields }))
                .collect();
            let body =
                with_mutation_options(serde_json::json!({ "records": records_body }), options);
            let response = self
                .client
                .post(format!("{}/{}/{}", BASE_URL, base_id, table_id))
                .header("Authorization", format!("Bearer {}", key))
                .header("Content-Type", "application/json")
                .json(&body)
                .send()
                .await
                .context("Failed to send batch create request to Airtable")?;

            let status = response.status();
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                self.rate_limiter.record_rate_limit(base_id);
                return Err(anyhow::anyhow!("Rate limited by Airtable"));
            }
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
                records: Vec<Record>,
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
    ) -> Result<Record> {
        let key = self.resolve_key(api_key_override)?;
        self.rate_limiter.acquire(base_id).await?;

        let body = with_mutation_options(serde_json::json!({ "fields": fields }), options);
        let response = self
            .client
            .patch(format!(
                "{}/{}/{}/{}",
                BASE_URL, base_id, table_id, record_id
            ))
            .header("Authorization", format!("Bearer {}", key))
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await
            .context("Failed to send update request to Airtable")?;

        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            self.rate_limiter.record_rate_limit(base_id);
            return Err(anyhow::anyhow!("Rate limited by Airtable"));
        }
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "Airtable update error ({}): {}",
                status,
                text
            ));
        }

        response
            .json::<Record>()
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
    ) -> Result<Vec<Record>> {
        let key = self.resolve_key(api_key_override)?;
        let mut updated = Vec::new();

        for chunk in updates.chunks(10) {
            self.rate_limiter.acquire(base_id).await?;

            let records_body: Vec<serde_json::Value> = chunk
                .iter()
                .map(|(id, fields)| serde_json::json!({ "id": id, "fields": fields }))
                .collect();
            let body =
                with_mutation_options(serde_json::json!({ "records": records_body }), options);
            let response = self
                .client
                .patch(format!("{}/{}/{}", BASE_URL, base_id, table_id))
                .header("Authorization", format!("Bearer {}", key))
                .header("Content-Type", "application/json")
                .json(&body)
                .send()
                .await
                .context("Failed to send batch update request to Airtable")?;

            let status = response.status();
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                self.rate_limiter.record_rate_limit(base_id);
                return Err(anyhow::anyhow!("Rate limited by Airtable"));
            }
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
                records: Vec<Record>,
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
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            self.rate_limiter.record_rate_limit(base_id);
            return Err(anyhow::anyhow!("Rate limited by Airtable"));
        }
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

fn with_mutation_options(
    mut body: serde_json::Value,
    options: &MutationOptions,
) -> serde_json::Value {
    if let Some(object) = body.as_object_mut() {
        if options.typecast {
            object.insert("typecast".to_string(), serde_json::Value::Bool(true));
        }
        if options.return_fields_by_field_id {
            object.insert(
                "returnFieldsByFieldId".to_string(),
                serde_json::Value::Bool(true),
            );
        }
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mutation_options_are_serialized_in_json_body() {
        let default_body = with_mutation_options(
            json!({ "fields": { "Name": "Alice" } }),
            &MutationOptions::default(),
        );
        assert!(default_body.get("typecast").is_none());
        assert!(default_body.get("returnFieldsByFieldId").is_none());

        let with_opts = with_mutation_options(
            json!({ "fields": { "Name": "Alice" } }),
            &MutationOptions {
                typecast: true,
                return_fields_by_field_id: true,
            },
        );
        assert_eq!(with_opts["typecast"], json!(true));
        assert_eq!(with_opts["returnFieldsByFieldId"], json!(true));
        assert_eq!(with_opts["fields"]["Name"], json!("Alice"));
    }
}
