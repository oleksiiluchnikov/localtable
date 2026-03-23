use serde::{Deserialize, Serialize};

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
