/// Shared test helpers available to unit tests inside the crate and to
/// integration tests via `localtable::testing`.
pub mod live_bench;
pub mod live_runtime;

use crate::config::Config;
use std::collections::HashMap;

/// Build a minimal `Config` suitable for unit/integration tests.
/// Uses the given temporary directory for all file paths so tests are isolated.
pub fn test_config(dir: &std::path::Path) -> Config {
    Config {
        cache_dir: dir.to_path_buf(),
        socket_path: dir.join("test.sock"),
        log_path: dir.join("test.log"),
        api_key: String::new(),
        port: 0,
        memory_capacity_mb: 1,
        disk_capacity_mb: 10,
        default_ttl_seconds: 3600,
        global_rate_per_second: 50,
        per_base_rate_per_second: 5,
        table_ttls: HashMap::new(),
        refresh_ahead: false,
        refresh_threshold: 0.5,
    }
}
