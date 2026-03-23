/**
 * Localtable client — canonical TypeScript implementation.
 *
 * Transport strategy:
 *   1. Unix socket (primary) — length-prefixed MessagePack frames.
 *      macOS:  ~/Library/Caches/localtable/localtable.sock
 *      Linux:  ~/.cache/localtable/localtable.sock
 *   2. HTTP fallback — JSON over http://localhost:{port} if the socket is
 *      unavailable (e.g. inside a web Worker or on Windows).
 *
 * Works in: Neovim (via ts-node), Obsidian, Raycast, plain Node.js.
 * Version: 0.3.0
 */

import * as net from "net";
import * as msgpack from "msgpack-lite";
import { Buffer } from "buffer";
import { homedir } from "os";
import { join } from "path";

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

export interface CacheClientConfig {
  /** Unix socket path. Defaults to platform-appropriate path. */
  socketPath?: string;
  /** HTTP fallback URL. Defaults to 'http://localhost:8899'. */
  httpUrl?: string;
  /** Request timeout in ms. Default: 5000. */
  timeout?: number;
  /** Enable debug logging. Default: false. */
  debug?: boolean;
  /**
   * How long (ms) to trust a successful health-check result.
   * Default: 60000 (1 minute).
   */
  availableTtl?: number;
  /**
   * How long (ms) to trust a failed health-check result before retrying.
   * Default: 10000 (10 seconds).
   */
  unavailableTtl?: number;
  /**
   * Airtable access token sent as Authorization: Bearer <token> on every request.
   * Required when the daemon was started without a global AIRTABLE_API_KEY,
   * or when you want to override the daemon's upstream credentials.
   * The token is never stored on disk — it lives only in process memory.
   */
  apiKey?: string;
}

export interface FetchOptions {
  view?: string;
  filter?: string;
  /** Limit field projection — only return these fields. */
  fields?: string[];
  maxRecords?: number;
  forceRefresh?: boolean;
  /**
   * When true, bypass the daemon entirely and go straight to the HTTP fallback
   * (useful for forcing a fresh Airtable API fetch or testing without a daemon).
   */
  skipDaemon?: boolean;
  /**
   * When true, the daemon resolves multipleRecordLinks fields from raw record
   * IDs (["recXXX"]) to human-readable primary field values (["Alice","Bob"]).
   * Resolved results are cached separately from unresolved ones.
   */
  resolveLinks?: boolean;
}

export interface SearchOptions {
  /** Fields to restrict search to. Omit to search all fields. */
  fields?: string[];
}

export interface MutationOptions {
  typecast?: boolean;
  returnFieldsByFieldId?: boolean;
}

export interface CreateFieldPayload {
  name: string;
  type: string;
  description?: string;
  options?: unknown;
}

export interface CreateResult {
  id: string;
  fields: Record<string, unknown>;
  createdTime: string;
}

export interface BatchUpdateItem {
  id: string;
  fields: Record<string, unknown>;
}

export interface AirtableRecord {
  id: string;
  fields: Record<string, unknown>;
  createdTime: string;
}

export interface CacheStats {
  l1: {
    hits: number;
    misses: number;
    size_bytes: number;
    capacity_bytes: number;
    entries: number;
  };
  l2: {
    hits: number;
    misses: number;
    size_bytes: number;
    capacity_bytes: number;
    entries: number;
  };
  hit_rate: number;
  total_requests: number;
}

interface HealthResponse {
  status: string;
  version: string;
}

interface SchemaResponse {
  tables: unknown[];
}

type BaseMetadataResponse = Record<string, unknown>;

interface SearchResponse {
  records?: unknown[];
  total?: number;
  query?: string;
}

interface RecordsResponse {
  records?: unknown[];
}

interface ErrorBody {
  error?: string;
}

interface SocketResponse {
  id?: string;
  status?: number;
  body?: unknown;
}

