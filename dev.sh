#!/bin/bash
# HSLREG Development Runner
# Auto-generates JWT secret and runs with cargo watch (or without if HSLREG_WATCH=false)

set -e

# Generate random JWT secret if not set
export HSLREG_JWT_SECRET="${HSLREG_JWT_SECRET:-$(openssl rand -hex 32)}"
export HSLREG_ADMIN_PASS="${HSLREG_ADMIN_PASS:-admin123}"
export HSLREG_ADMIN_USER="${HSLREG_ADMIN_USER:-admin}"
export HSLREG_DATA_DIR="${HSLREG_DATA_DIR:-./data}"
export HSLREG_BIND="${HSLREG_BIND:-0.0.0.0:8080}"
export HSLREG_MAX_BODY_SIZE="${HSLREG_MAX_BODY_SIZE:-0}"  # 0 = unlimited (for large Docker layers)
export RUST_LOG="${RUST_LOG:-info,hslreg=debug}"

# Watch mode: set HSLREG_WATCH=false to disable hot reload (useful for testing uploads)
WATCH_MODE="${HSLREG_WATCH:-true}"

# Create data directory
mkdir -p "$HSLREG_DATA_DIR"

echo "=== HSLREG Development Mode ==="
echo "Bind:       $HSLREG_BIND"
echo "Data:       $HSLREG_DATA_DIR"
echo "Admin:      $HSLREG_ADMIN_USER"
echo "Max Body:   $HSLREG_MAX_BODY_SIZE bytes ($([ "$HSLREG_MAX_BODY_SIZE" = "0" ] && echo "unlimited" || echo "$(($HSLREG_MAX_BODY_SIZE / 1024 / 1024 / 1024))GB"))"
echo "Watch:      $WATCH_MODE"
echo "JWT Secret: ${HSLREG_JWT_SECRET:0:8}... (auto-generated)"
echo "==============================="
echo ""

# Run with or without cargo watch
if [ "$WATCH_MODE" = "true" ]; then
    # Run with cargo watch, but ignore data directory to prevent restarts during uploads
    # Also ignore target/ and .git/ for performance
    cargo watch --ignore "$HSLREG_DATA_DIR/**" --ignore "target/**" --ignore ".git/**" -x run
else
    # Run without watch (stable for testing uploads)
    cargo run
fi
