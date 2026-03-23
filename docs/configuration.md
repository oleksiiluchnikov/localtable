# Configuration

## Environment Variables

- `AIRTABLE_API_KEY` - optional global Airtable access token for self-managed local use
- `LOCALTABLE_CACHE_DIR` - override the platform cache directory
- `LOCALTABLE_LOG_LEVEL` - `trace`, `debug`, `info`, `warn`, or `error`

## Default Directories

The daemon uses platform cache/config directories via the `dirs` crate.

- cache dir: `dirs::cache_dir()/localtable`
- config dir: `dirs::config_dir()/localtable`

Typical locations:

- `macOS` cache: `~/Library/Caches/localtable`
- `macOS` config: `~/Library/Application Support/localtable`
- `Linux` cache: `${XDG_CACHE_HOME:-~/.cache}/localtable`
- `Linux` config: `${XDG_CONFIG_HOME:-~/.config}/localtable`

## Config File

Create `config.toml` in the platform config directory to customize cache sizes, TTLs, or rate limits.

Example:

```toml
port = 8899
l1_max_size_mb = 50
l2_max_size_mb = 500
default_ttl_seconds = 3600
global_rate_per_second = 10
per_base_rate_per_second = 5
stale_while_revalidate = true
revalidate_threshold = 0.5
```

## Service Install Note

Normal daemon operation does not persist per-request Airtable credentials.

On macOS, `localtable install --write-secrets` writes the current `AIRTABLE_API_KEY` from your environment into a local user-only secrets file so `launchd` can start the daemon later. The file is created in the platform config directory with `0600` permissions.

If you do not want that behavior, run `localtable install` without `--write-secrets`, or run the daemon manually and provide credentials via environment variable or request header.