interface RequestOptions {
  skipDaemon?: boolean;
  headers?: Record<string, string>;
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

export class Localtable {
  private readonly config: Required<CacheClientConfig>;
  private socket: net.Socket | null = null;
  private requestIdCounter = 0;
  private pendingRequests = new Map<
    string,
    (data: unknown, error?: string) => void
  >();
  private readBuffer = Buffer.alloc(0);

  // Time-based availability cache (from obsidian-airtable pattern).
  // null = not yet checked; boolean = last result; _availableAt = when checked.
  private _available: boolean | null = null;
  private _availableAt = 0;

  constructor(config: CacheClientConfig = {}) {
    this.config = {
      socketPath: config.socketPath ?? Localtable.defaultSocketPath(),
      httpUrl: config.httpUrl ?? "http://localhost:8899",
      timeout: config.timeout ?? 5000,
      debug: config.debug ?? false,
      availableTtl: config.availableTtl ?? 60_000,
      unavailableTtl: config.unavailableTtl ?? 10_000,
      apiKey: config.apiKey ?? "",
    };
  }

  // -------------------------------------------------------------------------
  // Public API
  // -------------------------------------------------------------------------

  /**
   * Check whether the daemon is reachable.
   * Result is cached with time-based TTL:
   *   - 60 s when daemon is up (configurable via `availableTtl`)
   *   - 10 s when daemon is down (configurable via `unavailableTtl`)
   * This prevents hammering a dead daemon on every request while still
   * recovering quickly when it comes back up.
   */
  async isAvailable(): Promise<boolean> {
    const now = Date.now();
    const ttl = this._available
      ? this.config.availableTtl
      : this.config.unavailableTtl;
    if (this._available !== null && now - this._availableAt < ttl) {
      return this._available;
    }
    try {
      await this.health();
      this._available = true;
    } catch {
      this._available = false;
    }
    this._availableAt = Date.now();
    return this._available;
  }

  /** Force the next `isAvailable()` call to re-check immediately. */
  resetAvailability(): void {
    this._available = null;
    this._availableAt = 0;
  }

  /** Get records from cache. */
  async getRecords(
    baseId: string,
    tableId: string,
    options: FetchOptions = {},
  ): Promise<AirtableRecord[]> {
    const path = `/v0/${baseId}/${tableId}`;
    const qs = new URLSearchParams();
    if (options.view) qs.set("view", options.view);
    if (options.filter) qs.set("filterByFormula", options.filter);
    if (options.maxRecords) qs.set("maxRecords", String(options.maxRecords));
    // Field projection: pass each field as fields[]=FieldName
    if (options.fields) {
      for (const f of options.fields) qs.append("fields[]", f);
    }

    const fullPath = qs.toString() ? `${path}?${qs}` : path;
    const headers: Record<string, string> = {};
    if (options.forceRefresh) {
      headers["X-Localtable-Cache-Control"] = "bypass";
    }
    if (options.resolveLinks) {
      headers["X-Localtable-Resolve-Links"] = "true";
    }
    const response = getRecordsResponse(await this.request(
      "GET",
      fullPath,
      undefined,
      { skipDaemon: options.skipDaemon, headers },
    ));

    // Normalize — daemon may return [id, fields, createdTime] arrays over
    // the MessagePack path or {id, fields, createdTime} objects over HTTP.
    return (response.records ?? []).map(normalizeRecord);
  }

  /** Store records in cache. */
  async setRecords(
    baseId: string,
    tableId: string,
    records: AirtableRecord[],
    ttl?: number,
  ): Promise<void> {
    const path = `/_local/cache/bases/${baseId}/tables/${tableId}`;
    await this.request("POST", path, { records, ttl });
  }

  /** Invalidate (delete) cached records for a table. */
  async invalidate(baseId: string, tableId: string): Promise<void> {
    const path = `/_local/cache/bases/${baseId}/tables/${tableId}`;
    await this.request("DELETE", path);
  }

