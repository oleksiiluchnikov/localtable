use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub cache_dir: PathBuf,
    pub socket_path: PathBuf,
    pub log_path: PathBuf,
    pub api_key: String,

    #[serde(default = "default_port")]
    pub port: u16,

    #[serde(default = "default_l1_max_size")]
    pub l1_max_size_mb: usize,

    #[serde(default = "default_l2_max_size")]
    pub l2_max_size_mb: usize,

    #[serde(default = "default_ttl")]
    pub default_ttl_seconds: u32,

    #[serde(default = "default_global_rate")]
    pub global_rate_per_second: u32,

    #[serde(default = "default_per_base_rate")]
    pub per_base_rate_per_second: u32,

    /// Per-table TTL overrides: "base_id:table_id" -> TTL in seconds
    #[serde(default)]
    pub table_ttls: HashMap<String, u32>,

    /// Enable stale-while-revalidate (serve stale, refresh in background)
    #[serde(default = "default_stale_while_revalidate")]
    pub stale_while_revalidate: bool,

    /// Revalidate when TTL is this fraction expired (0.0-1.0, default 0.5)
    #[serde(default = "default_revalidate_threshold")]
    pub revalidate_threshold: f64,
}

fn default_port() -> u16 {
    8899
}

fn default_l1_max_size() -> usize {
    50
}

fn default_l2_max_size() -> usize {
    500
}

fn default_ttl() -> u32 {
    3600
}

fn default_global_rate() -> u32 {
    10
}

fn default_per_base_rate() -> u32 {
    5
}

fn default_stale_while_revalidate() -> bool {
    true
}

fn default_revalidate_threshold() -> f64 {
    0.5
}

impl Config {
    pub fn load() -> Result<Self> {
        // Upstream Airtable credentials are optional at daemon start — consumers can
        // supply them per request when self-managed or multi-tenant usage is required.
        let api_key = std::env::var("AIRTABLE_API_KEY").unwrap_or_default();

        // Resolve cache directory (XDG_CACHE_HOME or fallback)
        let cache_dir = Self::resolve_cache_dir()?;
        let config_dir = Self::resolve_config_dir()?;

        // Ensure directories exist
        std::fs::create_dir_all(&cache_dir)?;
        std::fs::create_dir_all(cache_dir.join("bases"))?;
        std::fs::create_dir_all(cache_dir.join("locks"))?;
        std::fs::create_dir_all(&config_dir)?;

        let socket_path = cache_dir.join("localtable.sock");
        let log_path = config_dir.join("daemon.log");

        // Try to load config file
        let config_file = config_dir.join("config.toml");
        if config_file.exists() {
            let content = std::fs::read_to_string(&config_file)?;
            let mut config: Config = toml::from_str(&content)?;
            config.api_key = api_key;
            config.cache_dir = cache_dir;
            config.socket_path = socket_path;
            config.log_path = log_path;
            Ok(config)
        } else {
            Ok(Config {
                cache_dir,
                socket_path,
                log_path,
                api_key,
                port: default_port(),
                l1_max_size_mb: default_l1_max_size(),
                l2_max_size_mb: default_l2_max_size(),
                default_ttl_seconds: default_ttl(),
                global_rate_per_second: default_global_rate(),
                per_base_rate_per_second: default_per_base_rate(),
                table_ttls: HashMap::new(),
                stale_while_revalidate: default_stale_while_revalidate(),
                revalidate_threshold: default_revalidate_threshold(),
            })
        }
    }

    /// Get TTL for a specific base/table, falling back to default
    pub fn ttl_for(&self, base_id: &str, table_id: &str) -> u32 {
        let key = format!("{}:{}", base_id, table_id);
        self.table_ttls
            .get(&key)
            .copied()
            .unwrap_or(self.default_ttl_seconds)
    }

    pub fn resolve_cache_dir() -> Result<PathBuf> {
        if let Ok(dir) = std::env::var("LOCALTABLE_CACHE_DIR") {
            return Ok(PathBuf::from(dir));
        }

        if let Ok(dir) = std::env::var("AIRTABLE_CACHE_DIR") {
            return Ok(PathBuf::from(dir));
        }

        if let Some(cache_home) = dirs::cache_dir() {
            return Ok(cache_home.join("localtable"));
        }

        // Fallback to temp
        let temp = std::env::temp_dir();
        Ok(temp.join("localtable"))
    }

    pub fn resolve_config_dir() -> Result<PathBuf> {
        if let Some(config_home) = dirs::config_dir() {
            return Ok(config_home.join("localtable"));
        }

        // Fallback to home
        if let Some(home) = dirs::home_dir() {
            return Ok(home.join(".config").join("localtable"));
        }

        anyhow::bail!("Could not resolve config directory")
    }
}
