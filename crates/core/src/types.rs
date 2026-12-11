use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheEntry {
    pub key: String,
    pub data: Arc<Vec<u8>>,
    pub created_at: u64,
    pub ttl: u32,
}

impl CacheEntry {
    pub fn new(key: String, data: Vec<u8>, ttl: u32) -> Self {
        Self {
            key,
            data: Arc::new(data),
            created_at: now(),
            ttl,
        }
    }

    pub fn is_expired(&self) -> bool {
        now().saturating_sub(self.created_at) >= u64::from(self.ttl)
    }

    pub fn remaining_ttl(&self) -> u32 {
        let elapsed = now().saturating_sub(self.created_at);
        u64::from(self.ttl)
            .saturating_sub(elapsed)
            .try_into()
            .unwrap_or(u32::MAX)
    }

    pub fn should_refresh(&self, threshold: f64) -> bool {
        !self.is_expired()
            && now().saturating_sub(self.created_at) as f64 > f64::from(self.ttl) * threshold
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct CacheStats {
    pub memory: TierStats,
    pub storage: TierStats,
    pub hit_rate: f64,
    pub total_requests: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct TierStats {
    pub hits: u64,
    pub misses: u64,
    pub size_bytes: usize,
    pub capacity_bytes: usize,
    pub entries: usize,
}
