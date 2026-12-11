use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(skip)]
    pub cache_dir: PathBuf,
    #[serde(skip)]
    pub socket_path: PathBuf,
    #[serde(skip)]
    pub log_path: PathBuf,
    #[serde(skip)]
    pub api_key: String,

    #[serde(default = "default_port")]
    pub port: u16,

    #[serde(default = "default_memory_capacity")]
    pub memory_capacity_mb: usize,

    #[serde(default = "default_disk_capacity")]
    pub disk_capacity_mb: usize,

    #[serde(default = "default_ttl")]
    pub default_ttl_seconds: u32,

    #[serde(default = "default_global_rate")]
    pub global_rate_per_second: u32,

    #[serde(default = "default_per_base_rate")]
    pub per_base_rate_per_second: u32,

    /// Per-table TTL overrides: "base_id:table_id" -> TTL in seconds
    #[serde(default)]
    pub table_ttls: HashMap<String, u32>,

    /// Refresh a still-valid entry in the background before its TTL expires.
    #[serde(default = "default_refresh_ahead")]
    pub refresh_ahead: bool,

    /// Refresh when this fraction of the TTL has elapsed.
    #[serde(default = "default_refresh_threshold")]
    pub refresh_threshold: f64,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Config")
            .field("port", &self.port)
            .field("api_key", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

fn default_port() -> u16 {
    8899
}

fn default_memory_capacity() -> usize {
    50
}

fn default_disk_capacity() -> usize {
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

fn default_refresh_ahead() -> bool {
    true
}

fn default_refresh_threshold() -> f64 {
    0.5
}

impl Config {
    pub fn load() -> Result<Self> {
        // Direct Airtable requests can supply credentials when the daemon has none.
        let api_key = std::env::var("AIRTABLE_API_KEY").unwrap_or_default();

        // Resolve cache directory (XDG_CACHE_HOME or fallback)
        let cache_dir = Self::resolve_cache_dir()?;
        let config_dir = Self::resolve_config_dir()?;

        // Ensure directories exist with owner-only permissions on Unix.
        std::fs::create_dir_all(&cache_dir)?;
        std::fs::create_dir_all(&config_dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cache_dir, std::fs::Permissions::from_mode(0o700))?;
            std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o700))?;
        }

        let socket_path = cache_dir.join("localtable.sock");
        let log_path = config_dir.join("daemon.log");

        // Try to load config file
        let config_file = config_dir.join("config.toml");
        let config = if config_file.exists() {
            let content = std::fs::read_to_string(&config_file)?;
            let mut config: Config = toml::from_str(&content)?;
            config.api_key = api_key;
            config.cache_dir = cache_dir;
            config.socket_path = socket_path;
            config.log_path = log_path;
            config
        } else {
            Config {
                cache_dir,
                socket_path,
                log_path,
                api_key,
                port: default_port(),
                memory_capacity_mb: default_memory_capacity(),
                disk_capacity_mb: default_disk_capacity(),
                default_ttl_seconds: default_ttl(),
                global_rate_per_second: default_global_rate(),
                per_base_rate_per_second: default_per_base_rate(),
                table_ttls: HashMap::new(),
                refresh_ahead: default_refresh_ahead(),
                refresh_threshold: default_refresh_threshold(),
            }
        };

        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        if self.global_rate_per_second == 0 {
            anyhow::bail!("global_rate_per_second must be greater than 0");
        }
        if self.per_base_rate_per_second == 0 {
            anyhow::bail!("per_base_rate_per_second must be greater than 0");
        }
        if !(self.refresh_threshold > 0.0 && self.refresh_threshold < 1.0) {
            anyhow::bail!("refresh_threshold must be between 0.0 and 1.0 (exclusive)");
        }
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_reject_unknown_and_secret_fields() {
        let config: Config = toml::from_str("").unwrap();
        assert_eq!(config.port, 8899);
        assert!(config.api_key.is_empty());
        assert!(toml::from_str::<Config>("l1_max_size_mb = 50").is_err());
        assert!(toml::from_str::<Config>("stale_while_revalidate = true").is_err());
        assert!(toml::from_str::<Config>("api_key = 'not-config-data'").is_err());
        assert!(toml::from_str::<Config>("upstream = 'unknown'").is_err());
    }

    #[test]
    fn debug_redacts_api_key() {
        let mut config: Config = toml::from_str("").unwrap();
        config.api_key = "pat_secret_test_token".to_string();
        let debug = format!("{config:?}");
        assert!(!debug.contains("pat_secret_test_token"));
        assert!(debug.contains("[REDACTED]"));
    }

    #[test]
    fn runtime_paths_are_not_toml_configuration() {
        for field in ["cache_dir", "socket_path", "log_path"] {
            let input = format!("{field} = '/tmp/localtable'");
            assert!(toml::from_str::<Config>(&input).is_err(), "{field}");
        }

        let mut config: Config = toml::from_str("").unwrap();
        config.cache_dir = PathBuf::from("/tmp/cache");
        config.socket_path = PathBuf::from("/tmp/cache/localtable.sock");
        config.log_path = PathBuf::from("/tmp/daemon.log");
        let serialized = toml::to_string(&config).unwrap();
        for field in ["cache_dir", "socket_path", "log_path"] {
            assert!(!serialized.contains(field), "{field}");
        }
    }

    #[test]
    fn validate_rejects_zero_rates_and_out_of_range_threshold() {
        let mut config: Config = toml::from_str("").unwrap();
        assert!(config.validate().is_ok());

        config.global_rate_per_second = 0;
        assert!(config.validate().is_err());

        config.global_rate_per_second = 10;
        config.per_base_rate_per_second = 0;
        assert!(config.validate().is_err());

        config.per_base_rate_per_second = 5;
        config.refresh_threshold = 0.0;
        assert!(config.validate().is_err());
        config.refresh_threshold = 1.0;
        assert!(config.validate().is_err());
        config.refresh_threshold = f64::NAN;
        assert!(config.validate().is_err());
    }
}
