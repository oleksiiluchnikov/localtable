use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Airtable record
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub fields: HashMap<String, serde_json::Value>,
    #[serde(rename = "createdTime")]
    pub created_time: String,
}

/// Airtable API response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListRecordsResponse {
    pub records: Vec<Record>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<String>,
}

/// A single sort specification forwarded to the Airtable API.
#[derive(Debug, Default, Clone)]
pub struct SortSpec {
    pub field: String,
    pub direction: String,
}

/// Parameters used when fetching Airtable records.
#[derive(Debug, Default)]
pub struct FetchParams {
    pub view: Option<String>,
    pub filter: Option<String>,
    pub max_records: Option<u32>,
    /// Airtable pagination cursor. localtable still follows subsequent pages
    /// for cache fills, but forwards this starting cursor to the upstream.
    pub offset: Option<String>,
    pub sort: Vec<SortSpec>,
    /// Restrict which fields are returned (Airtable `fields[]` param).
    pub fields: Vec<String>,
    /// When true, record field keys use field IDs (`fldXXX`) instead of names.
    pub return_fields_by_field_id: bool,
}

/// Airtable write-through options forwarded to create/update endpoints.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
pub struct MutationOptions {
    #[serde(default)]
    pub typecast: bool,
    #[serde(default, rename = "returnFieldsByFieldId")]
    pub return_fields_by_field_id: bool,
}

/// Airtable field-creation payload for the Meta API.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateFieldRequest {
    pub name: String,
    #[serde(rename = "type")]
    pub field_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<serde_json::Value>,
}
