/// Shared test helpers available to unit tests inside the crate and to
/// integration tests via `localtable::testing`.
use crate::config::Config;
use std::collections::HashMap;

/// Build a minimal `Config` suitable for unit/integration tests.
/// Uses the given temporary directory for all file paths so tests are isolated.
pub fn test_config(dir: &std::path::Path) -> Config {
    Config {
        cache_dir: dir.to_path_buf(),
        socket_path: dir.join("test.sock"),
        log_path: dir.join("test.log"),
        api_key: "fake_api_key_for_tests".to_string(),
        port: 0,
        l1_max_size_mb: 1,
        l2_max_size_mb: 10,
        default_ttl_seconds: 3600,
        global_rate_per_second: 50,
        per_base_rate_per_second: 5,
        table_ttls: HashMap::new(),
        stale_while_revalidate: false,
        revalidate_threshold: 0.5,
    }
}
