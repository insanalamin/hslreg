# HSLREG - Hyper Secure Lightspeed Registry

Minimal Docker-compatible container registry. Single binary, SQLite metadata, filesystem blobs.

## Current Status: ✅ PRODUCTION-READY

**Version:** `0.1.12`

**Working Features:**
- ✅ `docker login` - JWT authentication (works on Mac, Linux, WSL2)
- ✅ `docker push` - Blob + manifest upload (chunked + monolithic, streaming)
- ✅ `docker pull` - Blob + manifest download (digest verification)
- ✅ Kubernetes compatible - Standard V2 API with `imagePullSecret`
- ✅ Multi-tenancy - `namespace/repo` structure
- ✅ Layer deduplication - Content-addressable storage
- ✅ Garbage collection - Automatic cleanup of unreferenced blobs
- ✅ Persistent storage - Kubernetes PVC support

## Quick Start

```bash
# Dev mode (auto-generates JWT secret)
./dev.sh

# Test
docker login localhost:8080 -u admin -p admin123
docker tag alpine localhost:8080/test/myapp:v1
docker push localhost:8080/test/myapp:v1
docker pull localhost:8080/test/myapp:v1
```

## Stack

```bash
cargo add axum tokio --features full
cargo add sqlx --features runtime-tokio,sqlite
cargo add tokio-cron-scheduler
cargo add serde --features derive
cargo add serde_json
cargo add sha2 hex uuid --features uuid/v4
cargo add jsonwebtoken bcrypt
cargo add tracing tracing-subscriber
cargo add anyhow thiserror
cargo add tower-http --features normalize-path
cargo add tokio-util
```

## Architecture

```
Cloudflare (TLS) → HSLREG (HTTP:8080)
                        │
        ┌───────────────┼───────────────┐
        ▼               ▼               ▼
    /v2/*           /admin/*        GC Daemon
   (Registry)      (Management)     (cron)
        │               │               │
        └───────┬───────┘               │
                ▼                       ▼
        ┌───────────────┐       ┌───────────────┐
        │    SQLite     │       │  Blob Store   │
        │  (metadata)   │       │ (filesystem)  │
        └───────────────┘       └───────────────┘
```

## Filesystem Layout

```
/data
├── hslreg.db              # SQLite database
└── blobs/
    ├── sha256/
    │   └── ab/            # First 2 chars of digest
    │       └── abcd1234...# Full digest filename
    └── uploads/           # Temporary chunked uploads
        └── {uuid}         # Upload session files
```

## SQLite Schema

```sql
-- Users & Auth
CREATE TABLE users (
    id INTEGER PRIMARY KEY,
    username TEXT UNIQUE NOT NULL,
    password_hash TEXT NOT NULL,
    is_admin INTEGER DEFAULT 0,
    created_at TEXT DEFAULT CURRENT_TIMESTAMP
);

-- Namespaces (multi-tenancy)
CREATE TABLE namespaces (
    id INTEGER PRIMARY KEY,
    name TEXT UNIQUE NOT NULL,           -- e.g., "insanalamin"
    owner_id INTEGER REFERENCES users(id),
    created_at TEXT DEFAULT CURRENT_TIMESTAMP
);

-- Repositories
CREATE TABLE repositories (
    id INTEGER PRIMARY KEY,
    namespace_id INTEGER REFERENCES namespaces(id),
    name TEXT NOT NULL,                   -- e.g., "blog"
    created_at TEXT DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(namespace_id, name)
);

-- Blobs (layers)
CREATE TABLE blobs (
    digest TEXT PRIMARY KEY,              -- sha256:abc123...
    size INTEGER NOT NULL,
    ref_count INTEGER DEFAULT 1,          -- for GC
    created_at TEXT DEFAULT CURRENT_TIMESTAMP
);

-- Manifests
CREATE TABLE manifests (
    id INTEGER PRIMARY KEY,
    repo_id INTEGER REFERENCES repositories(id),
    digest TEXT NOT NULL,                 -- sha256:...
    media_type TEXT NOT NULL,
    content TEXT NOT NULL,                -- JSON manifest
    created_at TEXT DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(repo_id, digest)
);

-- Tags
CREATE TABLE tags (
    id INTEGER PRIMARY KEY,
    repo_id INTEGER REFERENCES repositories(id),
    name TEXT NOT NULL,                   -- e.g., "latest", "v1.0"
    manifest_id INTEGER REFERENCES manifests(id),
    UNIQUE(repo_id, name)
);

-- Upload sessions (chunked uploads)
CREATE TABLE uploads (
    uuid TEXT PRIMARY KEY,
    repo_id INTEGER REFERENCES repositories(id),
    state TEXT DEFAULT 'uploading',       -- uploading, committed, cancelled
    created_at TEXT DEFAULT CURRENT_TIMESTAMP
);
```

