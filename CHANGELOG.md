# Changelog

## [Unreleased]

### Changed

- Extracted a provider-neutral cache crate (`localtable-core`) and explicit
  filesystem, Airtable, HTTP, and Unix socket adapters.
- Focused `localtable` on direct Airtable API access.
- Switched HTTP client TLS to pure-Rust `rustls` so builds do not require system
  OpenSSL development headers.
- Simplified schema annotations and rejected runtime paths in TOML configuration.
- Removed compatibility aliases, organization-specific defaults, and the sibling
  logging dependency.
- Renamed cache tiers to `memory` and `storage`, and background refresh to
  `refresh_ahead`.
- Changed file-cache layout; old cache files are not loaded or migrated.
- TypeScript clients select a transport explicitly and no longer replay failures
  over a second transport.
- Clients use named record objects rather than normalizing old array encodings.
- Logging uses `tracing` and `RUST_LOG`; CLI reference generation writes only
  inside the repository (`docs/cli-reference.md`).
- Storage writes finish before returning, and table invalidation respects
  complete table IDs.
