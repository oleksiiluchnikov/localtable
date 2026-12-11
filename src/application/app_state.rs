use anyhow::{Context, Result};
use dashmap::DashMap;
use localtable_core::Cache;
use std::sync::Arc;
use std::time::Duration;

use crate::adapters::{
    airtable::{AirtableClient, RateLimiter},
    file_storage::FileStorage,
};
use crate::config::Config;

/// Composition root for the daemon. The cache core does not depend on this type.
pub struct AppState {
    pub cache: Arc<Cache<FileStorage>>,
    pub airtable: Arc<AirtableClient>,
    pub config: Config,
    pub refreshing_keys: Arc<DashMap<String, ()>>,
}

impl AppState {
    pub fn new(config: Config) -> Result<Self> {
        let storage = FileStorage::new(
            config.cache_dir.join("entries"),
            config.disk_capacity_mb * 1024 * 1024,
        )?;
        let cache = Arc::new(Cache::new(config.memory_capacity_mb * 1024 * 1024, storage));
        let rate_limiter = Arc::new(RateLimiter::new(
            config.global_rate_per_second,
            config.per_base_rate_per_second,
        ));
        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .context("Failed to create HTTP client")?;
        let airtable = Arc::new(AirtableClient::new(
            http_client,
            config.api_key.clone(),
            rate_limiter,
        ));
        Ok(Self {
            cache,
            airtable,
            config,
            refreshing_keys: Arc::new(DashMap::new()),
        })
    }
}
