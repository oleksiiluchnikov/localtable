use anyhow::{Context, Result};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::{debug, warn};

use crate::types::CacheEntry;

/// Disk storage for L2 cache using MessagePack.
///
/// Enforces a soft size cap: after each `set`, if the total size on disk
/// exceeds `max_size`, the oldest entries (by `created_at`) are evicted
/// until the cache is under the limit.
pub struct DiskStorage {
    base_dir: PathBuf,
    max_size: usize,
    /// Approximate total byte size of serialised entries on disk.
    current_size: Arc<AtomicUsize>,
}

impl DiskStorage {
    pub fn new(base_dir: PathBuf, max_size: usize) -> Result<Self> {
        Ok(Self {
            base_dir,
            max_size,
            current_size: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// Approximate disk usage in bytes (updated on set/delete/clear).
    pub fn size_bytes(&self) -> usize {
        self.current_size.load(Ordering::Relaxed)
    }

    /// Count entries by walking the bases directory tree.
    pub async fn entry_count(&self) -> usize {
        let bases_dir = self.base_dir.join("bases");
        count_mpack_files(&bases_dir).await
    }

    /// Get cache entry from disk.
    pub async fn get(&self, key: &str) -> Result<Option<CacheEntry>> {
        let file_path = self.key_to_path(key);

        if !file_path.exists() {
            return Ok(None);
        }

        let mut file = fs::File::open(&file_path)
            .await
            .context("Failed to open cache file")?;

        let mut buffer = Vec::new();
        file.read_to_end(&mut buffer)
            .await
            .context("Failed to read cache file")?;

        match rmp_serde::from_slice::<CacheEntry>(&buffer) {
            Ok(entry) => {
                debug!("Loaded cache entry from disk: {}", key);
                Ok(Some(entry))
            }
            Err(e) => {
                warn!("Failed to deserialize cache entry {}: {}", key, e);
                // Delete corrupted file and adjust size counter.
                let file_size = buffer.len();
                let _ = fs::remove_file(&file_path).await;
                self.current_size.fetch_sub(
                    file_size.min(self.current_size.load(Ordering::Relaxed)),
                    Ordering::Relaxed,
                );
                Ok(None)
            }
        }
    }

    /// Set cache entry to disk, then enforce the size cap.
    pub async fn set(&self, entry: CacheEntry) -> Result<()> {
        let file_path = self.key_to_path(&entry.key);

        // Track the old file size (if overwriting).
        let old_size = if file_path.exists() {
            fs::metadata(&file_path)
                .await
                .map(|m| m.len() as usize)
                .unwrap_or(0)
        } else {
            0
        };

        // Ensure parent directory exists.
        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent)
                .await
                .context("Failed to create cache directory")?;
        }

        // Serialize entry.
        let data = rmp_serde::to_vec(&entry).context("Failed to serialize cache entry")?;
        let new_size = data.len();

        // Write to file.
        let mut file = fs::File::create(&file_path)
            .await
            .context("Failed to create cache file")?;
        file.write_all(&data)
            .await
            .context("Failed to write cache file")?;

        debug!("Saved cache entry to disk: {}", entry.key);

        // Update size counter.
        if new_size >= old_size {
            self.current_size
                .fetch_add(new_size - old_size, Ordering::Relaxed);
        } else {
            self.current_size
                .fetch_sub(old_size - new_size, Ordering::Relaxed);
        }

        // Enforce max size by evicting the oldest entries.
        if self.max_size > 0 && self.current_size.load(Ordering::Relaxed) > self.max_size {
            self.evict_oldest().await;
        }

        Ok(())
    }

    /// Delete cache entry from disk.
    pub async fn delete(&self, key: &str) -> Result<()> {
        let file_path = self.key_to_path(key);

        if file_path.exists() {
            let file_size = fs::metadata(&file_path)
                .await
                .map(|m| m.len() as usize)
                .unwrap_or(0);
            fs::remove_file(&file_path)
                .await
                .context("Failed to delete cache file")?;
            self.current_size.fetch_sub(
                file_size.min(self.current_size.load(Ordering::Relaxed)),
                Ordering::Relaxed,
            );
            debug!("Deleted cache entry from disk: {}", key);
        }

        Ok(())
    }

    /// Clear all cache files.
    pub async fn clear(&self) -> Result<()> {
        let bases_dir = self.base_dir.join("bases");

        if bases_dir.exists() {
            fs::remove_dir_all(&bases_dir)
                .await
                .context("Failed to clear cache directory")?;
            fs::create_dir_all(&bases_dir)
                .await
                .context("Failed to recreate cache directory")?;
        }

        self.current_size.store(0, Ordering::Relaxed);
        Ok(())
    }

    /// Clear cache files matching a key prefix.
    /// Supports prefixes like "base:{base_id}:" (whole base) or
    /// "base:{base_id}:table:{table_id}" (specific table, including enriched variants).
    pub async fn clear_prefix(&self, prefix: &str) -> Result<()> {
        let parts: Vec<&str> = prefix.trim_end_matches(':').split(':').collect();

        match parts.as_slice() {
            // "base:{base_id}" — delete entire base directory
            ["base", base_id] => {
                let base_dir = self.base_dir.join("bases").join(base_id);
                if base_dir.exists() {
                    // Subtract removed size before deletion.
                    let removed = dir_size(&base_dir).await;
                    fs::remove_dir_all(&base_dir)
                        .await
                        .context("Failed to clear base directory")?;
                    self.current_size.fetch_sub(
                        removed.min(self.current_size.load(Ordering::Relaxed)),
                        Ordering::Relaxed,
                    );
                    debug!("Cleared disk cache for base: {}", base_id);
                }
            }
            // "base:{base_id}:table:{table_id}[:<extra>...]"
            // Delete the plain file AND all enriched variants (table_id_XXXXXXXX.mpack).
            parts if parts.len() >= 4 && parts[0] == "base" && parts[2] == "table" => {
                let base_id = parts[1];
                let table_id = parts[3];
                let tables_dir = self.base_dir.join("bases").join(base_id).join("tables");

                if tables_dir.exists() {
                    let mut rd = fs::read_dir(&tables_dir)
                        .await
                        .context("Failed to read tables directory")?;
                    while let Ok(Some(entry)) = rd.next_entry().await {
                        let name = entry.file_name();
                        let name_str = name.to_string_lossy();
                        if name_str == format!("{}.mpack", table_id)
                            || name_str.starts_with(&format!("{}_", table_id))
                                && name_str.ends_with(".mpack")
                        {
                            let file_size = entry
                                .metadata()
                                .await
                                .map(|m| m.len() as usize)
                                .unwrap_or(0);
                            let _ = fs::remove_file(entry.path()).await;
                            self.current_size.fetch_sub(
                                file_size.min(self.current_size.load(Ordering::Relaxed)),
                                Ordering::Relaxed,
                            );
                            debug!(
                                "Cleared disk cache file: base={} file={}",
                                base_id, name_str
                            );
                        }
                    }
                }
            }
            _ => {
                warn!("Unknown prefix format for clear_prefix: {}", prefix);
            }
        }

        Ok(())
    }

    /// Convert cache key to file path.
    ///
    /// Keys follow the format:
    ///   `base:{base_id}:table:{table_id}[:<extra>...]`
    ///
    /// The extra suffix (`:view:X`, `:filter:abc`, `:max:100`, …) is included in
    /// the filename via an MD5 of the full key, so that enriched keys never collide
    /// with the plain `base:X:table:Y` entry on disk.
    ///
    /// Layout: `bases/{base_id}/tables/{table_id}[_{suffix_hash}].mpack`
    fn key_to_path(&self, key: &str) -> PathBuf {
        let parts: Vec<&str> = key.split(':').collect();

        if parts.len() >= 4 && parts[0] == "base" && parts[2] == "table" {
            let base_id = parts[1];
            let table_id = parts[3];

            let filename = if parts.len() > 4 {
                let suffix = format!("{:x}", md5::compute(key));
                format!("{}_{}.mpack", table_id, &suffix[..8])
            } else {
                format!("{}.mpack", table_id)
            };

            self.base_dir
                .join("bases")
                .join(base_id)
                .join("tables")
                .join(filename)
        } else {
            // Fallback: use hash of entire key
            let hash = format!("{:x}", md5::compute(key));
            self.base_dir.join("bases").join(format!("{}.mpack", hash))
        }
    }

    /// Evict the oldest entries (by `created_at`) until total size is under `max_size`.
    async fn evict_oldest(&self) {
        // Collect all (path, created_at, size) tuples.
        let bases_dir = self.base_dir.join("bases");
        let mut entries: Vec<(PathBuf, i64, usize)> = Vec::new();
        collect_mpack_entries(&bases_dir, &mut entries).await;

        // Sort by created_at ascending (oldest first).
        entries.sort_by_key(|(_, created_at, _)| *created_at);

        for (path, _, file_size) in entries {
            if self.current_size.load(Ordering::Relaxed) <= self.max_size {
                break;
            }
            if let Ok(()) = fs::remove_file(&path).await {
                self.current_size.fetch_sub(
                    file_size.min(self.current_size.load(Ordering::Relaxed)),
                    Ordering::Relaxed,
                );
                debug!("L2 evicted: {}", path.display());
            }
        }
    }
}

/// Recursively collect (path, created_at_timestamp, file_size) for every `.mpack` file.
async fn collect_mpack_entries(dir: &PathBuf, out: &mut Vec<(PathBuf, i64, usize)>) {
    let mut rd = match fs::read_dir(dir).await {
        Ok(r) => r,
        Err(_) => return,
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let path = entry.path();
        if path.is_dir() {
            // Use Box::pin to allow recursive async calls.
            Box::pin(collect_mpack_entries(&path, out)).await;
        } else if path.extension().is_some_and(|e| e == "mpack") {
            let file_size = entry
                .metadata()
                .await
                .map(|m| m.len() as usize)
                .unwrap_or(0);
            // Attempt to read created_at from the entry; fall back to 0.
            let created_at = read_created_at(&path).await.unwrap_or(0);
            out.push((path, created_at, file_size));
        }
    }
}

/// Deserialize just the `created_at` field from a `.mpack` file without loading full data.
async fn read_created_at(path: &PathBuf) -> Option<i64> {
    let mut file = fs::File::open(path).await.ok()?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).await.ok()?;
    let entry: CacheEntry = rmp_serde::from_slice(&buf).ok()?;
    Some(entry.created_at)
}

