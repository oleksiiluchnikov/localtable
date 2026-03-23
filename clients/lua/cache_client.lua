-- Localtable client for Lua/Neovim
-- Version: 0.5.0

local M = {}

---@class LocaltableClientConfig
---@field socket_path string|nil
---@field timeout_ms integer
---@field debug boolean
---@field api_key string|nil
---@field available_ttl_ms integer
---@field unavailable_ttl_ms integer

---@class LocaltableRecord
---@field id string
---@field fields table<string, any>
---@field createdTime string

---@class LocaltableSearchResult
---@field records LocaltableRecord[]
---@field total integer
---@field query string

-- Configuration
---@type LocaltableClientConfig
M.config = {
  socket_path    = nil,    -- auto-detected on first use; override via M.setup()
  timeout_ms     = 5000,
  debug          = false,
  api_key        = nil,    -- Airtable access token; sent as Authorization: Bearer <token>
  -- Time-based availability caching (from obsidian-airtable pattern):
  available_ttl_ms   = 60000,  -- trust "daemon is up" for 60 s
  unavailable_ttl_ms = 10000,  -- retry "daemon is down" after 10 s
}

--- Resolve the daemon socket path using platform-appropriate cache dir.
--- Checks the actual filesystem first so it works regardless of XDG settings.
--- @return string
local function resolve_socket_path()
  local uv_local = vim.uv or vim.loop
  -- macOS: ~/Library/Caches/localtable/
  local macos_path = vim.fn.expand("~/Library/Caches/localtable/localtable.sock")
  local stat = uv_local.fs_stat(macos_path)
  if stat and stat.type == "socket" then
    return macos_path
  end
  -- XDG / Linux: ~/.cache/localtable/
  local xdg_path = vim.fn.expand("~/.cache/localtable/localtable.sock")
  stat = uv_local.fs_stat(xdg_path)
  if stat and stat.type == "socket" then
    return xdg_path
  end
  -- Default: platform heuristic
  if vim.fn.has("mac") == 1 then
    return macos_path
  end
  return xdg_path
end

-- State
local uv = vim.uv or vim.loop
local socket = nil
local socket_reading = false  -- tracks whether read_start() has been called
local request_id_counter = 0
local pending_requests = {} -- [req_id] = { callback = fn, timer = uv_timer }

-- Read buffer for stream reassembly
local read_buf = ""

-- Time-based availability state
local _available     = nil    -- nil | true | false
local _available_at  = 0      -- os.clock() * 1000 at last check

--- Setup client with custom config
--- @param opts table Configuration options
function M.setup(opts)
  M.config = vim.tbl_deep_extend("force", M.config, opts or {})
  -- Auto-detect socket path if not explicitly provided
  if not M.config.socket_path then
    M.config.socket_path = resolve_socket_path()
  end
  if M.config.debug then
    print("localtable: socket path = " .. M.config.socket_path)
  end
end

--- Percent-encode a string for use in a URL query parameter value.
--- Encodes everything except unreserved characters (RFC 3986 §2.3).
--- vim.fn.escape() is a Vim regex escaper, not a URL encoder — never use it here.
--- @param s string
--- @return string
local function url_encode(s)
  return (s:gsub("[^A-Za-z0-9%-_.~]", function(c)
    return string.format("%%%02X", string.byte(c))
  end))
end

--- Generate unique request ID
--- @return string
local function gen_request_id()
  request_id_counter = request_id_counter + 1
  return string.format("req_%d", request_id_counter)
end

--- Cancel a pending request's timer (does not invoke callback).
--- @param req_id string
local function cancel_timer(req_id)
  local entry = pending_requests[req_id]
  if entry and entry.timer then
    entry.timer:stop()
    entry.timer:close()
    entry.timer = nil
  end
end