  /** Clear all (or scoped) cache entries. */
  async clear(scope: string = "all"): Promise<void> {
    await this.request("POST", "/_local/cache/clear", { scope });
  }

  /** Get cache statistics. */
  async getStats(): Promise<CacheStats> {
    return parseCacheStats(await this.request("GET", "/_local/stats"));
  }

  /** Check daemon health. */
  async health(): Promise<HealthResponse> {
    return parseHealthResponse(await this.request("GET", "/_local/health"));
  }

  /**
   * Fetch the schema (tables + fields) for a base via the daemon.
   * The daemon proxies this to the Airtable Meta API with rate-limiting.
   */
  async getSchema(baseId: string): Promise<SchemaResponse> {
    return parseSchemaResponse(await this.request("GET", `/v0/meta/bases/${baseId}/tables`));
  }

  /** Fetch base metadata via the daemon Meta API proxy. */
  async getBaseMetadata(baseId: string): Promise<BaseMetadataResponse> {
    return parseObjectResponse(await this.request("GET", `/v0/meta/bases/${baseId}`));
  }

  /**
   * Full-text search over cached records server-side.
   * The daemon searches all field values (or specific `fields`) for `query`.
   * Returns matching records plus `total` and `query` metadata.
   */
  async searchRecords(
    baseId: string,
    tableId: string,
    query: string,
    options: SearchOptions = {},
  ): Promise<{ records: AirtableRecord[]; total: number; query: string }> {
    const qs = new URLSearchParams({ q: query });
    if (options.fields) {
      for (const f of options.fields) qs.append("fields[]", f);
    }
    const path = `/_local/search/bases/${baseId}/tables/${tableId}?${qs}`;
    const response = parseSearchResponse(await this.request("GET", path));
    return {
      records: (response.records ?? []).map(normalizeRecord),
      total: response.total ?? 0,
      query: response.query ?? query,
    };
  }

  // -------------------------------------------------------------------------
  // CRUD write-through mutations
  // All mutations are proxied through the daemon so the cache is automatically
  // invalidated after each write.
  // -------------------------------------------------------------------------

  /** Create a single record. Returns the new record with its assigned ID. */
  async createRecord(
    baseId: string,
    tableId: string,
    fields: Record<string, unknown>,
    options: MutationOptions = {},
  ): Promise<AirtableRecord> {
    const path = `/v0/${baseId}/${tableId}`;
    const response = await this.request("POST", path, { fields, ...options });
    return normalizeRecord(response);
  }

  /**
   * Batch-create multiple records.
   * Automatically chunked by the daemon (max 10 per Airtable API call).
   */
  async createRecords(
    baseId: string,
    tableId: string,
    fieldsList: Record<string, unknown>[],
    options: MutationOptions = {},
  ): Promise<AirtableRecord[]> {
    const path = `/v0/${baseId}/${tableId}`;
    const response = getRecordsResponse(await this.request("POST", path, {
      records: fieldsList.map((fields) => ({ fields })),
      ...options,
    }));
    return (response.records ?? []).map(normalizeRecord);
  }

  /** Fetch a single Airtable record by ID via the daemon proxy. */
  async getRecord(
    baseId: string,
    tableId: string,
    recordId: string,
  ): Promise<AirtableRecord> {
    const path = `/v0/${baseId}/${tableId}/${recordId}`;
    return normalizeRecord(await this.request("GET", path));
  }

  /** Update a record (PATCH — partial field update). */
  async updateRecord(
    baseId: string,
    tableId: string,
    recordId: string,
    fields: Record<string, unknown>,
    options: MutationOptions = {},
  ): Promise<AirtableRecord> {
    const path = `/v0/${baseId}/${tableId}/${recordId}`;
    const response = await this.request("PATCH", path, { fields, ...options });
    return normalizeRecord(response);
  }

