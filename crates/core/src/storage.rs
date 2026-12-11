use anyhow::Result;
use std::future::Future;

use crate::CacheEntry;

#[derive(Debug, Default)]
pub struct StorageStats {
    pub size_bytes: usize,
    pub capacity_bytes: usize,
    pub entries: usize,
}

/// Persistent cache storage. Keys have no prescribed structure.
///
/// Mutations must finish before returning. An empty prefix matches every key.
/// Implementations must tolerate concurrent reads and deletion of missing keys.
pub trait Storage: Send + Sync {
    fn get(&self, key: &str) -> impl Future<Output = Result<Option<CacheEntry>>> + Send;
    fn set(&self, entry: CacheEntry) -> impl Future<Output = Result<()>> + Send;
    fn delete(&self, key: &str) -> impl Future<Output = Result<()>> + Send;
    fn clear_prefix(&self, prefix: &str) -> impl Future<Output = Result<usize>> + Send;
    fn stats(&self) -> impl Future<Output = Result<StorageStats>> + Send;
}
