# Live Benchmark Loop

`localtable` includes a live benchmark harness for cached record reads.

The goal is not to guess at optimizations. The goal is to keep one loop intact:

1. prepare the runtime under test
2. run the same live benchmark
3. rank the slowest targets
4. inspect the measured path
5. make the smallest matching fix
6. rerun the hot subset
7. rerun the broader surface

## First harness

The initial harness targets cached `/v0/{base}/{table}` reads over both public transports:

- HTTP
- Unix socket

It keeps the target set small and comparable:

- full dataset
- projected fields
- projected fields with sort
- projected fields with sort and `maxRecords`

Those variants are seeded with cache entries that already match the query semantics, so the measured path is the cached read itself rather than setup work.

## Commands

List the stable base target ids:

```bash
cargo run --release --bin live_cached_read_bench -- --list
```

Run the full serial benchmark surface:

```bash
just perf-live-cached-reads
```

Rerun only the current hot subset:

```bash
cargo run --release --bin live_cached_read_bench -- \
  --targets http:records:fields-sort,unix:records:fields-sort
```

Add concurrency as extra measured dimension:

```bash
cargo run --release --bin live_cached_read_bench -- \
  --targets http:records:fields-sort,unix:records:fields-sort \
  --concurrency 1,8,32
```

Emit JSON for comparisons or scripting:

```bash
cargo run --release --bin live_cached_read_bench -- --json
```

Emit JSON for concurrent sweeps too:

```bash
cargo run --release --bin live_cached_read_bench -- \
  --json \
  --targets http:records:fields-sort,unix:records:fields-sort \
  --concurrency 1,8,32
```

## Output contract

The harness returns ranked summaries per measured scenario:

- average ms
- median ms
- min ms
- max ms
- ops/sec
- returned record count
- encoded response size
- operations per run

Base target ids stay stable for selection, for example:

- `http:records:default`
- `unix:records:fields-sort`

When `--concurrency` is used, measured scenario ids expand with `:cN`, for example:

- `http:records:default:c1`
- `http:records:default:c8`
- `unix:records:fields-sort:c32`

`ops/sec` is computed per operation, not per batch, so concurrent runs stay comparable.

Sort order is slowest first so the next issue is explicit.

## Structure

The harness is split to match the live-benchmark workflow:

- `src/testing/live_runtime.rs`
  prepares and tears down the in-process daemon runtime, reuses one Unix socket for serial runs, and can open isolated Unix connections for concurrent sweeps
- `src/testing/live_bench.rs`
  runs warmups, measured loops, and summary ranking
- `src/bin/live_cached_read_bench.rs`
  defines the cached-read target set, expands concurrency scenarios, and prints the report

That separation keeps runtime prep, target definition, execution, and summary logic independently evolvable.