--- Tear down the socket and fail all pending requests.
--- @param reason string
local function reset_socket(reason)
  if socket then
    pcall(function() socket:read_stop() end)
    pcall(function() socket:close() end)
    socket = nil
  end
  socket_reading = false
  read_buf = ""

  local snapshot = pending_requests
  pending_requests = {}

  for _, entry in pairs(snapshot) do
    if entry.timer then
      pcall(function()
        entry.timer:stop()
        entry.timer:close()
      end)
    end
    entry.callback(nil, reason)
  end
end

--- Encode a uint32 as 4 big-endian bytes.
--- Uses plain arithmetic to avoid LuaJIT bit.lshift sign-extension on the high byte.
--- @param n number
--- @return string 4-byte string
local function encode_u32_be(n)
  local b4 = n % 256; n = math.floor(n / 256)
  local b3 = n % 256; n = math.floor(n / 256)
  local b2 = n % 256; n = math.floor(n / 256)
  local b1 = n % 256
  return string.char(b1, b2, b3, b4)
end

--- Decode 4 big-endian bytes to uint32.
--- Uses plain arithmetic to avoid LuaJIT bit.lshift producing negative int32 for bytes >= 128.
--- @param s string must be at least 4 bytes
--- @return number
local function decode_u32_be(s)
  local b1, b2, b3, b4 = string.byte(s, 1, 4)
  return b1 * 16777216 + b2 * 65536 + b3 * 256 + b4
end

--- Normalize a single record from either wire format to a plain table.
--- The daemon may return records as arrays [id, fields, createdTime] over the
--- MessagePack path, or as maps {id, fields, createdTime} over the HTTP path.
--- Always normalize to the map form so callers get a consistent shape.
--- @param rec any
--- @return LocaltableRecord
local function normalize_record(rec)
  if type(rec) == "table" and #rec >= 2 and type(rec[1]) == "string" then
    -- Looks like an array-format record [id, fields, createdTime]
    return {
      id          = tostring(rec[1] or ""),
      fields      = rec[2] or {},
      createdTime = tostring(rec[3] or ""),
    }
  end
  -- Already in map format (or unknown shape — return as-is)
  return rec
end

--- Process all complete frames in read_buf.
local function process_buf()
  while #read_buf >= 4 do
    local msg_len = decode_u32_be(read_buf)
    if #read_buf < 4 + msg_len then
      break -- incomplete frame; wait for more data
    end

    local response_data = read_buf:sub(5, 4 + msg_len)
    read_buf = read_buf:sub(5 + msg_len)

    local ok, response = pcall(vim.mpack.decode, response_data)
    if not ok then
      if M.config.debug then
        print("localtable: failed to decode response: " .. tostring(response))
      end
    elseif response and response.id and pending_requests[response.id] then
      local req_id = response.id
      cancel_timer(req_id)
      local cb = pending_requests[req_id].callback
      pending_requests[req_id] = nil

      if response.status == 200 then
        cb(response.body, nil)
      else
        local err_msg = "Request failed"
        if type(response.body) == "table" and response.body.error then
          err_msg = response.body.error
        end
        cb(nil, err_msg)
      end
    end
  end
end

--- Start reading on the current socket (idempotent).
--- `is_reading()` does not exist in luv/vim.uv; track state with a local flag.
local function ensure_reading()
  if socket and not socket_reading then
    socket_reading = true
    socket:read_start(function(read_err, data)
      if read_err then
        reset_socket("Socket read error: " .. tostring(read_err))
        return
      end
      if data == nil then
        -- EOF: server closed the connection
        reset_socket("Socket closed by server")
        return
      end
      read_buf = read_buf .. data
      process_buf()
    end)
  end
end

--- Connect to daemon socket.
--- @param callback fun(err: string?)
local function connect(callback)
  if socket then
    callback(nil)
    return
  end

  -- Resolve path lazily in case setup() was never called
  if not M.config.socket_path then
    M.config.socket_path = resolve_socket_path()
  end

  read_buf = ""
  socket = uv.new_pipe(false)

  socket:connect(M.config.socket_path, function(err)
    if err then
      socket = nil
      callback("Failed to connect to daemon: " .. tostring(err))
    else
      if M.config.debug then
        print("localtable: connected to daemon")
      end
      ensure_reading()
      callback(nil)
    end
  end)
