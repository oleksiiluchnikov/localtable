import assert from "node:assert/strict";
import { createServer } from "node:http";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { Localtable } from "./index";

async function fixture() {
  let body: unknown = {};
  const requests: { path: string; refresh?: string }[] = [];
  const server = createServer((request, response) => {
    requests.push({
      path: request.url ?? "",
      refresh: request.headers["x-localtable-cache-control"] as string | undefined,
    });
    response.setHeader("Content-Type", "application/json");
    response.end(JSON.stringify(body));
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert(address && typeof address !== "string");
  return {
    url: `http://127.0.0.1:${address.port}`,
    requests,
    respond(value: unknown) { body = value; },
    async close() {
      server.closeAllConnections();
      await new Promise<void>((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
    },
  };
}

test("HTTP transport uses current record and statistics shapes", async () => {
  const server = await fixture();
  const client = new Localtable({ transport: "http", httpUrl: server.url });
  try {
    const record = { id: "record", fields: { Name: "Example" }, createdTime: "2026-01-01" };
    server.respond({ records: [record] });
    assert.deepEqual(await client.getRecords("base", "table", { forceRefresh: true, fields: ["Name"] }), [record]);
    assert.equal(server.requests[0].refresh, "refresh");
    assert.equal(new URL(server.requests[0].path, server.url).searchParams.get("fields[]"), "Name");

    server.respond({ records: [["record", {}, "2026-01-01"]] });
    await assert.rejects(client.getRecords("base", "table"), /Invalid record response/);

    const tier = { hits: 1, misses: 0, entries: 1, size_bytes: 10, capacity_bytes: 100 };
    server.respond({ memory: tier, storage: tier, hit_rate: 1, total_requests: 2 });
    assert.equal((await client.getStats()).memory.hits, 1);
    server.respond({ l1: tier, l2: tier, hit_rate: 1, total_requests: 2 });
    await assert.rejects(client.getStats(), /Invalid cache stats response/);
  } finally {
    client.close();
    await server.close();
  }
});

test("Unix transport errors are not replayed over HTTP", async () => {
  const server = await fixture();
  const directory = await mkdtemp(join(tmpdir(), "localtable-client-"));
  const client = new Localtable({
    transport: "unix",
    socketPath: join(directory, "missing.sock"),
    httpUrl: server.url,
    timeout: 100,
  });
  try {
    await assert.rejects(client.setRecords("base", "table", []));
    assert.equal(server.requests.length, 0);
  } finally {
    client.close();
    await server.close();
    await rm(directory, { recursive: true });
  }
});
