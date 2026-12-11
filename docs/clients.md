# Clients

The TypeScript and Lua clients track the current experimental API.

## TypeScript

```sh
cd clients/typescript
npm ci
npm test
```

```ts
import { Localtable } from "./dist/index";

const client = new Localtable({
  transport: "http",
  httpUrl: "http://127.0.0.1:8899",
});
const records = await client.getRecords("base-id", "table-id");
client.close();
```

The default transport is `unix`; set `socketPath` to override its platform
default. Transport errors are not replayed through another transport, since a
mutation may already have completed.

Records are named objects. Statistics use `memory` and `storage` tiers.

## Lua / Neovim

`clients/lua/cache_client.lua` uses Neovim's APIs and a Unix socket.

```lua
local cache = require("cache_client")
cache.setup({ socket_path = "/path/to/localtable.sock" })
cache.get_records("base-id", "table-id", {}, function(records, err)
  if err then
    print(err)
    return
  end
  print(#records)
end)
```

## Smoke tests

With an isolated test daemon running, the client smoke scripts are
`node clients/typescript/dist/test_client.js` and
`lua clients/lua/test_client.lua`. They seed and clear the shared cache.
Do not run them against a daemon containing data you want to retain.
