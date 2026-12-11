# Architecture

## Core

`localtable-core` in `crates/core` contains:

- `CacheEntry`: key, bytes, creation time and TTL.
- `Cache<S>`: bounded LRU memory cache backed by a `Storage` implementation.
- `Storage`: get, set, delete, clear by prefix and statistics.
- `CacheStats` / `TierStats`: memory and storage metrics.

Keys and values are opaque. The core has no knowledge of Airtable, tables,
HTTP, MessagePack, directories, credentials or daemon configuration.
It depends only on `anyhow`, `lru`, `serde` and Tokio synchronization.
Its tests use an in-memory storage implementation.

Expired entries are misses. Refresh-ahead checks only still-valid entries.
Storage writes complete before `set` returns; mutations are serialized against
reads so pending cache operations cannot restore invalidated entries.

## Adapters

`src/adapters` contains concrete integrations:

- `file_storage.rs`: MessagePack files addressed by a full key hash, atomic
  replacement, prefix deletion and disk capacity enforcement. File paths do
  not interpret provider IDs. Cache formats are disposable, not migrated.
- `airtable/`: Airtable record types, requests, pagination, schema, and rate
  limiting. `discovery/` derives table/field summaries and relationships from
  schemas, with optional user-supplied annotations.
- `http/`: Axum routes and HTTP parsing.
- `unix/`: framed MessagePack protocol, route parsing and request dispatch.
- `query.rs`: query-string decoding shared by the transports.

The transports share application operations, not a transport-dependent core.

## Application

`src/application/app_state.rs` composes the cache, file storage, rate limiter,
and Airtable client from configuration.
Other application modules handle cached reads, record mutations, metadata,
query parameters and table-scoped invalidation. Provider-specific operations
stay here or in the Airtable adapter; they are not a generic database contract.

`src/config.rs` loads environment and TOML configuration.
`src/cli` starts the daemon and implements local commands.
Logging uses `tracing`; the CLI installs the subscriber.

## Scope

This is an experimental single-daemon cache for trusted local clients.
There is no compatibility layer, cache migration, tenant isolation or plugin
registry. Add boundaries when a concrete integration needs them.
