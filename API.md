# API

Experimental; routes and payloads may change without compatibility support.

HTTP binds to `127.0.0.1` (default port `8899`). The Unix socket uses the same
paths and application operations.

## Airtable operations

| Method | Path | Operation |
| --- | --- | --- |
| GET | `/v0/{base}/{table}` | Cached record list |
| POST | `/v0/{base}/{table}` | Create records |
| PATCH | `/v0/{base}/{table}` | Update records |
| GET, PATCH, DELETE | `/v0/{base}/{table}/{record}` | Single record |
| GET | `/v0/meta/bases/{base}` | Base metadata |
| GET | `/v0/meta/bases/{base}/tables` | Schema |
| POST | `/v0/meta/bases/{base}/tables/{table}/fields` | Create field |

These routes use Airtable field and query names. List reads follow pagination
when filling the cache.

Provide `Authorization: Bearer <token>` per request or configure the daemon's
`AIRTABLE_API_KEY`. The cache is shared across local callers; authorization
tokens are not cache namespaces.

Local read controls:

- `X-Localtable-Cache-Control: refresh`: fetch rather than read cached records.
- `X-Localtable-Resolve-Links: true`: resolve linked record labels.

## Cache operations

| Method | Path | Operation |
| --- | --- | --- |
| GET | `/_local/health` | Health |
| GET | `/_local/stats` | Memory and storage statistics |
| POST | `/_local/cache/clear` | Clear a scope |
| POST, DELETE | `/_local/cache/bases/{base}/tables/{table}` | Seed or remove a record-list entry |
| GET | `/_local/search/bases/{base}/tables/{table}?q={text}` | Search record fields |

Clear accepts `{"scope":"all"}`, `base:<id>` or `table:<base>:<table>`.
An invalid scope is rejected. Successful record mutations invalidate that
table's cached variants. Cache clear must go through the running daemon,
not filesystem deletion.

Statistics contain `memory` and `storage` objects with `hits`, `misses`,
`size_bytes`, `capacity_bytes` and `entries`, plus `hit_rate` and
`total_requests`.

Successful operations return 200. Invalid requests generally return 400,
unknown routes 404, and upstream/internal failures 500. HTTP errors may be
plain text or framework-generated bodies; the Unix response carries an
`error` field. These are not stable error contracts.

## Unix socket

Each message is a four-byte big-endian length followed by MessagePack.
Requests contain `id`, `method`, `path`, optional `body` and `headers`.
Responses contain `id`, `status` and `body`.
See `src/adapters/unix/protocol.rs` and the clients for the current encoding.
