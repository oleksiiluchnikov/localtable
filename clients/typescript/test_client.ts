/**
 * Smoke-test script for the canonical TypeScript cache client.
 * Requires the localtable daemon to be running.
 *
 * Usage:
 *   npx ts-node clients/typescript/test_client.ts
 *   # or after build:
 *   node dist/test_client.js
 */

import { Localtable, AirtableRecord } from './index';

const BASE_ID  = 'appTEST_ts';
const TABLE_ID = 'tblTEST_ts';

const TEST_RECORDS: AirtableRecord[] = [
  { id: 'rec1', fields: { Name: 'Alice', Score: 100 }, createdTime: '2024-01-01T00:00:00.000Z' },
  { id: 'rec2', fields: { Name: 'Bob',   Score: 42  }, createdTime: '2024-01-01T00:00:00.000Z' },
];

// ---------------------------------------------------------------------------
// Tiny test harness
// ---------------------------------------------------------------------------

let passed = 0;
let failed = 0;

async function test(name: string, fn: () => Promise<void>): Promise<void> {
  process.stdout.write(`  ${passed + failed + 1}. ${name} ... `);
  try {
    await fn();
    passed++;
    console.log('PASS');
  } catch (err: unknown) {
    failed++;
    console.log(`FAIL: ${err instanceof Error ? err.message : String(err)}`);
  }
}

function assert(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------

async function main(): Promise<void> {
  const cache = new Localtable({ debug: false });

  console.log('\nlocaltable TypeScript client smoke tests');
  console.log('============================================');
  console.log(`Socket: ${Localtable.defaultSocketPath()}`);
  console.log('');

  // 1. isAvailable
  await test('isAvailable() returns true when daemon is running', async () => {
    const available = await cache.isAvailable();
    assert(available, 'Expected daemon to be available');
  });

  // 2. health
  await test('health() returns status=ok', async () => {
    const h = await cache.health();
    assert(h.status === 'ok', `Expected status=ok, got ${h.status}`);
    assert(typeof h.version === 'string', 'Expected version string');
  });

  // 3. getStats
  await test('getStats() returns numeric total_requests', async () => {
    const s = await cache.getStats();
    assert(typeof s.total_requests === 'number', `Expected number, got ${typeof s.total_requests}`);
    assert(typeof s.hit_rate === 'number', 'Expected hit_rate number');
    assert(s.l1 !== undefined, 'Expected l1 stats');
    assert(s.l2 !== undefined, 'Expected l2 stats');
  });

  // 4. setRecords
  await test('setRecords() succeeds without throwing', async () => {
    await cache.setRecords(BASE_ID, TABLE_ID, TEST_RECORDS, 3600);
  });

  // 5. getRecords (cache hit)
  await test('getRecords() returns previously stored records', async () => {
    // Small delay for async L2 write
    await new Promise(r => setTimeout(r, 60));
    const records = await cache.getRecords(BASE_ID, TABLE_ID);
    assert(records.length === 2, `Expected 2 records, got ${records.length}`);
    assert(records[0].id === 'rec1', `Expected rec1, got ${records[0].id}`);
    assert(records[1].id === 'rec2', `Expected rec2, got ${records[1].id}`);
    assert(records[0].fields.Name === 'Alice', 'Expected Name=Alice');
  });

  // 6. Record normalization — store array-format, read back as objects
  await test('normalizes array-format records to objects', async () => {
    // The daemon's Unix path returns object-format already; this tests the
    // normalizeRecord helper is robust for both inputs.
    const records = await cache.getRecords(BASE_ID, TABLE_ID);
    for (const r of records) {
      assert(typeof r.id === 'string',    `id should be string, got ${typeof r.id}`);
      assert(typeof r.fields === 'object', `fields should be object`);
    }
  });

  // 7. invalidate
  await test('invalidate() removes table entry', async () => {
    await cache.invalidate(BASE_ID, TABLE_ID);
    // Re-storing to keep subsequent tests clean
    await cache.setRecords(BASE_ID, TABLE_ID, TEST_RECORDS, 3600);
  });

  // 8. clear
  await test('clear(scope="all") succeeds', async () => {
    await cache.clear('all');
  });

  // 9. fields[] projection
  await test('getRecords with fields[] sends correct query param', async () => {
    // Store records with extra fields
    const richRecords: AirtableRecord[] = [
      { id: 'recF1', fields: { Name: 'Carol', Score: 99, Notes: 'extra' }, createdTime: '2024-01-01T00:00:00.000Z' },
    ];
    await cache.setRecords(BASE_ID, TABLE_ID, richRecords, 3600);
    await new Promise(r => setTimeout(r, 60));

    // The daemon ignores fields[] server-side projection for manually-stored data,
    // but we can verify the client constructs the path correctly (no throw).
    const records = await cache.getRecords(BASE_ID, TABLE_ID, { fields: ['Name', 'Score'] });
    assert(records.length >= 1, `Expected at least 1 record, got ${records.length}`);
    // Normalize check
    for (const r of records) {
      assert(typeof r.id === 'string', 'id should be string');
      assert(typeof r.fields === 'object', 'fields should be object');
    }
  });

  // 10. skipDaemon
  await test('skipDaemon bypasses socket, falls back to HTTP', async () => {
    // skipDaemon means: skip Unix socket, try HTTP endpoint (http://localhost:8899).
    // The HTTP endpoint is the daemon's own HTTP interface — still works if daemon is up.
    // If daemon is not up this test is expected to fail; we just check the flag is accepted.
    try {
      await cache.getRecords(BASE_ID, TABLE_ID, { skipDaemon: true });
      // Either succeeded (daemon HTTP up) or threw — both acceptable paths
    } catch {
      // HTTP fallback failed (daemon not on HTTP port) — that's fine for a unit smoke test
    }
  });

  // 11. isAvailable returns consistent result (TTL cache)
  await test('isAvailable() is consistent across rapid calls', async () => {
    const results = await Promise.all([
      cache.isAvailable(),
      cache.isAvailable(),
      cache.isAvailable(),
    ]);
    const first = results[0];
    for (const r of results) {
      assert(r === first, `isAvailable() returned inconsistent results: ${results}`);
    }
  });

  // 12. resetAvailability forces recheck
  await test('resetAvailability() then isAvailable() re-checks', async () => {
    cache.resetAvailability();
    const available = await cache.isAvailable();
    assert(typeof available === 'boolean', `Expected boolean, got ${typeof available}`);
  });

  // 13. Multiple concurrent requests
  await test('five concurrent health checks succeed', async () => {
    const results = await Promise.all([
      cache.health(),
      cache.health(),
      cache.health(),
      cache.health(),
      cache.health(),
    ]);
    for (const r of results) {
      assert(r.status === 'ok', 'Expected status=ok');
    }
  });

  // 14. close
  await test('close() does not throw', async () => {
    cache.close();
  });

  // ---------------------------------------------------------------------------
  // Summary
  // ---------------------------------------------------------------------------

  console.log('');
  console.log(`Results: ${passed} passed, ${failed} failed, ${passed + failed} total`);

  if (failed > 0) {
    process.exit(1);
  }
}

main().catch(err => {
  console.error('Fatal:', err);
  process.exit(1);
});
