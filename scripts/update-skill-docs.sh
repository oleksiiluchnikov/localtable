#!/usr/bin/env bash
# update-skill-docs.sh — Regenerate localtable skill and public reference docs

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
SKILL_DIR="${HOME}/.config/opencode/skills/localtable/references"
PUBLIC_DOCS_DIR="${ROOT_DIR}/docs"
REPO_BIN="${ROOT_DIR}/target/release/localtable"
INSTALLED_BIN="${HOME}/.local/bin/localtable"
TIMESTAMP="$(date -u +"%Y-%m-%dT%H:%M:%SZ")"

mkdir -p "${SKILL_DIR}"
mkdir -p "${PUBLIC_DOCS_DIR}"

run_bin() {
  if [ -x "${REPO_BIN}" ]; then
    "${REPO_BIN}" "$@"
  elif [ -x "${INSTALLED_BIN}" ]; then
    "${INSTALLED_BIN}" "$@"
  else
    cargo run --quiet -- "$@"
  fi
}

CLI_REF="${SKILL_DIR}/cli-reference.md"

{
  echo "# localtable CLI Reference"
  echo "<!-- Generated ${TIMESTAMP} by update-skill-docs -->"
  echo ""
  echo "## Global"
  echo '```'
  run_bin --help 2>&1 || true
  echo '```'
  echo ""

  for sub in daemon serve status stop clear logs install uninstall; do
    echo "## ${sub}"
    echo '```'
    run_bin "${sub}" --help 2>&1 || true
    echo '```'
    echo ""
  done
} > "${CLI_REF}"

echo "  ✓ ${CLI_REF}"
cp "${CLI_REF}" "${PUBLIC_DOCS_DIR}/cli-reference.md"
echo "  ✓ ${PUBLIC_DOCS_DIR}/cli-reference.md"

API_REF="${SKILL_DIR}/api-reference.md"