  /**
   * Batch-update multiple records.
   * Each item must have `id` and `fields`.
   */
  async updateRecords(
    baseId: string,
    tableId: string,
    updates: BatchUpdateItem[],
    options: MutationOptions = {},
  ): Promise<AirtableRecord[]> {
    const path = `/v0/${baseId}/${tableId}`;
    const response = getRecordsResponse(await this.request("PATCH", path, {
      records: updates,
      ...options,
    }));
    return (response.records ?? []).map(normalizeRecord);
  }

  /** Delete a record by ID. */
  async deleteRecord(
    baseId: string,
    tableId: string,
    recordId: string,
  ): Promise<void> {
    const path = `/v0/${baseId}/${tableId}/${recordId}`;
    await this.request("DELETE", path);
  }

  /** Create a field through the Airtable Meta API proxy. */
  async createField(
    baseId: string,
    tableId: string,
    payload: CreateFieldPayload,
  ): Promise<Record<string, unknown>> {
    return parseObjectResponse(
      await this.request("POST", `/v0/meta/bases/${baseId}/tables/${tableId}/fields`, payload),
    );
  }

  /** Close the Unix socket connection and fail all pending requests. */
  close(): void {
    if (this.socket) {
      this.socket.destroy();
      this.socket = null;
    }
    this.readBuffer = Buffer.alloc(0);
    for (const [id, cb] of this.pendingRequests) {
      this.pendingRequests.delete(id);
      cb(null, "Client closed");
    }
  }

  // -------------------------------------------------------------------------
  // Transport
  // -------------------------------------------------------------------------

  private async request(
    method: string,
    path: string,
    body?: unknown,
    options?: RequestOptions,
  ): Promise<unknown> {
    // skipDaemon: bypass socket entirely, go straight to HTTP fallback.
    if (!options?.skipDaemon && typeof net.createConnection === "function") {
      try {
        return await this.requestViaSocket(method, path, body, options?.headers);
      } catch (socketErr: unknown) {
        if (this.config.debug) {
          console.debug(
            "[localtable] socket error, falling back to HTTP:",
            socketErr,
          );
        }
        if (this.socket) {
          this.socket.destroy();
          this.socket = null;
        }
      }
    }

    return this.requestViaHttp(method, path, body, options?.headers);
  }

  // ---- Unix socket -------------------------------------------------------

  private requestViaSocket(
    method: string,
    path: string,
    body?: unknown,
    extraHeaders?: Record<string, string>,
  ): Promise<unknown> {
    return new Promise((resolve, reject) => {
      const requestId = this.genRequestId();
      // Include upstream auth in the headers map.
      const headers: Record<string, string> = {};
      if (this.config.apiKey) {
        headers.Authorization = `Bearer ${this.config.apiKey}`;
      }
      if (extraHeaders) {
        Object.assign(headers, extraHeaders);
      }
      const requestObj = { id: requestId, method, path, body, headers };

      const encoded = Buffer.from(msgpack.encode(requestObj));
      const length = Buffer.alloc(4);
      length.writeUInt32BE(encoded.length, 0);
      const message = Buffer.concat([length, encoded]);

      // Register callback before writing to avoid a race with sync callbacks.
      this.pendingRequests.set(requestId, (data, error) => {
        clearTimeout(timer);
        if (error) reject(new Error(error));
        else resolve(data);
      });

      const timer = setTimeout(() => {
        if (this.pendingRequests.has(requestId)) {
          this.pendingRequests.delete(requestId);
          reject(new Error(`Request timeout after ${this.config.timeout}ms`));
        }
      }, this.config.timeout);

      const doWrite = () => {
        this.socket!.write(message, (err?: Error | null) => {
          if (err) {
            clearTimeout(timer);
            this.pendingRequests.delete(requestId);
            reject(new Error(`Socket write error: ${err.message}`));
          }
        });
      };

      if (!this.socket || this.socket.destroyed) {
        this.connectSocket(reject, timer, requestId, doWrite);
      } else {
        doWrite();
      }
    });
  }

