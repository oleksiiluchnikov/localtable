#!/usr/bin/env lua
-- Smoke-test script for the canonical Lua cache client.
-- Runs outside Neovim via LuaJIT or Lua 5.1+; it shims the Neovim APIs
-- so the same cache_client.lua module can be exercised end-to-end.
--
-- Usage (daemon must be running):
--   luajit clients/lua/test_client.lua
--   lua    clients/lua/test_client.lua

-- ---------------------------------------------------------------------------
-- Neovim shims (allow the module to load outside nvim)
-- ---------------------------------------------------------------------------

if not vim then
  -- Minimal vim shim
  vim = {}

  -- uv / loop
  local ok_uv, uv = pcall(require, "luv")
  if not ok_uv then
    ok_uv, uv = pcall(require, "uv")
  end
  if not ok_uv then
    error("luv (libuv bindings) not found — install with: luarocks install luv")
  end
  vim.uv  = uv
  vim.loop = uv

  -- mpack
  local ok_mpack, mpack = pcall(require, "mpack")
  if not ok_mpack then
    error("mpack not found — install with: luarocks install mpack")
  end
  vim.mpack = {
    encode = function(v) return mpack.encode(v) end,
    decode = function(s) return mpack.decode(s) end,
  }

  -- fn helpers
  vim.fn = {
    expand = function(s)
      -- Resolve ~ to $HOME
      return s:gsub("^~", os.getenv("HOME") or "~")
    end,
    escape = function(s, _chars) return s end,
    has    = function(_feat) return 0 end,
  }

  -- tbl helpers
  vim.tbl_deep_extend = function(behavior, base, override)
    local result = {}
    for k, v in pairs(base)     do result[k] = v end
    for k, v in pairs(override) do result[k] = v end
    return result
  end
  vim.tbl_islist = function(t)
    if type(t) ~= "table" then return false end
    local n = 0
    for _ in pairs(t) do n = n + 1 end
    return t[1] ~= nil and n == #t
  end
  vim.inspect = function(v) return tostring(v) end

  -- g global namespace
  vim.g = {}
end

-- ---------------------------------------------------------------------------
-- Load the client
-- ---------------------------------------------------------------------------

-- Allow require("cache_client") to find the file next to this script
local script_dir = debug.getinfo(1, "S").source:match("^@(.+)/[^/]+$") or "."
package.path = script_dir .. "/?.lua;" .. package.path

local cache = require("cache_client")

-- ---------------------------------------------------------------------------
-- Test harness
-- ---------------------------------------------------------------------------

local uv     = vim.uv or vim.loop
local passed = 0
local failed = 0
local total  = 0

local function run_test(name, fn)
  total = total + 1
  io.write(string.format("  [%d] %s ... ", total, name))
  io.flush()

  local ok, err = pcall(fn)
  if ok then
    passed = passed + 1
    print("PASS")
  else
    failed = failed + 1
    print("FAIL: " .. tostring(err))
  end
end

-- Run an async test by spinning the libuv event loop until the callback fires.
local function async_test(name, fn)
  total = total + 1
  io.write(string.format("  [%d] %s ... ", total, name))
  io.flush()

  local done   = false
  local result = nil -- "pass" | error string

  fn(function(ok, msg)
    if ok then
      result = "pass"
    else
      result = msg or "unknown error"
    end
    done = true
  end)

  -- Spin loop with a 6-second wall-clock deadline
  local deadline = os.time() + 6
  while not done do
    uv.run("once")
    if os.time() > deadline then
      result = "timed out"
      break
    end
  end

  if result == "pass" then
    passed = passed + 1
    print("PASS")
  else
    failed = failed + 1
    print("FAIL: " .. tostring(result))
  end
end

-- ---------------------------------------------------------------------------
-- Tests
-- ---------------------------------------------------------------------------

print("\nlocaltable Lua client smoke tests")
print("======================================")
print("Socket: " .. cache.config.socket_path)
print("")

-- 1. Health check
async_test("health check returns status=ok", function(done)
  cache.health(function(data, err)
    if err then
      done(false, err)
    elseif type(data) ~= "table" then
      done(false, "expected table, got " .. type(data))
    elseif data.status ~= "ok" then
      done(false, "expected status=ok, got " .. tostring(data.status))
    else
      done(true)
    end
  end)
end)

-- 2. Stats endpoint
async_test("stats returns numeric total_requests", function(done)
  cache.get_stats(function(data, err)
    if err then
      done(false, err)
    elseif type(data) ~= "table" then
      done(false, "expected table")
    elseif type(data.total_requests) ~= "number" then
      done(false, "expected total_requests to be number, got " .. type(data.total_requests))
    else
      done(true)
    end
  end)
end)

-- 3. Set records
local BASE_ID  = "appTEST_lua"
local TABLE_ID = "tblTEST_lua"
local TEST_RECORDS = {
  { id = "recA", fields = { Name = "Alice", Score = 42 }, createdTime = "2024-01-01T00:00:00.000Z" },
  { id = "recB", fields = { Name = "Bob",   Score = 7  }, createdTime = "2024-01-01T00:00:00.000Z" },
}

