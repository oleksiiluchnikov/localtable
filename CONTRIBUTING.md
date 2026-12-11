# Contributing

This is an experimental product; there is no backward-compatibility policy.
Prefer established domain terms and the smallest implementation needed now.
See [AGENTS.md](AGENTS.md) and [Architecture](ARCHITECTURE.md) for boundaries.

## Checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd clients/typescript && npm ci && npm test
```

Run the core alone with `cargo test -p localtable-core`. Its tests do not need
a filesystem, credentials, or network services.

Keep the clients and docs consistent with breaking changes. Do not keep aliases
or old cache formats. `just docs` generates a CLI reference in this repository.

Build the optional macOS companion with
`swift build --package-path apps/localtable-menubar` when changing it.