  private connectSocket(
    reject: (err: Error) => void,
    timer: ReturnType<typeof setTimeout>,
    requestId: string,
    onConnected: () => void,
  ): void {
    const sock = net.createConnection(this.config.socketPath);
    this.socket = sock;
    this.readBuffer = Buffer.alloc(0);

    sock.once("connect", () => {
      if (this.config.debug) console.debug("[localtable] socket connected");
      onConnected();
    });

    sock.on("data", (chunk: Buffer) => {
      this.readBuffer = Buffer.concat([this.readBuffer, chunk]);
      this.processReadBuffer();
    });

    // Single consolidated error handler.  If the socket errors before the
    // 'connect' event fires the initiating request must be failed directly
    // (timer + pendingRequests entry); after connect all pending requests are
    // failed via failAllPending as before.
    let connected = false;
    sock.once("connect", () => {
      connected = true;
    });
    sock.on("error", (err: Error) => {
      if (this.config.debug)
        console.debug("[localtable] socket error:", err.message);
      this.socket = null;
      this._available = false;
      this._availableAt = Date.now();
      if (!connected) {
        // Connection-time error — clean up only the initiating request.
        clearTimeout(timer);
        this.pendingRequests.delete(requestId);
        reject(new Error(`Cannot connect to daemon socket: ${err.message}`));
      } else {
        this.failAllPending(`Socket error: ${err.message}`);
      }
    });

    sock.on("close", () => {
      if (this.config.debug) console.debug("[localtable] socket closed");
      this.socket = null;
      this.failAllPending("Socket closed by server");
    });
  }

  private processReadBuffer(): void {
    while (this.readBuffer.length >= 4) {
      const msgLen = this.readBuffer.readUInt32BE(0);
      if (this.readBuffer.length < 4 + msgLen) break;

      const msgData = this.readBuffer.slice(4, 4 + msgLen);
      this.readBuffer = this.readBuffer.slice(4 + msgLen);

      let response: SocketResponse;
      try {
        response = parseSocketResponse(msgpack.decode(msgData));
      } catch {
        if (this.config.debug)
          console.debug("[localtable] msgpack decode error");
        continue;
      }

      if (response.id && this.pendingRequests.has(response.id)) {
        const cb = this.pendingRequests.get(response.id)!;
        this.pendingRequests.delete(response.id);

        if (response.status === 200) {
          cb(response.body);
        } else {
          cb(null, getErrorMessage(response.body));
        }
      }
    }
  }

  private failAllPending(reason: string): void {
    for (const [id, cb] of this.pendingRequests) {
      this.pendingRequests.delete(id);
      cb(null, reason);
    }
  }

  // ---- HTTP fallback -----------------------------------------------------

  private async requestViaHttp(
    method: string,
    path: string,
    body?: unknown,
    extraHeaders?: Record<string, string>,
  ): Promise<unknown> {
    const url = `${this.config.httpUrl}${path}`;

    const httpHeaders: Record<string, string> = {
      "Content-Type": "application/json",
    };
    if (this.config.apiKey) {
      httpHeaders.Authorization = `Bearer ${this.config.apiKey}`;
    }
    if (extraHeaders) {
      Object.assign(httpHeaders, extraHeaders);
    }

    const init: RequestInit = {
      method,
      headers: httpHeaders,
      signal: AbortSignal.timeout(this.config.timeout),
    };

    if (body !== undefined && method !== "GET" && method !== "DELETE") {
      init.body = JSON.stringify(body);
    }

    const res = await fetch(url, init);
    if (!res.ok) {
      const text = await res.text().catch(() => "");
      throw new Error(`HTTP ${res.status}: ${text}`);
    }
    return res.json();
  }

  // -------------------------------------------------------------------------
  // Helpers
  // -------------------------------------------------------------------------