## API Endpoints

### Docker Registry V2 API

```
# Base check (triggers auth flow)
GET  /v2/                                    → 401 + WWW-Authenticate header

# Auth (token-based for docker login)
GET  /v2/token?service=...&scope=...         → JWT token

# Blobs
HEAD /v2/{name}/blobs/{digest}               → ✅ Check blob exists
GET  /v2/{name}/blobs/{digest}               → ✅ Download blob (streaming)
POST /v2/{name}/blobs/uploads/               → ✅ Start upload → 202 + Location
GET  /v2/{name}/blobs/uploads/{uuid}         → ✅ Check upload status
PATCH /v2/{name}/blobs/uploads/{uuid}        → ✅ Chunk upload (streaming)
PUT  /v2/{name}/blobs/uploads/{uuid}?digest= → ✅ Complete upload (streaming)
DELETE /v2/{name}/blobs/{digest}             → ✅ Delete blob (decrements ref_count)

# Manifests
GET  /v2/{name}/manifests/{reference}        → ✅ Get manifest (tag or digest, auto-digest fix)
PUT  /v2/{name}/manifests/{reference}        → ✅ Push manifest (validates blobs, increments ref_count)
DELETE /v2/{name}/manifests/{reference}      → ✅ Delete manifest/tag (decrements blob ref_count)

# Catalog
GET  /v2/_catalog                            → ✅ List all repositories (paginated)
GET  /v2/{name}/tags/list                    → ✅ List tags for repository (paginated)
```

**Note**: `{name}` = `namespace/repo` (e.g., `insanalamin/blog`)

### Admin API

```
# Users
POST   /admin/users                          → ✅ Create user
GET    /admin/users                          → ✅ List users
DELETE /admin/users/{username}               → ✅ Delete user

# Namespaces
POST   /admin/namespaces                     → ✅ Create namespace
GET    /admin/namespaces                     → ✅ List namespaces
DELETE /admin/namespaces/{name}              → ✅ Delete namespace (cascades to repos)

# GC
POST   /admin/gc/trigger                     → ✅ Trigger manual GC
GET    /admin/gc/status                      → ✅ Get GC statistics

# Health & Version
GET    /health                               → ✅ Health check (database connectivity)
GET    /version                              → ✅ Version info (deployment verification)
```

## Config

Environment variables:

```bash
HSLREG_BIND=0.0.0.0:8080        # Listen address
HSLREG_DATA_DIR=./data          # Data directory
HSLREG_JWT_SECRET=your-secret   # JWT signing key (REQUIRED, min 32 chars)
HSLREG_GC_CRON="0 0 * * * *"    # GC schedule (every hour)
HSLREG_ADMIN_USER=admin         # Initial admin username
HSLREG_ADMIN_PASS=admin123      # Initial admin password (REQUIRED, CHANGE THIS!)
HSLREG_MAX_BODY_SIZE=0          # Max request body size in bytes (0 = unlimited, default)
HSLREG_PUBLIC_URL=https://cr.example.com  # Public URL for WWW-Authenticate realm (optional)
```

**HSLREG_PUBLIC_URL:**
- **Optional**: If not set, registry derives from `Host` header + `X-Forwarded-Proto`
- **Recommended for production**: Set to your public domain (e.g., `https://cr.mecha.id`)
- **Purpose**: Ensures `WWW-Authenticate` headers use absolute HTTPS URLs (required by Docker Registry V2 spec)
- **Example**: `export HSLREG_PUBLIC_URL=https://registry.example.com`

**Max Body Size Examples:**
- `HSLREG_MAX_BODY_SIZE=0` - Unlimited (default, recommended for Docker registries)
- `HSLREG_MAX_BODY_SIZE=10737418240` - 10GB limit
- `HSLREG_MAX_BODY_SIZE=2147483648` - 2GB limit

**Note:** Axum defaults to 2MB. Set to `0` to disable limit for large Docker layers.

## Project Structure

```
src/
├── main.rs              # Entry point, server setup
├── config.rs            # Environment config
├── db.rs                # SQLite connection & migrations
├── auth/
│   ├── mod.rs           # Password hashing
│   ├── jwt.rs           # JWT encode/decode
│   └── middleware.rs    # Auth extraction
├── v2/
│   ├── mod.rs           # Router
│   ├── base.rs          # GET /v2/
│   ├── token.rs         # Token endpoint
│   ├── blobs.rs         # Blob operations (COMPLETE)
│   ├── manifests.rs     # Manifest operations
│   └── catalog.rs       # _catalog, tags/list
├── admin/
│   ├── mod.rs           # Router
│   ├── users.rs         # User management
│   ├── namespaces.rs    # Namespace management
│   └── gc.rs            # GC trigger/status
├── storage/
│   ├── mod.rs           # BlobStore struct
│   └── blob.rs          # Filesystem blob ops
├── security/
│   └── mod.rs           # OWASP guide (documentation)
├── lightspeed/
│   └── mod.rs           # Performance guide (documentation)
└── gc/
    └── mod.rs           # GC scheduler
```

