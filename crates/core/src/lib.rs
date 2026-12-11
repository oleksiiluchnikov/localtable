//! A byte cache. Keys and values are opaque; storage is supplied by the caller.
mod cache;
mod memory;
mod storage;
mod types;

pub use cache::Cache;
pub use storage::{Storage, StorageStats};
pub use types::{CacheEntry, CacheStats, TierStats};
