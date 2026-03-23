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
    cargo check

# Run clippy lints
lint:
    cargo clippy -- -D warnings

# Format code
fmt:
    cargo fmt

# Run all tests
test:
    cargo test

# Build release binary
build:
    @echo "Building {{app_name}} for release..."
    cargo build --release
    @echo "Built: {{bin_path}}"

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

# Regenerate skill reference docs
update-skill-docs:
    @chmod +x scripts/update-skill-docs.sh
    @bash scripts/update-skill-docs.sh

# Build, install, restart daemon
deploy: restart-service update-skill-docs
    @echo "Deployed and running ✓"

# Clean build artifacts
clean:
    @echo "Cleaning build directory..."
    @rm -rf target
    @echo "Cleaned."

# Full pipeline: QA + deploy
ship: qa deploy
    @echo "Shipped! 🚀"