{
  echo "# localtable HTTP API Reference"
  echo "<!-- Generated ${TIMESTAMP} by update-skill-docs -->"
  cat <<'EOF'

Base URL: `http://127.0.0.1:8899`

## Authentication

All requests may include an Airtable access token via the `Authorization` header.
The daemon never stores this token during normal request handling — it is passed through per-request to Airtable.
If the header is absent the daemon falls back to the optional `AIRTABLE_API_KEY` process environment.

```
curl -s -H "Authorization: Bearer patXXX" http://127.0.0.1:8899/v0/...
```

## Airtable-Compatible Routes

The primary public surface mirrors Airtable route structure under `/v0/...`.
Local daemon-only features live under `/_local/...`.

### GET /v0/{base}/{table}

Fetch records through the local cache using Airtable-style query params.

```
curl -s -H 'Authorization: Bearer patXXX' \
  'http://127.0.0.1:8899/v0/{baseId}/{tableId}?view=Grid&filterByFormula=Status%3D%22Open%22'
```

Supports Airtable-style query params: `view`, `filterByFormula`, `fields[]`, `maxRecords`, `sort[n][field]`, `sort[n][direction]`, `returnFieldsByFieldId`.

Local read controls use headers, not custom query params:
- `X-Localtable-Cache-Control: bypass`
- `X-Localtable-Resolve-Links: true`

### POST /v0/{base}/{table}

Create one record or many records using Airtable-style bodies.

```
curl -s -X POST -H 'Content-Type: application/json' \
  -H 'Authorization: Bearer patXXX' \
  -d '{"fields": {"Name": "Alice"}, "typecast": true}' \
  http://127.0.0.1:8899/v0/{baseId}/{tableId}
```

```
curl -s -X POST -H 'Content-Type: application/json' \
  -H 'Authorization: Bearer patXXX' \
  -d '{"records": [{"fields": {"Name": "A"}}, {"fields": {"Name": "B"}}], "returnFieldsByFieldId": true}' \
  http://127.0.0.1:8899/v0/{baseId}/{tableId}
```

### GET /v0/{base}/{table}/{recordId}

Fetch a single record by record ID.

```
curl -s -H 'Authorization: Bearer patXXX' \
  http://127.0.0.1:8899/v0/{baseId}/{tableId}/{recordId}
```

### PATCH /v0/{base}/{table}/{recordId}

Update a single record using an Airtable-style body.

```
curl -s -X PATCH -H 'Content-Type: application/json' \
  -H 'Authorization: Bearer patXXX' \
  -d '{"fields": {"Status": "Done"}, "typecast": true}' \
  http://127.0.0.1:8899/v0/{baseId}/{tableId}/{recordId}
```

### PATCH /v0/{base}/{table}

Batch-update records using an Airtable-style body.

```
curl -s -X PATCH -H 'Content-Type: application/json' \
  -H 'Authorization: Bearer patXXX' \
  -d '{"records": [{"id": "recXXX", "fields": {"Status": "Done"}}], "typecast": true}' \
  http://127.0.0.1:8899/v0/{baseId}/{tableId}
```

### DELETE /v0/{base}/{table}/{recordId}

Delete a single record.

```
curl -s -X DELETE -H 'Authorization: Bearer patXXX' \
  http://127.0.0.1:8899/v0/{baseId}/{tableId}/{recordId}
```

### GET /v0/meta/bases/{base}

Fetch base metadata via the Airtable Meta API proxy.

```
curl -s -H 'Authorization: Bearer patXXX' http://127.0.0.1:8899/v0/meta/bases/{baseId}
```

### GET /v0/meta/bases/{base}/tables

Fetch base schema (tables + fields) via the Airtable Meta API proxy.

```
curl -s -H 'Authorization: Bearer patXXX' http://127.0.0.1:8899/v0/meta/bases/{baseId}/tables
```

### POST /v0/meta/bases/{base}/tables/{table}/fields

Create a field via the Airtable Meta API proxy.

```
curl -s -X POST -H 'Content-Type: application/json' \
  -H 'Authorization: Bearer patXXX' \
  -d '{"name": "Obsidian Link", "type": "url", "description": "Link to note"}' \
  http://127.0.0.1:8899/v0/meta/bases/{baseId}/tables/{tableId}/fields
```

## Local Daemon Routes

### GET /_local/health

Liveness check for the local daemon.

```
curl -s http://127.0.0.1:8899/_local/health
```

### GET /_local/stats

Returns cache statistics: hit count, miss count, L1 size, L2 size.

```
curl -s http://127.0.0.1:8899/_local/stats
```

### POST /_local/cache/clear

Flush cached data by scope.

```
curl -s -X POST -H 'Content-Type: application/json' \
  -d '{"scope": "all"}' \
  http://127.0.0.1:8899/_local/cache/clear
```

### POST /_local/cache/bases/{base}/tables/{table}

Seed the local cache explicitly with record data.

```
curl -s -X POST -H 'Content-Type: application/json' \
  -d '{"records": [{"id": "rec1", "fields": {"Name": "Alice"}, "createdTime": "2024-01-01T00:00:00.000Z"}], "ttl": 3600}' \
  http://127.0.0.1:8899/_local/cache/bases/{baseId}/tables/{tableId}
```

### DELETE /_local/cache/bases/{base}/tables/{table}

Invalidate the cached data for one table.

```
curl -s -X DELETE http://127.0.0.1:8899/_local/cache/bases/{baseId}/tables/{tableId}
```

### GET /_local/search/bases/{base}/tables/{table}?q={query}

Full-text search over cached records for a table.

```
curl -s 'http://127.0.0.1:8899/_local/search/bases/{baseId}/tables/{tableId}?q=alice'
```

## Unix socket transport

Default socket path is platform-dependent.

- macOS: `~/Library/Caches/localtable/localtable.sock`
- Linux: `${XDG_CACHE_HOME:-~/.cache}/localtable/localtable.sock`

Framing: 4-byte big-endian length prefix followed by MessagePack-encoded payload.
Used by the Lua client (airtable.nvim). See `clients/lua/` for protocol details.
The request struct includes a `headers` map — set `Authorization: Bearer <token>` there
to pass a per-request Airtable token over the socket.

## Cache key format

```
base:{base_id}:table:{table_id}
```

Disk path: `$LOCALTABLE_CACHE_DIR/bases/{base_id}/tables/{table_id}.mpack`
EOF
} > "${API_REF}"

echo "  ✓ ${API_REF}"
cp "${API_REF}" "${PUBLIC_DOCS_DIR}/http-api-reference.md"
echo "  ✓ ${PUBLIC_DOCS_DIR}/http-api-reference.md"