/// Count `.mpack` files recursively under a directory.
async fn count_mpack_files(dir: &PathBuf) -> usize {
    let mut count = 0usize;
    let mut rd = match fs::read_dir(dir).await {
        Ok(r) => r,
        Err(_) => return 0,
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let path = entry.path();
        if path.is_dir() {
            count += Box::pin(count_mpack_files(&path)).await;
        } else if path.extension().is_some_and(|e| e == "mpack") {
            count += 1;
        }
    }
    count
}

/// Compute total byte size of all files under a directory.
async fn dir_size(dir: &PathBuf) -> usize {
    let mut total = 0usize;
    let mut rd = match fs::read_dir(dir).await {
        Ok(r) => r,
        Err(_) => return 0,
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let path = entry.path();
        if path.is_dir() {
            total += Box::pin(dir_size(&path)).await;
        } else {
            total += entry
                .metadata()
                .await
                .map(|m| m.len() as usize)
                .unwrap_or(0);
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn make_entry(key: &str, data: &[u8]) -> CacheEntry {
        let now = chrono::Utc::now().timestamp();
        CacheEntry {
            key: key.to_string(),
            data: data.to_vec(),
            created_at: now,
            accessed_at: now,
            ttl: 3600,
            size: data.len(),
            access_count: 0,
        }
    }

    #[tokio::test]
    async fn test_set_and_get() {
        let dir = TempDir::new().unwrap();
        let storage = DiskStorage::new(dir.path().to_path_buf(), 10 * 1024 * 1024).unwrap();

        let entry = make_entry("base:app1:table:tbl1", b"hello");
        storage.set(entry).await.unwrap();

        let result = storage.get("base:app1:table:tbl1").await.unwrap();
        assert!(result.is_some());
        let retrieved = result.unwrap();
        assert_eq!(retrieved.key, "base:app1:table:tbl1");
        assert_eq!(retrieved.data, b"hello");
    }

    #[tokio::test]
    async fn test_get_nonexistent() {
        let dir = TempDir::new().unwrap();
        let storage = DiskStorage::new(dir.path().to_path_buf(), 10 * 1024 * 1024).unwrap();

        let result = storage.get("base:nope:table:nope").await.unwrap();
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn test_delete() {
        let dir = TempDir::new().unwrap();
        let storage = DiskStorage::new(dir.path().to_path_buf(), 10 * 1024 * 1024).unwrap();

        storage
            .set(make_entry("base:app1:table:tbl1", b"data"))
            .await
            .unwrap();
        storage.delete("base:app1:table:tbl1").await.unwrap();

        let result = storage.get("base:app1:table:tbl1").await.unwrap();
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn test_delete_nonexistent() {
        let dir = TempDir::new().unwrap();
        let storage = DiskStorage::new(dir.path().to_path_buf(), 10 * 1024 * 1024).unwrap();

        // Should not error
        storage.delete("base:nope:table:nope").await.unwrap();
    }

    #[tokio::test]
    async fn test_clear() {
        let dir = TempDir::new().unwrap();
        let storage = DiskStorage::new(dir.path().to_path_buf(), 10 * 1024 * 1024).unwrap();

        storage
            .set(make_entry("base:app1:table:tbl1", b"d1"))
            .await
            .unwrap();
        storage
            .set(make_entry("base:app1:table:tbl2", b"d2"))
            .await
            .unwrap();
        storage
            .set(make_entry("base:app2:table:tbl1", b"d3"))
            .await
            .unwrap();

        storage.clear().await.unwrap();

        assert!(storage.get("base:app1:table:tbl1").await.unwrap().is_none());
        assert!(storage.get("base:app1:table:tbl2").await.unwrap().is_none());
        assert!(storage.get("base:app2:table:tbl1").await.unwrap().is_none());
        assert_eq!(storage.size_bytes(), 0);
    }

    #[tokio::test]
    async fn test_clear_prefix_base() {
        let dir = TempDir::new().unwrap();
        let storage = DiskStorage::new(dir.path().to_path_buf(), 10 * 1024 * 1024).unwrap();

        storage
            .set(make_entry("base:app1:table:tbl1", b"d1"))
            .await
            .unwrap();
        storage
            .set(make_entry("base:app1:table:tbl2", b"d2"))
            .await
            .unwrap();
        storage
            .set(make_entry("base:app2:table:tbl1", b"d3"))
            .await
            .unwrap();

        // Clear only base app1
        storage.clear_prefix("base:app1:").await.unwrap();

        assert!(storage.get("base:app1:table:tbl1").await.unwrap().is_none());
        assert!(storage.get("base:app1:table:tbl2").await.unwrap().is_none());
        // app2 should still exist
        assert!(storage.get("base:app2:table:tbl1").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn test_clear_prefix_table() {
        let dir = TempDir::new().unwrap();
        let storage = DiskStorage::new(dir.path().to_path_buf(), 10 * 1024 * 1024).unwrap();

        storage
            .set(make_entry("base:app1:table:tbl1", b"d1"))
            .await
            .unwrap();
        storage
            .set(make_entry("base:app1:table:tbl2", b"d2"))
            .await
            .unwrap();

        // Clear only specific table
        storage.clear_prefix("base:app1:table:tbl1").await.unwrap();

        assert!(storage.get("base:app1:table:tbl1").await.unwrap().is_none());
        assert!(storage.get("base:app1:table:tbl2").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn test_clear_prefix_nonexistent() {
        let dir = TempDir::new().unwrap();
        let storage = DiskStorage::new(dir.path().to_path_buf(), 10 * 1024 * 1024).unwrap();

        // Should not error when clearing a prefix that doesn't exist on disk
        storage.clear_prefix("base:nope:").await.unwrap();
    }

    #[tokio::test]
    async fn test_key_to_path_format() {
        let dir = TempDir::new().unwrap();
        let storage = DiskStorage::new(dir.path().to_path_buf(), 10 * 1024 * 1024).unwrap();

        let path = storage.key_to_path("base:appXYZ:table:tblABC");
        let expected = dir
            .path()
            .join("bases")
            .join("appXYZ")
            .join("tables")
            .join("tblABC.mpack");
        assert_eq!(path, expected);
    }

    #[tokio::test]
    async fn test_corrupted_file_returns_none() {
        let dir = TempDir::new().unwrap();
        let storage = DiskStorage::new(dir.path().to_path_buf(), 10 * 1024 * 1024).unwrap();

        // Write garbage to the expected file path
        let path = storage.key_to_path("base:app1:table:tbl1");
        tokio::fs::create_dir_all(path.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&path, b"not valid msgpack data")
            .await
            .unwrap();

        // Should return None and delete the corrupted file
        let result = storage.get("base:app1:table:tbl1").await.unwrap();
        assert!(result.is_none());
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn test_overwrite_existing() {
        let dir = TempDir::new().unwrap();
        let storage = DiskStorage::new(dir.path().to_path_buf(), 10 * 1024 * 1024).unwrap();

        storage
            .set(make_entry("base:app1:table:tbl1", b"version1"))
            .await
            .unwrap();
        storage
            .set(make_entry("base:app1:table:tbl1", b"version2"))
            .await
            .unwrap();

        let result = storage.get("base:app1:table:tbl1").await.unwrap().unwrap();
        assert_eq!(result.data, b"version2");
    }

    #[tokio::test]
    async fn test_size_eviction() {
        let dir = TempDir::new().unwrap();
        // Very small cap — just enough for one entry.
        // Each msgpack-serialised entry is ~100 bytes; set cap to 150 bytes.
        let storage = DiskStorage::new(dir.path().to_path_buf(), 150).unwrap();

        storage
            .set(make_entry("base:app1:table:tbl1", b"first"))
            .await
            .unwrap();
        // Inserting a second entry should trigger eviction of the first.
        storage
            .set(make_entry("base:app1:table:tbl2", b"second"))
            .await
            .unwrap();

        // After eviction the total size should be at or below the cap.
        assert!(storage.size_bytes() <= 150);
    }
}
