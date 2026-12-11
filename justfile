# localtable — Airtable API cache daemon
# https://github.com/oleksiiluchnikov/localtable

app_name := "localtable"
bin_path := "target/release/" + app_name
install_dir := env("HOME") / ".local/bin"
install_path := env("HOME") / ".local/bin" / app_name

# Default: list available recipes
default:
    @just --list

# Check code (fast type-check, no build)
check:
    cargo check --workspace --all-targets

# Run clippy lints
lint:
    cargo clippy --workspace --all-targets -- -D warnings

# Format code
fmt:
    cargo fmt --all

# Run all tests
test:
    cargo test --workspace

# Run the live cached-read benchmark harness
perf-live-cached-reads:
    cargo run --release --bin live_cached_read_bench --

# Build release binary
build:
    @echo "Building {{app_name}} for release..."
    cargo build --release
    @echo "Built: {{bin_path}}"

# Build optional macOS menu bar companion
menubar-build:
    swift build --package-path apps/localtable-menubar

# Run optional macOS menu bar companion
menubar:
    swift run --package-path apps/localtable-menubar

# Build and install to ~/.local/bin
install: build
    @echo "Installing {{app_name}} to {{install_path}}..."
    @mkdir -p {{install_dir}}
    @cp -f {{bin_path}} {{install_path}}
    @echo "Installed!"

service_label := "dev.localtable.daemon"

# Restart the LaunchAgent daemon with the new binary
restart-service: install
    @echo "Restarting {{service_label}}..."
    -launchctl stop {{service_label}}
    @sleep 1
    launchctl start {{service_label}}
    @sleep 1
    @curl -sf http://127.0.0.1:8899/_local/health && echo " ✓ Daemon healthy" || echo " ✗ Daemon not responding"

# Uninstall LaunchAgent (delegates to binary for full cleanup)
uninstall-service:
    {{install_path}} uninstall

# Start the daemon (foreground)
run:
    cargo run -- daemon

# Start HTTP server only (dev mode)
dev:
    cargo run -- serve --port 8899

# Check daemon status
status:
    {{install_path}} status

# Stop running daemon
stop:
    {{install_path}} stop

# Clear all cache
clear:
    {{install_path}} clear

# View daemon logs
logs:
    {{install_path}} logs --follow

# Full QA: format, lint, test
qa: fmt lint test
    @echo "All checks passed ✓"

# Generate the CLI reference
docs:
    @chmod +x scripts/generate-docs.sh
    @bash scripts/generate-docs.sh

# Build, install, restart daemon
deploy: restart-service docs
    @echo "Deployed and running ✓"

# Clean build artifacts
clean:
    @echo "Cleaning build directory..."
    @rm -rf target
    @echo "Cleaned."

# Full pipeline: QA + deploy
ship: qa deploy
    @echo "Shipped! 🚀"
