# Release Checklist

Use this checklist before promoting `localtable` to a wider public audience.

## Repository State

- [ ] `README.md` matches the real CLI and current platform support
- [ ] `docs/cli-reference.md` is freshly generated
- [ ] `docs/http-api-reference.md` is freshly generated
- [ ] `API.md`, `ARCHITECTURE.md`, `CONTRIBUTING.md`, and `LICENSE` exist and are current
- [ ] no secrets, local config, logs, or junk files are tracked by git

## Validation

- [ ] `cargo fmt`
- [ ] `cargo check`
- [ ] `cargo clippy -- -D warnings`
- [ ] `cargo test`
- [ ] `cd clients/typescript && npm run build`

## Public Packaging

- [ ] GitHub repository is public and reachable
- [ ] release notes are written for the version being published
- [ ] release binaries exist if the README claims download-based installation
- [ ] package-manager instructions exist only if they are real and maintained

## Messaging

- [ ] source-build-first status is explicit if no public package channel exists
- [ ] platform support is stated precisely
- [ ] API key persistence during `install` is documented
- [ ] first-time users can make one successful request from the README alone

## Nice-To-Have Before Wider Promotion

- [ ] GitHub Actions CI is green
- [ ] example consumer integration is documented
- [ ] npm publishing story is documented if the TypeScript client becomes public
