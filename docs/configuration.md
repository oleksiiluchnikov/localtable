# Configuration

The current configuration is experimental. Unknown TOML fields are rejected.

## Environment

- `AIRTABLE_API_KEY`: optional default Airtable token. Requests can also supply
  `Authorization: Bearer <token>` directly.
- `LOCALTABLE_CACHE_DIR`: cache directory override.
- `RUST_LOG`: standard tracing filter, for example `info` or `localtable=debug`.

Tokens are not accepted in or serialized to `config.toml`.

## TOML

Place `config.toml` in the platform configuration directory under `localtable`:

```toml
port = 8899
memory_capacity_mb = 50
disk_capacity_mb = 500
default_ttl_seconds = 3600
global_rate_per_second = 10
per_base_rate_per_second = 5
refresh_ahead = true
refresh_threshold = 0.5

[table_ttls]
"appXXXXXXXXXXXXXX:tblYYYYYYYYYYYYYY" = 300
```

Refresh-ahead refetches still-valid entries in the background after the
configured fraction of their TTL has elapsed. Expired entries are misses.

## Files

The daemon uses `dirs::cache_dir()/localtable` and
`dirs::config_dir()/localtable`. On macOS these normally live under
`~/Library/Caches` and `~/Library/Application Support`; on Linux they follow XDG
directories.

Runtime paths are resolved at startup. `cache_dir`, `socket_path`, and
`log_path` are not TOML settings; use `LOCALTABLE_CACHE_DIR` to change the cache
directory.

The socket is `localtable.sock` in the cache directory. File-cache entries live
in a private owner-only `entries/` directory (`0700`) and use hashed filenames.
Cached payloads are stored unencrypted on disk (relying on OS full-disk
encryption), are disposable, and can be purged at any time with
`localtable clear`.

On macOS, `localtable install --write-secrets` writes the current
`AIRTABLE_API_KEY` to a mode-0600 secrets file for `launchd`. Without that flag
the installer does not write a token. The `launchd` service writes output to
`daemon.log` in the configuration directory (read by `localtable logs`);
foreground runs log to standard output.