---

# Implementation Status & TODO Guide

## ✅ COMPLETE - Core Functionality

### Phase 1: Core Infrastructure
- [x] Project setup (cargo init, dependencies)
- [x] Config parsing (`src/config.rs`)
- [x] SQLite migrations (`src/db.rs`)
- [x] Blob storage (`src/storage/blob.rs`)

### Phase 2: Authentication
- [x] Password hashing (bcrypt)
- [x] JWT generation/validation
- [x] Token endpoint with database validation
- [x] Auth extraction middleware

### Phase 3: Registry V2 API
- [x] GET /v2/ (401 with WWW-Authenticate, full HTTPS realm URL)
- [x] Token endpoint (database-backed auth, ISO8601 timestamps)
- [x] Blob HEAD (check exists)
- [x] Blob GET (streaming download)
- [x] Blob POST (start upload)
- [x] Blob GET upload status
- [x] Blob PATCH (chunked upload, streaming to disk)
- [x] Blob PUT (complete upload with digest verification, streaming)
- [x] Blob DELETE (decrements ref_count, GC-aware)
- [x] Manifest GET (by tag or digest, auto-digest correction)
- [x] Manifest PUT (store + tag creation, blob ref_count increment)
- [x] Manifest DELETE (tag/manifest deletion, blob ref_count decrement)
- [x] Catalog endpoint (list repositories, paginated)
- [x] Tags list endpoint (list tags, paginated)

### Phase 4: Admin & Management
- [x] User CRUD (create, list, delete)
- [x] Namespace CRUD (create, list, delete with cascade)
- [x] GC trigger (manual)
- [x] GC status (statistics)
- [x] Health check endpoint
- [x] Version endpoint

### Phase 5: Production Features
- [x] Persistent storage (Kubernetes PVC support)
- [x] Full HTTPS realm URLs (HSLREG_PUBLIC_URL)
- [x] Digest auto-correction (fixes stored vs calculated mismatches)
- [x] Streaming uploads (handles multi-GB layers)
- [x] Layer deduplication (content-addressable storage)
- [x] Reference counting (GC-aware blob management)

---

## ✅ ALL CORE FEATURES COMPLETE

All essential Docker Registry V2 API endpoints are implemented. The registry is production-ready for personal/team use.

### Future Enhancements (Optional)

#### UI/Web Interface
- [ ] Web UI for browsing repositories
- [ ] Image management dashboard
- [ ] User/namespace management interface
- [ ] GC monitoring and triggers

#### Advanced Features
- [ ] Repository visibility flags (public/private)
- [ ] RBAC (role-based access control)
- [ ] Webhook notifications
- [ ] Image scanning integration
- [ ] Metrics/observability endpoints

---

## Historical TODO (All Completed)

### ~~TODO 1: Blob DELETE~~ ✅ COMPLETE
**File**: `src/v2/blobs.rs`
**Endpoint**: `DELETE /v2/{namespace}/{repo}/blobs/{digest}`

**Instructions**:
1. Add route in `router()` function:
   ```rust
   .route("/{namespace}/{repo}/blobs/{digest}", delete(blob_delete))
   ```

2. Implement handler:
   ```rust
   async fn blob_delete(
       State(state): State<AppState>,
       Path(params): Path<BlobPath>,
   ) -> impl IntoResponse {
       let digest = format!("sha256:{}", params.digest.trim_start_matches("sha256:"));
       
       // 1. Check blob exists in DB
       // 2. Decrement ref_count
       // 3. If ref_count = 0, delete from filesystem using state.store.delete(&digest)
       // 4. Return 202 Accepted
   }
   ```

**Response**: `202 Accepted` with empty body

---

### ~~TODO 2: Manifest DELETE~~ ✅ COMPLETE
**File**: `src/v2/manifests.rs`
**Endpoint**: `DELETE /v2/{namespace}/{repo}/manifests/{reference}`

✅ **Implemented**: Deletes tags or manifests, decrements blob ref_count.

---

### ~~TODO 3: Catalog Endpoint~~ ✅ COMPLETE
**File**: `src/v2/catalog.rs`
**Endpoint**: `GET /v2/_catalog`

✅ **Implemented**: Lists all repositories with pagination support.

---

