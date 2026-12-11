use anyhow::Result;
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};

use crate::memory::MemoryCache;
use crate::{CacheEntry, CacheStats, Storage, TierStats};

/// Memory cache backed by an injected storage adapter.
pub struct Cache<S> {
    memory: Mutex<MemoryCache>,
    storage: S,
    stats: Mutex<CacheStats>,
    capacity: usize,
    // Prevent a read or a pending write from restoring invalidated data.
    operations: RwLock<()>,
}

impl<S: Storage> Cache<S> {
    pub fn new(memory_capacity: usize, storage: S) -> Self {
        Self {
            memory: Mutex::new(MemoryCache::new(memory_capacity)),
            storage,
            stats: Mutex::new(CacheStats::default()),
            capacity: memory_capacity,
            operations: RwLock::new(()),
        }
    }

    pub async fn get(&self, key: &str) -> Result<Option<Arc<Vec<u8>>>> {
        Ok(self
            .get_with_remaining_ttl(key)
            .await?
            .map(|(data, _)| data))
    }

    pub async fn get_with_remaining_ttl(&self, key: &str) -> Result<Option<(Arc<Vec<u8>>, u32)>> {
        let _read = self.operations.read().await;
        self.stats.lock().await.total_requests += 1;
        {
            let mut memory = self.memory.lock().await;
            if let Some(entry) = memory.get(key) {
                if !entry.is_expired() {
                    let remaining = entry.remaining_ttl().max(1);
                    self.stats.lock().await.memory.hits += 1;
                    return Ok(Some((entry.data.clone(), remaining)));
                }
                memory.remove(key);
            }
        }
        self.stats.lock().await.memory.misses += 1;

        let entry = self.storage.get(key).await?;
        if let Some(entry) = entry {
            if !entry.is_expired() {
                let remaining = entry.remaining_ttl().max(1);
                let data = entry.data.clone();
                self.memory.lock().await.set(entry);
                self.stats.lock().await.storage.hits += 1;
                return Ok(Some((data, remaining)));
            }
            self.storage.delete(key).await?;
        }
        self.stats.lock().await.storage.misses += 1;
        Ok(None)
    }

    pub async fn should_refresh(&self, key: &str, threshold: f64) -> bool {
        let _read = self.operations.read().await;
        if let Some(entry) = self.memory.lock().await.peek(key) {
            return entry.should_refresh(threshold);
        }
        self.storage
            .get(key)
            .await
            .ok()
            .flatten()
            .is_some_and(|entry| entry.should_refresh(threshold))
    }

    pub async fn set(&self, key: String, data: Vec<u8>, ttl: u32) -> Result<()> {
        let _write = self.operations.write().await;
        let entry = CacheEntry::new(key, data, ttl);
        self.storage.set(entry.clone()).await?;
        self.memory.lock().await.set(entry);
        Ok(())
    }

    pub async fn delete(&self, key: &str) -> Result<()> {
        let _write = self.operations.write().await;
        self.storage.delete(key).await?;
        self.memory.lock().await.remove(key);
        Ok(())
    }

    /// Remove matching entries from both tiers. Returns the number of distinct keys removed.
    pub async fn clear_prefix(&self, prefix: &str) -> Result<usize> {
        let _write = self.operations.write().await;
        let mut memory = self.memory.lock().await;
        let keys = memory.keys_with_prefix(prefix);
        let mut memory_only = 0;
        for key in &keys {
            if self.storage.get(key).await?.is_none() {
                memory_only += 1;
            }
        }
        let stored = self.storage.clear_prefix(prefix).await?;
        for key in keys {
            memory.remove(&key);
        }
        Ok(stored + memory_only)
    }

    pub async fn clear(&self) -> Result<usize> {
        self.clear_prefix("").await
    }

