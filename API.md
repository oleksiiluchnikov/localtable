# API Overview

`localtable` exposes two local transports over the same daemon:

- an HTTP API bound to `127.0.0.1`
- a Unix socket transport used by local clients such as the Lua client

The HTTP API is the easiest public integration point.

## Authentication

You can authenticate in either of two ways:

- set a global `AIRTABLE_API_KEY` for the daemon process
- send `Authorization: Bearer <token>` per request

Per-request credentials are preferred when multiple local consumers may use different Airtable tokens. For organization-managed setups, prefer OAuth or service accounts where available.

## Public Surface

The public API has two layers:

- Airtable-compatible routes under `/v0/...`
- local daemon-only extensions under `/_local/...`

Today the daemon covers these Airtable-adjacent operations:

- cached record reads
- server-side search over cached records
- schema reads
- base metadata reads
- single-record reads
- create, batch create, update, batch update, and delete record writes
- field creation via Airtable Meta API
- local cache clear, health, stats, and search endpoints

## Compatibility Model

The intended shape is:

- use `/v0/...` when you want a local Airtable boundary that looks like Airtable
- use `/_local/...` when you need daemon-only capabilities like cache inspection, explicit invalidation, or local search

`localtable` is not a byte-for-byte clone of every Airtable endpoint, but the primary integration surface is designed to be Airtable-like rather than daemon-specific.

## Cache Semantics

- read endpoints populate the cache on miss
- write-through endpoints invalidate the affected table cache on success
- schema and base metadata are cached separately in memory

## Error Model

At the HTTP boundary the daemon currently uses a simple error model:

- `200` for successful reads, writes, and management operations
- `400` for malformed routes or malformed request payloads
- `404` for unknown routes
- `500` for Airtable failures, missing credentials on a request that needs Airtable, or other internal/upstream failures

Error responses are JSON objects with an `error` string. Some paths also include a `code` field.

If you are writing a production client, treat `500` responses as retryable or inspectable daemon/upstream failures, not as proof that Airtable itself is down.

## Transports

### HTTP

Use HTTP if you are writing a script, plugin, desktop extension, or any local app that can talk to `127.0.0.1`.

- `/v0/...` = Airtable-compatible local API
- `/_local/...` = daemon features

See the generated route reference in `docs/http-api-reference.md`.

### Unix Socket

Use the Unix socket only when you need the local MessagePack transport directly.

See `clients/lua/cache_client.lua` for a working reference implementation.

## Generated Public References

- `docs/http-api-reference.md`
- `docs/cli-reference.md`

These are generated from the local binary by `scripts/update-skill-docs.sh`.

## Stability Guidance

The daemon is designed as a local tooling boundary. The generated references are the most accurate source for the current public surface.

Airtable is a trademark of Airtable, Inc. This project is an independent local integration tool and is not affiliated with or endorsed by Airtable.
