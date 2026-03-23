use anyhow::Result;
use dashmap::DashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{debug, warn};

use crate::cache::{lru::LRUCache, storage::DiskStorage};
use crate::config::Config;
use crate::types::{CacheEntry, CacheStats, L1Stats, L2Stats};

/// Cache manager with L1 (memory) and L2 (disk) tiers
pub struct CacheManager {
    l1: Arc<RwLock<LRUCache>>,
    l2: Arc<DiskStorage>,
    stats: Arc<DashMap<String, u64>>,
    config: Config,
}

impl CacheManager {
    pub fn new(config: Config) -> Result<Self> {
        let l1_capacity = config.l1_max_size_mb * 1024 * 1024;
        let l1 = Arc::new(RwLock::new(LRUCache::new(l1_capacity)));

        let l2 = Arc::new(DiskStorage::new(
            config.cache_dir.clone(),
            config.l2_max_size_mb * 1024 * 1024,
        )?);

        let stats = Arc::new(DashMap::new());
        stats.insert("l1_hits".to_string(), 0);
        stats.insert("l1_misses".to_string(), 0);
        stats.insert("l2_hits".to_string(), 0);
        stats.insert("l2_misses".to_string(), 0);
        stats.insert("total_requests".to_string(), 0);

        Ok(Self {
            l1,
            l2,
            stats,
            config,
        })
    }

    /// Get value from cache (L1 -> L2 hierarchy)
    pub async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.inc_stat("total_requests");

        // Try L1 first
        {
            let mut l1 = self.l1.write().await;
            if let Some(entry) = l1.get(key) {
                if !entry.is_expired() {
                    debug!("L1 cache hit: {}", key);
                    self.inc_stat("l1_hits");
                    return Ok(Some(entry.data.clone()));
                } else {
                    debug!("L1 entry expired: {}", key);
                    l1.remove(key);
                }
            }
        }

        self.inc_stat("l1_misses");

