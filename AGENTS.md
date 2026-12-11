# Development guidelines

- This is an experimental product. Change APIs, configuration and cache formats
  directly; do not add compatibility aliases, migration layers or deprecation paths.
- Use established domain terms: cache, entry, key, TTL, LRU, storage, record,
  table, field, request, response and annotations. Use one name per concept;
  avoid invented synonyms and redundant wrappers. Keep provider vocabulary in
  its adapter.
- Keep `crates/core` independent of providers, transports, filesystem paths and
  application configuration. Add an interface only for a boundary in use.
- Compose adapters in `src/application`. Do not build a general plugin framework
  or a generic database API for hypothetical providers.
- Keep personal names, organization identifiers, consumer apps and local tooling
  paths out of defaults. Require integration-specific values explicitly.
- Specify only behavior needed by current callers; do not promise future
  providers, stable contracts or hypothetical features. Test behavior changes.
- Run `cargo test --workspace` and
  `cargo clippy --workspace --all-targets -- -D warnings`.
