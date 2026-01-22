# HSLREG - Hyper Secure Lightspeed Registry
# Multi-stage build for minimal image

# Stage 1: Build
FROM rust:1.92-alpine AS builder

# Install musl-dev and gcc for static linking
RUN apk add --no-cache musl-dev gcc

# Add musl target for static binary
RUN rustup target add x86_64-unknown-linux-musl

WORKDIR /app

# Copy manifests first (for layer caching)
COPY Cargo.toml Cargo.lock ./

# Create dummy main.rs for dependency caching
RUN mkdir src && echo "fn main() {}" > src/main.rs

# Build dependencies only (cached layer) - static musl build
RUN cargo build --release --target x86_64-unknown-linux-musl && rm -rf src

# Copy actual source code
COPY src ./src

# Build the real binary - static musl build
RUN touch src/main.rs && cargo build --release --target x86_64-unknown-linux-musl

# Remove source code after build (security: don't leak source in image layers)
RUN rm -rf src/ Cargo.toml Cargo.lock

# Stage 2: Runtime
FROM scratch

# Copy static binary from builder (musl target)
# Only the binary, no source code, no build artifacts
COPY --from=builder /app/target/x86_64-unknown-linux-musl/release/hslreg /hslreg

# Expose port
EXPOSE 5000

# Create volume mount points
VOLUME ["/data"]

# Run as non-root (scratch has no users, binary must not require root)
ENTRYPOINT ["/hslreg"]
