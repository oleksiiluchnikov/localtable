# Architecture

## Overview

`localtable` is a local Rust daemon that centralizes Airtable access for multiple local clients.

It combines:

- a shared Airtable HTTP client
- a two-tier cache
- a rate limiter
- an HTTP server
- a Unix socket server

## Main Components

### CLI

The CLI lives in `src/cli/` and is split into:

- `commands.rs` - public command surface
- `runtime.rs` - daemon and HTTP startup flows
- `maintenance.rs` - status, stop, clear, and logs helpers
- `service.rs` - macOS `launchd` install/uninstall helpers

### Server Layer

The server layer lives in `src/server/`.

- `app_state.rs` builds shared runtime state
- `http_server.rs` wires the Axum router
- `http_routes.rs` handles HTTP boundary parsing
- `request_dispatch.rs` provides Unix socket request parity
- `cache_service.rs` owns cached read/search behavior
- `crud_service.rs` owns write-through record operations
- `metadata_service.rs` owns schema, base metadata, and field creation
- `query_params.rs` parses and normalizes route/query contracts

The intent is transport-thin adapters over shared services.

### Airtable Layer

The Airtable integration lives in `src/airtable/`.

- `client.rs` owns shared client state and request plumbing
- `schema.rs` owns schema fetch and link-resolution helpers
- `metadata.rs` owns base metadata, field creation, and single-record fetches
- `write_api.rs` owns write-through record mutations
- `types.rs` owns Airtable-facing request option types

### Cache Layer

The cache layer lives in `src/cache/`.

- `manager.rs` coordinates L1 and L2 behavior
- `lru.rs` provides in-memory caching
- `storage.rs` provides disk storage and cache scanning logic

## Request Flow

### Cached Read

1. client calls HTTP or Unix transport
2. server parses route and query params
3. cache service builds a cache key
4. cache returns data on hit, or Airtable fetch runs on miss
5. successful miss result is stored back into cache

### Write-Through Mutation

1. client sends write payload to `/v0/...`
2. server validates payload and options
3. Airtable write executes
4. related table cache is invalidated
5. daemon returns Airtable response payload

## Security Model

- HTTP binds to localhost only
- Unix socket is local-only
- local service install stores secrets in a user-only file on macOS when requested
- per-request Airtable keys are forwarded only for the life of the request

## Public Boundaries

For public users, the important boundaries are:

- CLI commands in `src/cli/commands.rs`
- generated CLI reference in `docs/cli-reference.md`
- HTTP routes in `docs/http-api-reference.md`

Those are the intended entry points. Internal module layout may evolve.