        // Try L2
        match self.l2.get(key).await {
            Ok(Some(entry)) => {
                if !entry.is_expired() {
                    debug!("L2 cache hit: {}", key);
                    self.inc_stat("l2_hits");

                    // Promote to L1 only if L1 doesn't already have a newer version
                    let mut l1 = self.l1.write().await;
                    if let Some(existing) = l1.peek(key) {
                        if existing.created_at >= entry.created_at {
                            // L1 already has newer data; skip promotion
                            return Ok(Some(entry.data));
                        }
                    }
                    l1.set(entry.clone());

                    Ok(Some(entry.data))
                } else {
                    debug!("L2 entry expired: {}", key);
                    self.l2.delete(key).await?;
                    self.inc_stat("l2_misses");
                    Ok(None)
                }
            }
            Ok(None) => {
                self.inc_stat("l2_misses");
                Ok(None)
            }
            Err(e) => {
                warn!("L2 read error: {}", e);
                self.inc_stat("l2_misses");
                Ok(None)
            }
        }
    }

    /// Check if a cached entry should be revalidated in the background.
    /// Returns true if the entry exists and has exceeded the revalidation threshold.
    pub async fn should_revalidate(&self, key: &str, threshold: f64) -> bool {
        // Check L1 first
        {
            let l1 = self.l1.read().await;
            if let Some(entry) = l1.peek(key) {
                let now = chrono::Utc::now().timestamp();
                let age = now - entry.created_at;
                let ttl = entry.ttl as i64;
                return ttl > 0 && age as f64 / ttl as f64 > threshold;
            }
        }

        // Check L2
        if let Ok(Some(entry)) = self.l2.get(key).await {
            let now = chrono::Utc::now().timestamp();
            let age = now - entry.created_at;
            let ttl = entry.ttl as i64;
            return ttl > 0 && age as f64 / ttl as f64 > threshold;
        }

        false
    }

    /// Set value in cache (L1 + L2)
    pub async fn set(&self, key: String, data: Vec<u8>, ttl: u32) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        let size = data.len();

        let entry = CacheEntry {
            key: key.clone(),
            data,
            created_at: now,
            accessed_at: now,
            ttl,
            size,
            access_count: 0,
        };

        // Set in L1
        {
            let mut l1 = self.l1.write().await;
            l1.set(entry.clone());
        }

        // Set in L2 (async, non-blocking)
        let l2 = self.l2.clone();
        let entry_clone = entry;
        tokio::spawn(async move {
            if let Err(e) = l2.set(entry_clone).await {
                warn!("L2 write error: {}", e);
            }
        });

        Ok(())
    }

    /// Delete key from cache
    pub async fn delete(&self, key: &str) -> Result<()> {
        {
            let mut l1 = self.l1.write().await;
            l1.remove(key);
        }

        self.l2.delete(key).await?;

        Ok(())
    }

    /// Clear all cache
    pub async fn clear(&self) -> Result<usize> {
        let mut count = 0;

        {
            let mut l1 = self.l1.write().await;
            count += l1.len();
            l1.clear();
        }

        self.l2.clear().await?;

        Ok(count)
    }

    /// Clear cache by scope (base: or table: prefix)
    pub async fn clear_scope(&self, scope: &str) -> Result<usize> {
        if scope.starts_with("base:") || scope.starts_with("table:") {
            // Selective clear: remove matching keys from L1
            let prefix = if scope.starts_with("base:") {
                let base_id = scope.strip_prefix("base:").unwrap();
                format!("base:{}:", base_id)
            } else {
                // table:base_id:table_id -> base:base_id:table:table_id
                let rest = scope.strip_prefix("table:").unwrap();
                let parts: Vec<&str> = rest.split(':').collect();
                if parts.len() == 2 {
                    format!("base:{}:table:{}", parts[0], parts[1])
                } else {
                    return Ok(0);
                }
            };

            let mut count = 0;
            {
                let mut l1 = self.l1.write().await;
                let keys: Vec<String> = l1.keys_with_prefix(&prefix);
                for key in &keys {
                    l1.remove(key);
                    count += 1;
                }
            }

            // Also clear from L2 via disk
            self.l2.clear_prefix(&prefix).await?;

            Ok(count)
        } else {
            self.clear().await
        }
    }

    /// Get cache statistics
    pub async fn get_stats(&self) -> CacheStats {
        let l1 = self.l1.read().await;

        let l1_hits = self.get_stat("l1_hits");
        let l1_misses = self.get_stat("l1_misses");
        let l2_hits = self.get_stat("l2_hits");
        let l2_misses = self.get_stat("l2_misses");
        let total_requests = self.get_stat("total_requests");

        let total_hits = l1_hits + l2_hits;
        let hit_rate = if total_requests > 0 {
            total_hits as f64 / total_requests as f64
        } else {
            0.0
        };

        let l1_capacity = self.config.l1_max_size_mb * 1024 * 1024;
        let l2_capacity = self.config.l2_max_size_mb * 1024 * 1024;

        // Collect real L2 metrics.
        let l2_size = self.l2.size_bytes();
        let l2_entries = self.l2.entry_count().await;

        CacheStats {
            l1: L1Stats {
                hits: l1_hits,
                misses: l1_misses,
                size_bytes: l1.size(),
                capacity_bytes: l1_capacity,
                entries: l1.len(),
            },
            l2: L2Stats {
                hits: l2_hits,
                misses: l2_misses,
                size_bytes: l2_size,
                capacity_bytes: l2_capacity,
                entries: l2_entries,
            },
            hit_rate,
            total_requests,
        }
    }

    fn inc_stat(&self, key: &str) {
        self.stats
            .entry(key.to_string())
            .and_modify(|v| *v += 1)
            .or_insert(1);
    }

    fn get_stat(&self, key: &str) -> u64 {
        self.stats.get(key).map(|v| *v).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    use crate::testing::test_config;

    #[tokio::test]
    async fn test_set_and_get() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();
        let config = test_config(dir.path());
        let manager = CacheManager::new(config).unwrap();

        let key = "base:app1:table:tbl1".to_string();
        let data = b"hello world".to_vec();

        manager.set(key.clone(), data.clone(), 3600).await.unwrap();

        // Small delay for L2 async write
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let result = manager.get(&key).await.unwrap();
        assert!(result.is_some());
        assert_eq!(result.unwrap(), data);
    }

    #[tokio::test]
    async fn test_get_nonexistent() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();
        let config = test_config(dir.path());
        let manager = CacheManager::new(config).unwrap();

        let result = manager.get("base:nonexistent:table:nope").await.unwrap();
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn test_delete() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();
        let config = test_config(dir.path());
        let manager = CacheManager::new(config).unwrap();

        let key = "base:app1:table:tbl1".to_string();
        manager
            .set(key.clone(), b"data".to_vec(), 3600)
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        manager.delete(&key).await.unwrap();

        let result = manager.get(&key).await.unwrap();
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn test_clear() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();
        let config = test_config(dir.path());
        let manager = CacheManager::new(config).unwrap();

        manager
            .set("base:a:table:1".to_string(), b"d1".to_vec(), 3600)
            .await
            .unwrap();
        manager
            .set("base:a:table:2".to_string(), b"d2".to_vec(), 3600)
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let count = manager.clear().await.unwrap();
        assert_eq!(count, 2);

        assert!(manager.get("base:a:table:1").await.unwrap().is_none());
        assert!(manager.get("base:a:table:2").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn test_expired_entry() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();
        let config = test_config(dir.path());
        let manager = CacheManager::new(config).unwrap();

        let key = "base:app1:table:tbl1".to_string();
        // TTL of 0 means immediately expired
        manager.set(key.clone(), b"data".to_vec(), 0).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        // Entry should be expired (ttl=0, so now - created_at >= 0 is always true)
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let result = manager.get(&key).await.unwrap();
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn test_stats() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();
        let config = test_config(dir.path());
        let manager = CacheManager::new(config).unwrap();

        let key = "base:app1:table:tbl1".to_string();
        manager
            .set(key.clone(), b"data".to_vec(), 3600)
            .await
            .unwrap();

        // Hit
        let _ = manager.get(&key).await;
        // Miss
        let _ = manager.get("base:nope:table:nope").await;

        let stats = manager.get_stats().await;
        assert_eq!(stats.total_requests, 2);
        assert!(stats.l1.hits >= 1);
    }

    #[tokio::test]
    async fn test_should_revalidate() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bases")).unwrap();
        let config = test_config(dir.path());
        let manager = CacheManager::new(config).unwrap();

        let key = "base:app1:table:tbl1".to_string();
        // TTL of 10 seconds — large enough to avoid timing flakes
        manager
            .set(key.clone(), b"data".to_vec(), 10)
            .await
            .unwrap();

        // Immediately, should NOT need revalidation (threshold 0.8 = 8s)
        assert!(!manager.should_revalidate(&key, 0.8).await);

        // After 2 seconds, age/ttl = 0.2 — still below 0.8, no revalidation
        tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
        assert!(!manager.should_revalidate(&key, 0.8).await);

        // But with threshold 0.1 (= 1s), age 2s should trigger revalidation
        assert!(manager.should_revalidate(&key, 0.1).await);
    }
}
