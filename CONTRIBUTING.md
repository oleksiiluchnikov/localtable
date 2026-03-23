# Contributing

Thanks for contributing to `localtable`.

## Development Setup

```bash
cargo build
cd clients/typescript && npm install && cd ../..
```

If you want to use the local binary for docs generation or manual testing:

```bash
cargo build --release
mkdir -p "$HOME/.local/bin"
cp target/release/localtable "$HOME/.local/bin/localtable"
```

## Common Commands

```bash
just fmt
just lint
just test
just qa
just update-skill-docs
```

## Public Surface Changes

If you change the CLI or HTTP API:

1. update the implementation
2. regenerate the public references with `just update-skill-docs`
3. make sure `README.md`, `API.md`, and `ARCHITECTURE.md` still describe the current behavior

## Coding Guidelines

- keep public boundaries explicit and typed
- prefer transport-thin route handlers over business logic in adapters
- keep implementation details behind focused modules
- add or update tests for behavior changes

## Before Opening A PR

Run:

```bash
just qa
```

If you changed the TypeScript client, also run:

```bash
cd clients/typescript
npm run build
```

## Commit Style

Conventional Commits are preferred.
