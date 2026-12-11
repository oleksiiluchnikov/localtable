# localtable

Local read-through cache daemon for Airtable.

`localtable` keeps repeated Airtable reads on localhost. Local clients (editor
plugins, launchers, note apps, and scripts) share one in-memory LRU cache, one
disk cache, and one Airtable rate limiter over HTTP (`127.0.0.1`) or a Unix
socket.

## What it does

- Serves repeated table reads from local memory and disk storage instead of
  making an Airtable network request on every view switch or command.
- Refreshes still-valid cache entries in the background after a configurable
  fraction of their TTL elapses (`refresh_ahead`), keeping interactive reads on
  the local cache path.
- Shares one global and per-base rate limiter across local clients so multiple
  tools stay within Airtable API rate limits.
- Exposes Airtable-shaped record and metadata routes under `/v0` and local
  cache, stats, and search routes under `/_local` over both HTTP and a Unix
  socket.
- Invalidates cached entries for a table after write-through mutations,
  resolves linked-record primary labels (`X-Localtable-Resolve-Links: true`),
  and supports local text search over cached records (`/_local/search/...`).

## Boundaries

- Talks directly to the Airtable Web and Meta APIs using `AIRTABLE_API_KEY` or
  a per-request `Authorization: Bearer <token>` header.
- Built for single-user localhost use by trusted local clients on macOS and
  Linux with the operator's own Airtable Personal Access Token. HTTP binds to
  `127.0.0.1`; the Unix socket and storage directory are owner-only. The cache
  is shared across local callers and is not isolated by request token. Do not
  deploy `localtable` as a shared multi-user proxy or to share credentials
  across multiple Airtable users.
- Writes made outside `localtable` (such as in the Airtable web app or on
  another machine) are not visible until an entry's TTL expires, a caller
  requests `X-Localtable-Cache-Control: refresh`, or the table entry is
  invalidated.
- Covers record CRUD, base metadata, schema reads, and field creation; it does
  not implement the full Airtable API.
- Experimental: routes, configuration keys, and disposable cache files may
  change without compatibility shims.

## Run

Build from source on macOS or Linux (pure Rust TLS; no system OpenSSL
development headers required):

```sh
git clone https://github.com/oleksiiluchnikov/localtable
cd localtable
cargo build --release --bin localtable
export AIRTABLE_API_KEY="<token>"
./target/release/localtable daemon
```

Verify the daemon and read a table through the cache:

```sh
curl http://127.0.0.1:8899/_local/health
curl "http://127.0.0.1:8899/v0/<base-id>/<table-id>"
```

To pass credentials per request instead of exporting a daemon-wide token:

```sh
curl -H "Authorization: Bearer <token>" \
  "http://127.0.0.1:8899/v0/<base-id>/<table-id>"
```

## Configuration

Set `AIRTABLE_API_KEY` for a default daemon token, `LOCALTABLE_CACHE_DIR` to
override the cache directory, and `RUST_LOG` (for example `RUST_LOG=debug`) for
diagnostic logs. Cache capacities, TTLs, per-table TTL overrides, rate limits,
and refresh-ahead settings live in `config.toml`.

See [Configuration](docs/configuration.md) for defaults, file locations, and
credential handling.

## Structure

- `crates/core`: provider-neutral byte cache, TTL, LRU eviction, and storage
  trait.
- `src/adapters`: Airtable HTTP client, schema inspection, file storage, HTTP
  server, and Unix socket transport.
- `src/application`: composition root, cached reads, write-through mutations,
  and table invalidation.
- `clients`: TypeScript and Lua (Neovim) clients.
- `apps`: optional macOS menu bar companion (`apps/localtable-menubar`).

See [Architecture](ARCHITECTURE.md) for module boundaries.

## Tools

- `localtable schema --help`: inspect base tables, fields, and link paths;
  `--annotations <file>` merges optional TOML annotations.
- `localtable install`: install a macOS `launchd` user agent. Pass
  `--write-secrets` to persist the current `AIRTABLE_API_KEY` into a mode-0600
  secrets file.
- `localtable clear`: clear the running daemon's memory and disk cache.
- `swift run --package-path apps/localtable-menubar`: run the macOS menu bar
  companion.

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

- [API](API.md)
- [CLI reference](docs/cli-reference.md)
- [Configuration](docs/configuration.md)
- [Clients](docs/clients.md)
- [Cached-read benchmarks](docs/performance.md)
- [Contributing](CONTRIBUTING.md)

## License

MIT; see [LICENSE](LICENSE). Airtable is a registered trademark of Formagrid
Inc, dba Airtable. This project is independent and is not affiliated with,
sponsored by, or endorsed by Formagrid Inc, dba Airtable.
