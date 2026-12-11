use crate::adapters::airtable::ListRecordsResponse;
use serde::{Deserialize, Serialize};

/// Request message for IPC
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub id: Option<String>,
    pub method: String,
    pub path: String,
    #[serde(default)]
    pub body: Option<serde_json::Value>,
    /// Optional per-request headers (e.g. Authorization: Bearer <token>).
    /// Allows consumers to supply their own Airtable API key without touching
    /// the daemon's global configuration.
    #[serde(default)]
    pub headers: std::collections::HashMap<String, String>,
}

/// Response message for IPC
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ResponseBody {
    Records(ListRecordsResponse),
    Json(serde_json::Value),
}

impl ResponseBody {
    pub fn into_json_value(self) -> serde_json::Result<serde_json::Value> {
        match self {
            Self::Records(response) => serde_json::to_value(response),
            Self::Json(value) => Ok(value),
        }
    }

    pub fn to_json_value(&self) -> serde_json::Result<serde_json::Value> {
        match self {
            Self::Records(response) => serde_json::to_value(response),
            Self::Json(value) => Ok(value.clone()),
        }
    }
}

impl From<serde_json::Value> for ResponseBody {
    fn from(value: serde_json::Value) -> Self {
        Self::Json(value)
    }
}

impl From<ListRecordsResponse> for ResponseBody {
    fn from(response: ListRecordsResponse) -> Self {
        Self::Records(response)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub id: Option<String>,
    pub status: u16,
    pub body: ResponseBody,
}