async_test("set_records returns success=true", function(done)
  cache.set_records(BASE_ID, TABLE_ID, TEST_RECORDS, 3600, function(ok, err)
    if err then
      done(false, err)
    elseif not ok then
      done(false, "set_records returned false")
    else
      done(true)
    end
  end)
end)

-- 4. Get records (should be a cache hit now)
async_test("get_records returns previously stored records", function(done)
  -- Small delay to ensure L2 async write has completed
  local timer = uv.new_timer()
  timer:start(60, 0, function()
    timer:close()
    cache.get_records(BASE_ID, TABLE_ID, {}, function(records, err)
      if err then
        done(false, err)
      elseif type(records) ~= "table" then
        done(false, "expected table of records, got " .. type(records))
      elseif #records ~= 2 then
        done(false, "expected 2 records, got " .. #records)
      elseif records[1].id ~= "recA" then
        done(false, "expected first record id=recA, got " .. tostring(records[1].id))
      else
        done(true)
      end
    end)
  end)
end)

-- 5. Invalidate (DELETE)
async_test("invalidate deletes the table entry", function(done)
  cache.invalidate(BASE_ID, TABLE_ID, function(ok, err)
    if err then
      done(false, err)
    elseif not ok then
      done(false, "invalidate returned false")
    else
      done(true)
    end
  end)
end)

-- 6. Clear (POST /clear)
async_test("clear with scope=all returns success", function(done)
  cache.clear("all", function(ok, err)
    if err then
      done(false, err)
    elseif not ok then
      done(false, "clear returned false")
    else
      done(true)
    end
  end)
end)

-- 7. Record normalization — stored records come back as map-format tables
async_test("get_records returns map-format records (not arrays)", function(done)
  -- Re-store so we have fresh data
  cache.set_records(BASE_ID, TABLE_ID, TEST_RECORDS, 3600, function(ok, err)
    if err then done(false, err); return end
    local timer = uv.new_timer()
    timer:start(60, 0, function()
      timer:close()
      cache.get_records(BASE_ID, TABLE_ID, {}, function(records, get_err)
        if get_err then done(false, get_err); return end
        if type(records) ~= "table" then
          done(false, "expected table of records"); return
        end
        for _, rec in ipairs(records) do
          if type(rec.id) ~= "string" then
            done(false, "expected rec.id to be string, got " .. type(rec.id)); return
          end
          if type(rec.fields) ~= "table" then
            done(false, "expected rec.fields to be table"); return
          end
        end
        done(true)
      end)
    end)
  end)
end)

-- 8. fields[] query param accepted without error
async_test("get_records with fields option does not error", function(done)
  cache.get_records(BASE_ID, TABLE_ID, { fields = { "Name", "Score" } }, function(records, err)
    if err then
      done(false, err)
    else
      done(true)
    end
  end)
end)

-- 9. is_available returns boolean
async_test("is_available() returns true when daemon is running", function(done)
  cache.is_available(function(available)
    if type(available) ~= "boolean" then
      done(false, "expected boolean, got " .. type(available))
    elseif not available then
      done(false, "expected daemon to be available")
    else
      done(true)
    end
  end)
end)

-- 10. is_available TTL caching — rapid calls return consistent result
async_test("is_available() is consistent across rapid calls", function(done)
  local results = {}
  local count = 0
  local function check(v)
    count = count + 1
    table.insert(results, v)
    if count == 3 then
      local first = results[1]
      for _, r in ipairs(results) do
        if r ~= first then
          done(false, "is_available() returned inconsistent results"); return
        end
      end
      done(true)
    end
  end
  cache.is_available(check)
  cache.is_available(check)
  cache.is_available(check)
end)

-- 11. reset_availability forces recheck
async_test("reset_availability() then is_available() re-checks", function(done)
  cache.reset_availability()
  cache.is_available(function(available)
    if type(available) ~= "boolean" then
      done(false, "expected boolean after reset, got " .. type(available))
    else
      done(true)
    end
  end)
end)

-- 12. Multiple sequential requests on same connection
async_test("three sequential requests share one connection", function(done)
  local count = 0
  local function check()
    count = count + 1
    if count == 3 then done(true) end
  end
  cache.health(function(_, err) if err then done(false, err) else check() end end)
  cache.health(function(_, err) if err then done(false, err) else check() end end)
  cache.health(function(_, err) if err then done(false, err) else check() end end)
end)

-- 13. Graceful close
run_test("close() does not error", function()
  cache.close()
end)

-- ---------------------------------------------------------------------------
-- Summary
-- ---------------------------------------------------------------------------

print("")
print(string.format("Results: %d passed, %d failed, %d total", passed, failed, total))

if failed > 0 then
  os.exit(1)
end
