use anyhow::Result;
use std::sync::Arc;

use crate::airtable::{AirtableClient, RateLimiter};
use crate::cache::CacheManager;
use crate::config::Config;

/// Shared daemon state used by both HTTP and Unix transports.
pub struct AppState {
    pub cache: Arc<CacheManager>,
    pub airtable: Arc<AirtableClient>,
    pub config: Config,
}

impl AppState {
    /// Build the shared application state from configuration.
    pub fn new(config: Config) -> Result<Self> {
        let cache = Arc::new(CacheManager::new(config.clone())?);
        let rate_limiter = Arc::new(RateLimiter::new(
            config.global_rate_per_second,
            config.per_base_rate_per_second,
        ));
        let airtable = Arc::new(AirtableClient::new(config.api_key.clone(), rate_limiter)?);

        Ok(Self {
            cache,
            airtable,
            config,
        })
    }
}