### ~~TODO 4: Tags List Endpoint~~ ✅ COMPLETE
**File**: `src/v2/catalog.rs`
**Endpoint**: `GET /v2/{namespace}/{repo}/tags/list`

✅ **Implemented**: Lists all tags for a repository with pagination support.

---

### ~~TODO 5: Admin Users API~~ ✅ COMPLETE
**File**: `src/admin/users.rs`
**Endpoints**: 
- `POST /admin/users` - Create user
- `GET /admin/users` - List users  
- `DELETE /admin/users/{username}` - Delete user

✅ **Implemented**: Full CRUD with admin-only access, password hashing.

---

### ~~TODO 6: Admin Namespaces API~~ ✅ COMPLETE
**File**: `src/admin/namespaces.rs`

✅ **Implemented**: Full CRUD with cascade deletion of repositories.

---

### ~~TODO 7: GC Trigger & Status API~~ ✅ COMPLETE
**File**: `src/admin/gc.rs`
**Endpoints**:
- `POST /admin/gc/trigger` - Run GC now
- `GET /admin/gc/status` - Get last GC stats

✅ **Implemented**: Manual GC trigger and status reporting with statistics.

**Instructions**:
1. `trigger`: Call the GC function from `src/gc/mod.rs` directly
2. `status`: Store last GC results in memory or SQLite, return stats:
   ```json
   {
     "last_run": "2026-01-21T02:30:00Z",
     "blobs_deleted": 5,
     "bytes_freed": 1048576
   }
   ```

---

### TODO 8: Health Endpoint
**File**: `src/main.rs` (add to router)
**Endpoint**: `GET /health`

**Instructions**:
Simple health check that verifies database connectivity:

```rust
async fn health(State(state): State<AppState>) -> impl IntoResponse {
    match sqlx::query("SELECT 1").execute(&state.db).await {
        Ok(_) => (StatusCode::OK, Json(serde_json::json!({"status": "healthy"}))),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, Json(serde_json::json!({"status": "unhealthy"}))),
    }
}
```

---

### TODO 9: Reference Counting for Blobs
**Current state**: Blobs are stored but ref_count not properly managed

**Instructions**:
1. When manifest is pushed (`manifest_put`):
   - Parse manifest JSON
   - Extract all layer digests from `layers[]` array
   - Increment `ref_count` for each blob
   
2. When manifest is deleted:
   - Decrement `ref_count` for each referenced blob

**SQL**:
```sql
UPDATE blobs SET ref_count = ref_count + 1 WHERE digest = ?
UPDATE blobs SET ref_count = ref_count - 1 WHERE digest = ?
```

---

## Security & Performance (Future)

See `src/security/mod.rs` for OWASP Top 10 implementation guide.
See `src/lightspeed/mod.rs` for performance optimization guide.

---

## Build & Deploy

```bash
# Dev
./dev.sh

# Release (static musl for scratch container)
cargo build --release --target x86_64-unknown-linux-musl

# Docker
docker build -t hslreg:latest .
```

## Backup Strategy

```bash
# Backup (run daily via cron)
tar czf /backup/hslreg-$(date +%Y%m%d).tar.gz /data/

# Restore
tar xzf /backup/hslreg-20260121.tar.gz -C /
```

## Kubernetes Deployment

### Using Persistent Storage (Recommended)

```bash
# Deploy with persistent volume (50Gi)
kubectl apply -f hslreg-deployment-mounted.yaml

# The deployment includes:
# - PersistentVolumeClaim (50Gi, local-path storage class)
# - Deployment with volume mount at /data
# - Service (ClusterIP)
# - Secret for JWT and admin password
```

**Environment Variables in Deployment:**
- `HSLREG_PUBLIC_URL=https://cr.mecha.id` - **Important**: Set this for production!
- `HSLREG_BIND=0.0.0.0:5000`
- `HSLREG_DATA_DIR=/data`
- `HSLREG_MAX_BODY_SIZE=0` (unlimited for large layers)

### Using Ephemeral Storage (Testing Only)

```bash
# Deploy without persistent storage (data lost on pod restart)
kubectl apply -f hslreg-deployment-ephemeral.yaml
```

### Creating imagePullSecret

```bash
# Create secret for Kubernetes to pull images
kubectl create secret docker-registry hslreg-creds \
  --docker-server=cr.mecha.id \
  --docker-username=admin \
  --docker-password=YOUR_PASSWORD \
  --namespace=your-namespace

# Use in pod
spec:
  containers:
  - image: cr.mecha.id/myns/myapp:v1
  imagePullSecrets:
  - name: hslreg-creds
```

### Verifying Deployment

```bash
# Check version
curl https://cr.mecha.id/version

# Check health
curl https://cr.mecha.id/health

# Test Docker login
docker login cr.mecha.id -u admin -p YOUR_PASSWORD
```