  private genRequestId(): string {
    return `req_${++this.requestIdCounter}`;
  }

  /**
   * Default socket path — matches Rust daemon's `dirs::cache_dir()`:
   *   macOS:  ~/Library/Caches/localtable/localtable.sock
   *   Linux:  ~/.cache/localtable/localtable.sock
   */
  static defaultSocketPath(): string {
    if (process.platform === "darwin") {
      return join(
        homedir(),
        "Library",
        "Caches",
        "localtable",
        "localtable.sock",
      );
    }
    return join(homedir(), ".cache", "localtable", "localtable.sock");
  }
}

// ---------------------------------------------------------------------------
// Wire-format normalization helper
// ---------------------------------------------------------------------------

/**
 * The daemon may serialize records as [id, fields, createdTime] arrays (from
 * the MessagePack path) or as {id, fields, createdTime} objects (from the HTTP
 * path). Always normalize to the object form so callers get a consistent shape.
 */
function normalizeRecord(rec: unknown): AirtableRecord {
  if (Array.isArray(rec)) {
    return {
      id: String(rec[0] ?? ""),
      fields: toRecordFields(rec[1]),
      createdTime: String(rec[2] ?? ""),
    };
  }
  if (isAirtableRecord(rec)) {
    return rec;
  }
  return {
    id: "",
    fields: {},
    createdTime: "",
  };
}

function getRecordsResponse(value: unknown): RecordsResponse {
  if (isObject(value)) {
    return value;
  }
  return {};
}

function parseHealthResponse(value: unknown): HealthResponse {
  if (!isObject(value)) {
    throw new Error("Invalid health response");
  }
  return {
    status: typeof value.status === "string" ? value.status : "unknown",
    version: typeof value.version === "string" ? value.version : "",
  };
}

function parseSchemaResponse(value: unknown): SchemaResponse {
  if (!isObject(value)) {
    return { tables: [] };
  }
  return {
    tables: Array.isArray(value.tables) ? value.tables : [],
  };
}

function parseObjectResponse(value: unknown): Record<string, unknown> {
  if (!isObject(value)) {
    throw new Error("Invalid object response");
  }
  return value;
}

function parseSearchResponse(value: unknown): SearchResponse {
  if (isObject(value)) {
    return value;
  }
  return {};
}

function parseCacheStats(value: unknown): CacheStats {
  if (!isObject(value) || !isObject(value.l1) || !isObject(value.l2)) {
    throw new Error("Invalid cache stats response");
  }
  return {
    l1: parseTierStats(value.l1),
    l2: parseTierStats(value.l2),
    hit_rate: toNumber(value.hit_rate),
    total_requests: toNumber(value.total_requests),
  };
}

function parseTierStats(value: Record<string, unknown>): CacheStats["l1"] {
  return {
    hits: toNumber(value.hits),
    misses: toNumber(value.misses),
    size_bytes: toNumber(value.size_bytes),
    capacity_bytes: toNumber(value.capacity_bytes),
    entries: toNumber(value.entries),
  };
}

function parseSocketResponse(value: unknown): SocketResponse {
  if (isObject(value)) {
    return value;
  }
  throw new Error("Invalid socket response");
}

function getErrorMessage(value: unknown): string {
  if (isErrorBody(value) && typeof value.error === "string") {
    return value.error;
  }
  return "Request failed";
}

function toRecordFields(value: unknown): Record<string, unknown> {
  return isObject(value) ? value : {};
}

function isAirtableRecord(value: unknown): value is AirtableRecord {
  return (
    isObject(value) &&
    typeof value.id === "string" &&
    isObject(value.fields) &&
    typeof value.createdTime === "string"
  );
}

function isErrorBody(value: unknown): value is ErrorBody {
  return isObject(value);
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function toNumber(value: unknown): number {
  return typeof value === "number" ? value : 0;
}

export default Localtable;