end

--- Send request to daemon.
--- @param method string HTTP method
--- @param path string Request path
--- @param body table? Request body
--- @param callback fun(response: table?, err: string?)
--- @param extra_headers table<string, string>|nil
local function send_request(method, path, body, callback, extra_headers)
  -- Auto-reconnect: if socket is closing or inactive, discard it.
  if socket and (socket:is_closing() or not socket:is_active()) then
    socket = nil
    read_buf = ""
  end

  connect(function(err)
    if err then
      callback(nil, err)
      return
    end

    local req_id = gen_request_id()

    local headers = {}
    if M.config.api_key and M.config.api_key ~= "" then
      headers["Authorization"] = "Bearer " .. M.config.api_key
    end
    if extra_headers then
      for key, value in pairs(extra_headers) do
        headers[key] = value
      end
    end

    local request = {
      id      = req_id,
      method  = method,
      path    = path,
      body    = body,
      headers = headers,
    }

    -- Encode request as MessagePack
    local ok, encoded = pcall(vim.mpack.encode, request)
    if not ok then
      callback(nil, "Failed to encode request: " .. tostring(encoded))
      return
    end

    -- 4-byte big-endian length prefix + MessagePack body
    local message = encode_u32_be(#encoded) .. encoded

    -- Create per-request timeout timer
    local timer = uv.new_timer()
    timer:start(M.config.timeout_ms, 0, function()
      timer:stop()
      timer:close()
      if pending_requests[req_id] then
        pending_requests[req_id].timer = nil
        local cb = pending_requests[req_id].callback
        pending_requests[req_id] = nil
        cb(nil, "Request timed out after " .. M.config.timeout_ms .. "ms")
      end
    end)

    -- Register pending request before writing (avoid race if write cb fires sync)
    pending_requests[req_id] = { callback = callback, timer = timer }

    socket:write(message, function(write_err)
      if write_err then
        cancel_timer(req_id)
        pending_requests[req_id] = nil
        -- reset_socket nils the socket so the next request reconnects
        reset_socket("Socket write error: " .. tostring(write_err))
        callback(nil, "Failed to write request: " .. tostring(write_err))
      end
    end)
  end)
end

-- ---------------------------------------------------------------------------
-- Public API
-- ---------------------------------------------------------------------------

--- Check daemon availability with time-based TTL caching.
--- Positive result cached for available_ttl_ms (default 60 s).
--- Negative result cached for unavailable_ttl_ms (default 10 s).
--- @param callback fun(available: boolean)
function M.is_available(callback)
  local now_ms = math.floor(uv.now())  -- uv.now() returns ms since loop start
  local ttl = (_available == true) and M.config.available_ttl_ms
                                     or M.config.unavailable_ttl_ms
  if _available ~= nil and (now_ms - _available_at) < ttl then
    callback(_available)
    return
  end

  M.health(function(data, err)
    if err then
      _available    = false
      _available_at = math.floor(uv.now())
      callback(false)
    else
      _available    = true
      _available_at = math.floor(uv.now())
      callback(true)
    end
  end)
end

--- Reset the cached availability so the next is_available() call re-checks.
function M.reset_availability()
  _available    = nil
  _available_at = 0
end

--- Get records from cache.
--- @param base_id string Base ID
--- @param table_id string Table ID
--- @param opts table? Options:
---   view         string?   — Airtable view name
---   filter       string?   — Airtable formula filter
---   fields       table?    — list of field names to return (field projection)
---   maxRecords   number?   — max records to return
---   force_refresh boolean? — bypass L1/L2 and refetch from Airtable
---   skip_daemon  boolean?  — bypass socket, use HTTP fallback
--- @param callback fun(records: table?, err: string?)
function M.get_records(base_id, table_id, opts, callback)
  opts = opts or {}

  local path = string.format("/v0/%s/%s", base_id, table_id)

  local query_parts = {}
  if opts.view then
    table.insert(query_parts, "view=" .. url_encode(opts.view))
  end
  if opts.filter then
    table.insert(query_parts, "filterByFormula=" .. url_encode(opts.filter))
  end
  if opts.maxRecords then
    table.insert(query_parts, "maxRecords=" .. opts.maxRecords)
  end
  -- Field projection: repeat fields[]=FieldName for each requested field
  if opts.fields and type(opts.fields) == "table" then
    for _, field in ipairs(opts.fields) do
      table.insert(query_parts, "fields[]=" .. url_encode(field))
    end
  end

  if #query_parts > 0 then
    path = path .. "?" .. table.concat(query_parts, "&")
  end

  local headers = {}
  if opts.force_refresh then
    headers["X-Localtable-Cache-Control"] = "bypass"
  end
  if opts.resolve_links then
    headers["X-Localtable-Resolve-Links"] = "true"
  end

  send_request("GET", path, nil, function(response, err)
    if err then
      callback(nil, err)
      return
    end

    -- Extract the records array from the response body
    local raw_records = nil
    if type(response) == "table" then
      if response.records then
        raw_records = response.records
      elseif vim.tbl_islist and vim.tbl_islist(response) then
        raw_records = response
      end
    end
    raw_records = raw_records or {}

    -- Normalize each record from array or map format
    local records = {}
    for i, rec in ipairs(raw_records) do
      records[i] = normalize_record(rec)
    end

    callback(records, nil)
  end, next(headers) and headers or nil)
end

--- Set records in cache.
--- @param base_id string Base ID
--- @param table_id string Table ID
--- @param records table Records to cache
--- @param ttl number? TTL in seconds
--- @param callback fun(success: boolean, err: string?)
function M.set_records(base_id, table_id, records, ttl, callback)
  local path = string.format("/_local/cache/bases/%s/tables/%s", base_id, table_id)

  local body = {
    records = records,
    ttl     = ttl,
  }

  send_request("POST", path, body, function(response, err)
    if err then
      callback(false, err)
    else
      callback(true, nil)
    end
  end)
end

--- Invalidate cache for table.
--- @param base_id string Base ID
--- @param table_id string Table ID
--- @param callback fun(success: boolean, err: string?)
function M.invalidate(base_id, table_id, callback)
  local path = string.format("/_local/cache/bases/%s/tables/%s", base_id, table_id)

  send_request("DELETE", path, nil, function(response, err)
    if err then
      callback(false, err)
    else
      callback(true, nil)
    end
  end)
end

--- Get cache statistics.
--- @param callback fun(stats: table?, err: string?)
function M.get_stats(callback)
  send_request("GET", "/_local/stats", nil, callback)
end

--- Clear cache.
--- @param scope string? Scope to clear ("all", "base:app_xyz", "table:app_xyz:tbl_abc")
--- @param callback fun(success: boolean, err: string?)
function M.clear(scope, callback)
  scope = scope or "all"

  local body = { scope = scope }

  send_request("POST", "/_local/cache/clear", body, function(response, err)
    if err then
      callback(false, err)
    else
      callback(true, nil)
    end
  end)
end

--- Check daemon health.
--- @param callback fun(health: table?, err: string?)
function M.health(callback)
  send_request("GET", "/_local/health", nil, callback)
end

--- Search records in daemon cache.
--- @param base_id string Base ID
--- @param table_id string Table ID
--- @param query string Search query
--- @param opts table? Options:
---   fields table? — restrict search to these field names
--- @param callback fun(result: table?, err: string?)
---   result: LocaltableSearchResult
function M.search_records(base_id, table_id, query, opts, callback)
  opts = opts or {}

  local path = string.format("/_local/search/bases/%s/tables/%s?q=%s", base_id, table_id, url_encode(query))

  if opts.fields and type(opts.fields) == "table" then
    for _, field in ipairs(opts.fields) do
      path = path .. "&fields[]=" .. url_encode(field)
    end
  end

  send_request("GET", path, nil, function(response, err)
    if err then
      callback(nil, err)
      return
    end

    local records = {}
    if type(response) == "table" and response.records then
      for i, rec in ipairs(response.records) do
        records[i] = normalize_record(rec)
      end
    end

    callback({
      records = records,
      total   = (type(response) == "table" and response.total) or #records,
      query   = (type(response) == "table" and response.query) or query,
    }, nil)
  end)
end

--- Create a single record via the daemon write-through proxy.
--- @param base_id string
--- @param table_id string
--- @param fields table Field values to set
--- @param callback fun(record: table?, err: string?)
function M.create_record(base_id, table_id, fields, callback)
  local path = string.format("/v0/%s/%s", base_id, table_id)
  send_request("POST", path, { fields = fields }, function(response, err)
    if err then callback(nil, err) return end
    callback(normalize_record(response), nil)
  end)
end

--- Create multiple records (batch) via the daemon write-through proxy.
--- @param base_id string
--- @param table_id string
--- @param fields_list table[] List of field-value tables
--- @param callback fun(records: table[]?, err: string?)
function M.create_records(base_id, table_id, fields_list, callback)
  local path = string.format("/v0/%s/%s", base_id, table_id)
  local records = {}
  for i, fields in ipairs(fields_list) do
    records[i] = { fields = fields }
  end
  send_request("POST", path, { records = records }, function(response, err)
    if err then callback(nil, err) return end
    local records = {}
    if type(response) == "table" and response.records then
      for i, rec in ipairs(response.records) do
        records[i] = normalize_record(rec)
      end
    end
    callback(records, nil)
  end)
end

--- Update a single record (PATCH) via the daemon write-through proxy.
--- @param base_id string
--- @param table_id string
--- @param record_id string Record ID (recXXX)
--- @param fields table Fields to update
--- @param callback fun(record: table?, err: string?)
function M.update_record(base_id, table_id, record_id, fields, callback)
  local path = string.format("/v0/%s/%s/%s", base_id, table_id, record_id)
  send_request("PATCH", path, { fields = fields }, function(response, err)
    if err then callback(nil, err) return end
    callback(normalize_record(response), nil)
  end)
end

--- Batch-update records (PATCH) via the daemon write-through proxy.
--- @param base_id string
--- @param table_id string
--- @param updates table[] List of { id: string, fields: table }
--- @param callback fun(records: table[]?, err: string?)
function M.update_records(base_id, table_id, updates, callback)
  local path = string.format("/v0/%s/%s", base_id, table_id)
  send_request("PATCH", path, { records = updates }, function(response, err)
    if err then callback(nil, err) return end
    local records = {}
    if type(response) == "table" and response.records then
      for i, rec in ipairs(response.records) do
        records[i] = normalize_record(rec)
      end
    end
    callback(records, nil)
  end)
end

--- Delete a single record via the daemon write-through proxy.
--- @param base_id string
--- @param table_id string
--- @param record_id string Record ID (recXXX)
--- @param callback fun(success: boolean, err: string?)
function M.delete_record(base_id, table_id, record_id, callback)
  local path = string.format("/v0/%s/%s/%s", base_id, table_id, record_id)
  send_request("DELETE", path, nil, function(response, err)
    if err then callback(false, err) return end
    callback(true, nil)
  end)
end

--- Close connection to daemon.
function M.close()
  reset_socket("Client closed connection")
end

-- Automatically close the socket when Neovim exits so the daemon doesn't see
-- a half-open connection.  The autocmd is registered once at module load time.
do
  local ok, _ = pcall(vim.api.nvim_create_autocmd, "VimLeavePre", {
    group = vim.api.nvim_create_augroup("LocaltableClientCleanup", { clear = true }),
    callback = function()
      M.close()
    end,
    desc = "Close localtable socket on exit",
  })
  if not ok then
    -- Neovim API not available in this context (e.g. tests) — ignore.
  end
end

return M