    pub async fn stats(&self) -> Result<CacheStats> {
        let _read = self.operations.read().await;
        let memory = self.memory.lock().await;
        let storage = self.storage.stats().await?;
        let stats = self.stats.lock().await;
        let total_hits = stats.memory.hits + stats.storage.hits;
        Ok(CacheStats {
            memory: TierStats {
                hits: stats.memory.hits,
                misses: stats.memory.misses,
                size_bytes: memory.size(),
                capacity_bytes: self.capacity,
                entries: memory.len(),
            },
            storage: TierStats {
                hits: stats.storage.hits,
                misses: stats.storage.misses,
                size_bytes: storage.size_bytes,
                capacity_bytes: storage.capacity_bytes,
                entries: storage.entries,
            },
            hit_rate: if stats.total_requests == 0 {
                0.0
            } else {
                total_hits as f64 / stats.total_requests as f64
            },
            total_requests: stats.total_requests,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct TestStorage(Mutex<HashMap<String, CacheEntry>>);

    impl Storage for Arc<TestStorage> {
        async fn get(&self, key: &str) -> Result<Option<CacheEntry>> {
            Ok(self.0.lock().await.get(key).cloned())
        }
        async fn set(&self, entry: CacheEntry) -> Result<()> {
            self.0.lock().await.insert(entry.key.clone(), entry);
            Ok(())
        }
        async fn delete(&self, key: &str) -> Result<()> {
            self.0.lock().await.remove(key);
            Ok(())
        }
        async fn clear_prefix(&self, prefix: &str) -> Result<usize> {
            let mut entries = self.0.lock().await;
            let before = entries.len();
            entries.retain(|key, _| !key.starts_with(prefix));
            Ok(before - entries.len())
        }
        async fn stats(&self) -> Result<crate::StorageStats> {
            let entries = self.0.lock().await;
            Ok(crate::StorageStats {
                entries: entries.len(),
                size_bytes: entries.values().map(|entry| entry.data.len()).sum(),
                capacity_bytes: 0,
            })
        }
    }

    #[tokio::test]
    async fn reads_promote_storage_entries_and_track_hits() {
        let storage = Arc::new(TestStorage::default());
        let cache = Cache::new(4, storage.clone());
        cache.set("a".into(), vec![1; 4], 60).await.unwrap();
        cache.set("b".into(), vec![2; 4], 60).await.unwrap();
        assert_eq!(storage.0.lock().await.len(), 2);
        assert_eq!(cache.get("a").await.unwrap().unwrap().as_slice(), &[1; 4]);
        assert!(cache.get("a").await.unwrap().is_some());
        assert!(cache.get("missing").await.unwrap().is_none());
        let stats = cache.stats().await.unwrap();
        assert_eq!(stats.storage.hits, 1);
        assert_eq!(stats.memory.hits, 1);
        assert_eq!(stats.total_requests, 3);
    }

    #[tokio::test]
    async fn expiry_and_refresh_ahead_are_distinct() {
        let storage = Arc::new(TestStorage::default());
        let cache = Cache::new(100, storage.clone());
        let mut entry = CacheEntry::new("key".into(), vec![1], 100);
        entry.created_at -= 60;
        storage.set(entry.clone()).await.unwrap();
        assert!(cache.should_refresh("key", 0.5).await);
        assert!(cache.get("key").await.unwrap().is_some());

        cache.set("key".into(), vec![2], 0).await.unwrap();
        assert!(!cache.should_refresh("key", 0.5).await);
        assert!(cache.get("key").await.unwrap().is_none());
        assert!(storage.get("key").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn invalidation_is_complete_when_it_returns() {
        let storage = Arc::new(TestStorage::default());
        let cache = Cache::new(4, storage.clone());
        cache.set("one/a".into(), vec![1; 4], 60).await.unwrap();
        cache.set("one/b".into(), vec![2; 4], 60).await.unwrap();
        cache.set("two/a".into(), vec![3; 4], 60).await.unwrap();
        assert_eq!(cache.clear_prefix("one/").await.unwrap(), 2);
        assert!(cache.get("one/a").await.unwrap().is_none());
        assert!(storage.get("one/b").await.unwrap().is_none());
        assert!(cache.get("two/a").await.unwrap().is_some());
        cache.delete("two/a").await.unwrap();
        assert!(storage.get("two/a").await.unwrap().is_none());
        assert_eq!(cache.clear().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn reads_update_lru_order() {
        let cache = Cache::new(2, Arc::new(TestStorage::default()));
        cache.set("a".into(), vec![1], 60).await.unwrap();
        cache.set("b".into(), vec![2], 60).await.unwrap();
        cache.get("a").await.unwrap();
        cache.set("c".into(), vec![3], 60).await.unwrap();
        let memory = cache.memory.lock().await;
        assert!(memory.peek("a").is_some());
        assert!(memory.peek("b").is_none());
    }
}
