# localtable

Local Airtable cache daemon for developer tools.

`localtable` gives local apps one shared Airtable boundary: an Airtable-shaped local API backed by a fast daemon with shared cache, rate limiting, and local-only extensions.

## Why Use It

- one local Airtable boundary for Neovim, Obsidian, Raycast, scripts, and other tools
- shared in-memory + disk cache instead of every client re-fetching the same data
- centralized rate limiting, cache invalidation, and request plumbing
- Airtable-compatible `/v0/...` routes plus local `/_local/...` daemon features
- canonical TypeScript and Lua clients included in the repo

## Platform Support

- `macOS`: best-supported path, including `install` / `uninstall` for `launchd`
- `Linux`: daemon, HTTP API, and Unix socket workflow are expected to work
- `Windows`: not currently documented or supported for public use

Treat the project as `macOS/Linux` today.

## Install

This repository currently documents a source-build-first workflow.

```bash
git clone https://github.com/oleksiiluchnikov/localtable
cd localtable
cargo build --release
mkdir -p "$HOME/.local/bin"
cp target/release/localtable "$HOME/.local/bin/localtable"
localtable --help
```

## Quick Start

```bash
export AIRTABLE_API_KEY="pat_your_api_key_here"
localtable daemon
curl -s http://127.0.0.1:8899/_local/health
curl -s \
  -H "Authorization: Bearer patXXX" \
  "http://127.0.0.1:8899/v0/app_xyz/tbl_abc"
```

Expected shape:

```json
{
  "records": []
}
```

Daemon-only features live under `/_local/...`, for example:

```bash
curl -s http://127.0.0.1:8899/_local/health
curl -s http://127.0.0.1:8899/_local/stats | jq
```

## Auth And Security

- use a global `AIRTABLE_API_KEY` or send `Authorization` per request
- the HTTP server binds to `127.0.0.1`
- the Unix socket is local-only
- per-request Airtable keys are forwarded, not persisted by normal daemon operation

On macOS, `localtable install` is different: it writes the current `AIRTABLE_API_KEY` into a local user-only secrets file so `launchd` can restart the daemon later. If you do not want that, run the daemon manually instead of using `install`.

## Docs

- `API.md` - API overview, transport model, and error behavior
- `ARCHITECTURE.md` - daemon architecture and module layout
- `docs/http-api-reference.md` - generated HTTP route reference
- `docs/cli-reference.md` - generated CLI reference
- `docs/configuration.md` - environment variables, directories, and config file
- `docs/clients.md` - TypeScript and Lua client usage
- `docs/release-checklist.md` - maintainer release checklist
- `CONTRIBUTING.md` - contributor workflow

## Development

```bash
just qa
just update-skill-docs
```

## License

MIT. See `LICENSE`.

Airtable is a trademark of Airtable, Inc. This project is an independent local integration tool and is not affiliated with or endorsed by Airtable.
