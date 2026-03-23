# Clients

`localtable` ships canonical TypeScript and Lua clients in this repository.

## TypeScript

Source lives in `clients/typescript/`.

Build it with:

```bash
cd clients/typescript
npm install
npm run build
```

The repository currently treats this as a repo-local client. Consume the generated output from `clients/typescript/dist/` in your own workspace or packaging flow.

## Lua / Neovim

The Lua client lives at `clients/lua/cache_client.lua` and talks to the Unix socket transport.

Minimal usage:

```lua
local cache = require("cache_client")

cache.get_records("app_xyz", "tbl_abc", {}, function(records, err)
  if err then
    print(err)
    return
  end

  print(#records)
end)
```

## Smoke Tests

```bash
node clients/typescript/dist/test_client.js
lua clients/lua/test_client.lua
```
