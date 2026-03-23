use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Cache entry stored in memory and disk
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheEntry {
    pub key: String,
    pub data: Vec<u8>, // MessagePack-encoded
    pub created_at: i64,
    pub accessed_at: i64,
    pub ttl: u32,
    pub size: usize,
    pub access_count: u64,
}

impl CacheEntry {
    pub fn is_expired(&self) -> bool {
        let now = chrono::Utc::now().timestamp();
        now - self.created_at >= self.ttl as i64
    }
}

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
#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub id: Option<String>,
    pub status: u16,
    pub body: serde_json::Value,
}

/// Airtable record
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AirtableRecord {
    pub id: String,
    pub fields: HashMap<String, serde_json::Value>,
    #[serde(rename = "createdTime")]
    pub created_time: String,
}

/// Airtable API response
#[derive(Debug, Serialize, Deserialize)]
pub struct AirtableResponse {
    pub records: Vec<AirtableRecord>,
    pub offset: Option<String>,
}

/// Cache statistics
#[derive(Debug, Serialize, Deserialize)]
pub struct CacheStats {
    pub l1: L1Stats,
    pub l2: L2Stats,
    pub hit_rate: f64,
    pub total_requests: u64,
}

/// L1 cache statistics.
#[derive(Debug, Serialize, Deserialize)]
pub struct L1Stats {
    pub hits: u64,
    pub misses: u64,
    pub size_bytes: usize,
    pub capacity_bytes: usize,
    pub entries: usize,
}

/// L2 cache statistics.
#[derive(Debug, Serialize, Deserialize)]
pub struct L2Stats {
    pub hits: u64,
    pub misses: u64,
    pub size_bytes: usize,
    pub capacity_bytes: usize,
    pub entries: usize,
}
