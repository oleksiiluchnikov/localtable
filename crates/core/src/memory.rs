use crate::CacheEntry;
use lru::LruCache as LruCacheInner;

/// O(1) LRU cache backed by the `lru` crate, with byte-level size tracking.
/// Entry-count is unbounded; eviction is driven purely by total byte size.
pub struct MemoryCache {
    capacity: usize,
    size: usize,
    inner: LruCacheInner<String, CacheEntry>,
}

impl MemoryCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            size: 0,
            // `unbounded()` does not pre-allocate for a large number of entries.
            inner: LruCacheInner::unbounded(),
        }
    }

    /// Get a cache entry, promoting it to most-recently-used.
    pub fn get(&mut self, key: &str) -> Option<&CacheEntry> {
        self.inner.get(key)
    }

    /// Insert or update a cache entry, evicting LRU entries until under capacity.
    pub fn set(&mut self, entry: CacheEntry) {
        let key = entry.key.clone();
        let size = entry.data.len();

        // Account for an existing entry being replaced.
        if let Some(old) = self.inner.pop(&key) {
            self.size -= old.data.len();
        }

        // An oversized entry must not evict unrelated entries.
        if size > self.capacity {
            return;
        }

        // Evict LRU entries until there is room.
        while self.size + size > self.capacity {
            if let Some((_, evicted)) = self.inner.pop_lru() {
                self.size -= evicted.data.len();
            } else {
                break;
            }
        }

        self.size += size;
        self.inner.put(key, entry);
    }

    /// Remove an entry by key.
    pub fn remove(&mut self, key: &str) -> Option<CacheEntry> {
        if let Some(entry) = self.inner.pop(key) {
            self.size -= entry.data.len();
            Some(entry)
        } else {
            None
        }
    }

    /// Clear all entries.
    #[cfg(test)]
    pub fn clear(&mut self) {
        self.inner.clear();
        self.size = 0;
    }

    /// Number of entries in the cache.
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    /// Total byte size of all entries.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Read an entry without updating access order (for refresh checks).
    pub fn peek(&self, key: &str) -> Option<&CacheEntry> {
        self.inner.peek(key)
    }

    /// Return all keys whose string representation starts with the given prefix.
    pub fn keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        self.inner
            .iter()
            .filter_map(|(k, _)| {
                if k.starts_with(prefix) {
                    Some(k.clone())
                } else {
                    None
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn make_entry(key: &str, size: usize) -> CacheEntry {
        CacheEntry::new(key.to_string(), vec![0; size], 3600)
    }

    #[test]
    fn test_basic_set_and_get() {
        let mut cache = MemoryCache::new(1024);
        cache.set(make_entry("key1", 100));

        let entry = cache.get("key1");
        assert!(entry.is_some());
        assert_eq!(entry.unwrap().key, "key1");
        assert_eq!(entry.unwrap().data.len(), 100);
    }

    #[test]
    fn test_get_nonexistent() {
        let mut cache = MemoryCache::new(1024);
        assert!(cache.get("missing").is_none());
    }

    #[test]
    fn test_overwrite_existing_key() {
        let mut cache = MemoryCache::new(1024);
        cache.set(make_entry("key1", 100));
        cache.set(make_entry("key1", 200));

        assert_eq!(cache.len(), 1);
        assert_eq!(cache.size(), 200);
        assert_eq!(cache.get("key1").unwrap().data.len(), 200);
    }

    #[test]
    fn test_remove() {
        let mut cache = MemoryCache::new(1024);
        cache.set(make_entry("key1", 100));

        let removed = cache.remove("key1");
        assert!(removed.is_some());
        assert_eq!(removed.unwrap().key, "key1");
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.size(), 0);
    }

    #[test]
    fn test_remove_nonexistent() {
        let mut cache = MemoryCache::new(1024);
        assert!(cache.remove("missing").is_none());
    }

    #[test]
    fn test_clear() {
        let mut cache = MemoryCache::new(1024);
        cache.set(make_entry("key1", 100));
        cache.set(make_entry("key2", 200));

        cache.clear();
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.size(), 0);
        assert!(cache.get("key1").is_none());
    }

    #[test]
    fn test_eviction_when_full() {
        // Capacity of 250 bytes; insert 3 entries of 100 each.
        // Third insert should evict the LRU entry (first inserted).
        let mut cache = MemoryCache::new(250);
        cache.set(make_entry("a", 100));
        cache.set(make_entry("b", 100));
        cache.set(make_entry("c", 100));

        // "a" should have been evicted (oldest, LRU)
        assert!(cache.get("a").is_none());
        assert!(cache.get("b").is_some());
        assert!(cache.get("c").is_some());
        assert_eq!(cache.len(), 2);
        assert!(cache.size() <= 250);
    }

    #[test]
    fn test_lru_order_updated_on_get() {
        // Access "a" after inserting a,b so "b" becomes LRU
        let mut cache = MemoryCache::new(250);
        cache.set(make_entry("a", 100));
        cache.set(make_entry("b", 100));

        // Access "a" to make it most-recently-used
        let _ = cache.get("a");

        // Insert "c" — should evict "b" (now LRU), not "a"
        cache.set(make_entry("c", 100));

        assert!(cache.get("a").is_some());
        assert!(cache.get("b").is_none());
        assert!(cache.get("c").is_some());
    }

    #[test]
    fn test_entry_too_large_for_cache() {
        let mut cache = MemoryCache::new(50);
        cache.set(make_entry("big", 100));

        // Entry larger than capacity should not be inserted
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.size(), 0);
    }

    #[test]
    fn oversized_replacement_does_not_evict_other_keys() {
        let mut cache = MemoryCache::new(2);
        cache.set(make_entry("a", 1));
        cache.set(make_entry("b", 1));
        cache.set(make_entry("a", 3));
        assert!(cache.get("a").is_none());
        assert!(cache.get("b").is_some());
        assert_eq!(cache.size(), 1);
    }

    #[test]
    fn test_peek_does_not_update_order() {
        let mut cache = MemoryCache::new(250);
        cache.set(make_entry("a", 100));
        cache.set(make_entry("b", 100));

        // Peek at "a" — should NOT update LRU order
        let peeked = cache.peek("a");
        assert!(peeked.is_some());
        assert_eq!(peeked.unwrap().key, "a");

        // Insert "c" — should evict "a" (still LRU despite peek)
        cache.set(make_entry("c", 100));
        assert!(cache.get("a").is_none());
        assert!(cache.get("b").is_some());
        assert!(cache.get("c").is_some());
    }

    #[test]
    fn test_peek_nonexistent() {
        let cache = MemoryCache::new(1024);
        assert!(cache.peek("missing").is_none());
    }

    #[test]
    fn test_keys_with_prefix() {
        let mut cache = MemoryCache::new(4096);
        cache.set(make_entry("one/a", 10));
        cache.set(make_entry("one/b", 10));
        cache.set(make_entry("two/a", 10));

        let mut keys = cache.keys_with_prefix("one/");
        keys.sort();
        assert_eq!(keys, vec!["one/a", "one/b"]);

        let keys2 = cache.keys_with_prefix("two/");
        assert_eq!(keys2.len(), 1);
        assert_eq!(keys2[0], "two/a");

        let keys3 = cache.keys_with_prefix("three/");
        assert!(keys3.is_empty());
    }

    #[test]
    fn test_size_tracking() {
        let mut cache = MemoryCache::new(1024);
        assert_eq!(cache.size(), 0);

        cache.set(make_entry("a", 100));
        assert_eq!(cache.size(), 100);

        cache.set(make_entry("b", 200));
        assert_eq!(cache.size(), 300);

        cache.remove("a");
        assert_eq!(cache.size(), 200);

        cache.clear();
        assert_eq!(cache.size(), 0);
    }
}
