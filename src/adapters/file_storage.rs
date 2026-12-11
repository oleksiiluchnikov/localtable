use anyhow::{Context, Result};
use localtable_core::{CacheEntry, Storage, StorageStats};
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use tokio::{fs, sync::Mutex};

/// MessagePack files in a private directory. File names are hashes of opaque keys.
/// The directory belongs to one daemon; cache files are disposable.
pub struct FileStorage {
    directory: PathBuf,
    capacity: usize,
    mutations: Mutex<()>,
}

impl FileStorage {
    pub fn new(directory: PathBuf, capacity: usize) -> Result<Self> {
        std::fs::create_dir_all(&directory)?;
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
        Ok(Self {
            directory,
            capacity,
            mutations: Mutex::new(()),
        })
    }

    fn path(&self, key: &str) -> PathBuf {
        self.directory
            .join(format!("{:x}.mpack", md5::compute(key)))
    }

    async fn files(&self) -> Result<Vec<(PathBuf, usize)>> {
        let mut files = Vec::new();
        let mut entries = fs::read_dir(&self.directory).await?;
        while let Some(entry) = entries.next_entry().await? {
            if entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "mpack")
            {
                match entry.metadata().await {
                    Ok(metadata) if metadata.is_file() => {
                        files.push((entry.path(), metadata.len() as usize));
                    }
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                    _ => {}
                }
            }
        }
        Ok(files)
    }

    async fn evict(&self) -> Result<()> {
        let files = self.files().await?;
        let mut size: usize = files.iter().map(|(_, size)| size).sum();
        if size <= self.capacity {
            return Ok(());
        }
        let mut entries = Vec::new();
        for (path, bytes) in files {
            let created_at = read_entry(&path).await?.map_or(0, |entry| entry.created_at);
            entries.push((created_at, path, bytes));
        }
        entries.sort();
        for (_, path, bytes) in entries {
            if size <= self.capacity {
                break;
            }
            remove_file(&path).await?;
            size = size.saturating_sub(bytes);
        }
        Ok(())
    }
}

impl Storage for FileStorage {
    async fn get(&self, key: &str) -> Result<Option<CacheEntry>> {
        // Check the stored key as well as the file name. A hash collision is a miss.
        Ok(read_entry(&self.path(key))
            .await?
            .filter(|entry| entry.key == key))
    }

    async fn set(&self, entry: CacheEntry) -> Result<()> {
        let _write = self.mutations.lock().await;
        let path = self.path(&entry.key);
        let temporary = path.with_extension("tmp");
        let data = rmp_serde::to_vec(&entry).context("Failed to encode cache entry")?;
        fs::write(&temporary, data).await?;
        fs::rename(&temporary, &path).await?;
        self.evict().await
    }

    async fn delete(&self, key: &str) -> Result<()> {
        let _write = self.mutations.lock().await;
        remove_file(&self.path(key)).await
    }

    async fn clear_prefix(&self, prefix: &str) -> Result<usize> {
        let _write = self.mutations.lock().await;
        let mut removed = 0;
        for (path, _) in self.files().await? {
            if prefix.is_empty() {
                remove_file(&path).await?;
                removed += 1;
                continue;
            }
            let entry = read_entry(&path).await?;
            if entry.is_some_and(|entry| entry.key.starts_with(prefix)) {
                remove_file(&path).await?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    async fn stats(&self) -> Result<StorageStats> {
        let files = self.files().await?;
        Ok(StorageStats {
            size_bytes: files.iter().map(|(_, size)| size).sum(),
            capacity_bytes: self.capacity,
            entries: files.len(),
        })
    }
}

async fn read_entry(path: &std::path::Path) -> Result<Option<CacheEntry>> {
    match fs::read(path).await {
        // Invalid or obsolete formats are cache misses, not migration candidates.
        Ok(bytes) => Ok(rmp_serde::from_slice(&bytes).ok()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

async fn remove_file(path: &std::path::Path) -> Result<()> {
    match fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use localtable_core::Cache;
    use tempfile::TempDir;

    fn storage(dir: &TempDir) -> FileStorage {
        FileStorage::new(dir.path().join("entries"), 1024).unwrap()
    }

    #[tokio::test]
    async fn records_and_stats_survive_restart() {
        let dir = TempDir::new().unwrap();
        let first = storage(&dir);
        first
            .set(CacheEntry::new("key".into(), b"data".to_vec(), 60))
            .await
            .unwrap();
        let bytes = first.stats().await.unwrap().size_bytes;
        drop(first);
        let reopened = storage(&dir);
        assert_eq!(
            reopened.get("key").await.unwrap().unwrap().data.as_slice(),
            b"data"
        );
        assert_eq!(reopened.stats().await.unwrap().size_bytes, bytes);
        assert_eq!(reopened.stats().await.unwrap().entries, 1);
    }

    #[tokio::test]
    async fn arbitrary_keys_and_prefixes_need_no_domain_layout() {
        let dir = TempDir::new().unwrap();
        let storage = storage(&dir);
        for key in ["group/a", "group/b", "other", "../../outside", ""] {
            storage
                .set(CacheEntry::new(key.into(), vec![1], 60))
                .await
                .unwrap();
            assert_eq!(
                storage.path(key).parent(),
                Some(storage.directory.as_path())
            );
            assert!(storage.get(key).await.unwrap().is_some());
        }
        assert_eq!(storage.clear_prefix("group/").await.unwrap(), 2);
        assert!(storage.get("group/a").await.unwrap().is_none());
        assert!(storage.get("other").await.unwrap().is_some());
        assert_eq!(storage.clear_prefix("").await.unwrap(), 3);
        assert_eq!(storage.stats().await.unwrap().size_bytes, 0);
        storage.delete("missing").await.unwrap();
    }

    #[tokio::test]
    async fn corrupt_or_mismatched_entries_are_misses() {
        let dir = TempDir::new().unwrap();
        let storage = storage(&dir);
        fs::write(storage.path("key"), b"invalid").await.unwrap();
        assert!(storage.get("key").await.unwrap().is_none());
        let other = CacheEntry::new("other".into(), vec![1], 60);
        fs::write(storage.path("key"), rmp_serde::to_vec(&other).unwrap())
            .await
            .unwrap();
        assert!(storage.get("key").await.unwrap().is_none());
        storage.clear_prefix("").await.unwrap();
    }

    #[tokio::test]
    async fn capacity_is_enforced_after_restart_and_overwrite() {
        let dir = TempDir::new().unwrap();
        let first = storage(&dir);
        first
            .set(CacheEntry::new("a".into(), vec![1; 100], 60))
            .await
            .unwrap();
        first
            .set(CacheEntry::new("b".into(), vec![1; 100], 60))
            .await
            .unwrap();
        let limited = FileStorage::new(first.directory.clone(), 150).unwrap();
        limited
            .set(CacheEntry::new("a".into(), vec![2; 100], 60))
            .await
            .unwrap();
        assert!(limited.stats().await.unwrap().size_bytes <= 150);
    }

    #[tokio::test]
    async fn writes_cannot_reappear_after_invalidation() {
        let dir = TempDir::new().unwrap();
        let cache = Cache::new(1024, storage(&dir));
        cache.set("key".into(), vec![1], 60).await.unwrap();
        cache.delete("key").await.unwrap();
        let reopened = Cache::new(1024, storage(&dir));
        assert!(reopened.get("key").await.unwrap().is_none());
    }
}
