# HSLREG API Documentation

Complete API reference for HSLREG (Hyper Secure Lightspeed Registry).

## Base URL

```
http://localhost:8080
```

For production, replace with your domain (e.g., `https://cr.mecha.id`).

---

## Configuration

### Environment Variables

```bash
# Required
HSLREG_JWT_SECRET=your-secret-key-min-32-chars  # JWT signing key
HSLREG_ADMIN_PASS=your-admin-password            # Initial admin password

# Optional (with defaults)
HSLREG_BIND=0.0.0.0:5000                         # Listen address (default: 0.0.0.0:5000)
HSLREG_DATA_DIR=/data                            # Data directory (default: /data)
HSLREG_ADMIN_USER=admin                          # Admin username (default: admin)
HSLREG_GC_CRON="0 0 * * * *"                     # GC schedule (default: hourly)
HSLREG_MAX_BODY_SIZE=0                           # Max upload size in bytes (0 = unlimited, default)
HSLREG_PUBLIC_URL=https://registry.example.com   # Public URL for WWW-Authenticate realm (optional)
```

**HSLREG_PUBLIC_URL:**
- **Optional**: If not set, registry derives from `Host` header + `X-Forwarded-Proto`
- **Recommended for production**: Set to your public domain (e.g., `https://cr.mecha.id`)
- **Purpose**: Ensures `WWW-Authenticate` headers use absolute HTTPS URLs (required by Docker Registry V2 spec)
- **Why it matters**: Docker clients (especially WSL2) require full URLs, not relative paths

---

## Authentication

All endpoints (except `/health`, `/version`, and `/v2/token`) require authentication via JWT token.

**Important**: The registry returns full HTTPS URLs in `WWW-Authenticate` headers (via `HSLREG_PUBLIC_URL` or `Host` header detection). This ensures compatibility with all Docker clients including WSL2.

### Getting a Token

```bash
# Docker login (automatically gets token)
docker login cr.mecha.id -u admin -p admin123

# Manual token request
curl -u admin:admin123 \
  "https://cr.mecha.id/v2/token?service=cr.mecha.id&scope=repository:test/alpine:pull,push"
```

**Response:**
```json
{
  "token": "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9..."
}
```

### Using the Token

Include token in `Authorization` header:
```bash
Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9...
```

---

## Docker Registry V2 API

### Base Check

#### `GET /v2/`

Check registry API version.

**Response:**
- `200 OK` with `Docker-Distribution-Api-Version: registry/2.0` header (if authenticated)
- `401 Unauthorized` with `WWW-Authenticate: Bearer realm="https://cr.mecha.id/v2/token",service="registry"` (if not authenticated)

**Headers:**
- `WWW-Authenticate`: Contains full HTTPS URL to token endpoint (not relative path)
- `Docker-Distribution-Api-Version: registry/2.0`

**Example:**
```bash
# Without token (triggers auth flow)
curl -i https://cr.mecha.id/v2/
# Returns: 401 with WWW-Authenticate header

# With token (returns 200)
curl -i -H "Authorization: Bearer $TOKEN" https://cr.mecha.id/v2/
# Returns: 200 OK
```

---

### Authentication

#### `GET /v2/token`

Get JWT token for authentication.

**Query Parameters:**
- `service` (required): Registry service name
- `scope` (required): Access scope (e.g., `repository:namespace/repo:pull,push`)

**Headers:**
- `Authorization: Basic base64(username:password)`

**Response:**
```json
{
  "token": "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9...",
  "expires_in": 86400,
  "issued_at": "2026-01-21T02:00:00.000000000+00:00"
}
```

**Notes:**
- `expires_in`: Token lifetime in seconds (default: 86400 = 24 hours)
- `issued_at`: ISO8601 timestamp (RFC3339 format)
- Token is a JWT containing user claims and repository scopes

**Example:**
```bash
curl -u admin:admin123 \
  "https://cr.mecha.id/v2/token?service=cr.mecha.id&scope=repository:test/alpine:pull,push"
```

---

### Blob Operations

#### `HEAD /v2/{namespace}/{repo}/blobs/{digest}`

Check if a blob exists.

**Path Parameters:**
- `namespace`: Namespace name (e.g., `test`)
- `repo`: Repository name (e.g., `alpine`)
- `digest`: Blob digest (e.g., `sha256:abc123...`)

**Response:**
- `200 OK`: Blob exists (includes `Content-Length` and `Docker-Content-Digest` headers)
- `404 Not Found`: Blob doesn't exist

**Example:**
```bash
curl -I -H "Authorization: Bearer $TOKEN" \
  https://cr.mecha.id/v2/test/alpine/blobs/sha256:abc123...
```

---

#### `GET /v2/{namespace}/{repo}/blobs/{digest}`

Download a blob (image layer).

**Response:**
- `200 OK`: Blob content (binary stream)
- `404 Not Found`: Blob doesn't exist

**Headers:**
- `Content-Type: application/octet-stream`
- `Content-Length: <size>`
- `Docker-Content-Digest: <digest>`

**Example:**
```bash
curl -H "Authorization: Bearer $TOKEN" \
  https://cr.mecha.id/v2/test/alpine/blobs/sha256:abc123... \
  -o layer.tar.gz
```

---

#### `POST /v2/{namespace}/{repo}/blobs/uploads/`

Start a blob upload session.

**Response:**
- `202 Accepted`
- Headers:
  - `Location: /v2/{namespace}/{repo}/blobs/uploads/{uuid}`
  - `Docker-Upload-UUID: <uuid>`
  - `Range: 0-0`

**Example:**
```bash
curl -X POST -H "Authorization: Bearer $TOKEN" \
  https://cr.mecha.id/v2/test/alpine/blobs/uploads/ \
  -i
```

---

#### `GET /v2/{namespace}/{repo}/blobs/uploads/{uuid}`

Check upload status.

**Response:**
- `204 No Content`
- Headers:
  - `Location: /v2/{namespace}/{repo}/blobs/uploads/{uuid}`
  - `Range: 0-<offset>`
  - `Docker-Upload-UUID: <uuid>`

**Example:**
```bash
curl -H "Authorization: Bearer $TOKEN" \
  https://cr.mecha.id/v2/test/alpine/blobs/uploads/abc-123-def \
  -i
```

---

#### `PATCH /v2/{namespace}/{repo}/blobs/uploads/{uuid}`

Upload a chunk of blob data.

**Headers:**
- `Content-Type: application/octet-stream`
- `Content-Range: <start>-<end>` (optional)

**Body:**
- Binary chunk data

**Response:**
- `202 Accepted`
- Headers:
  - `Location: /v2/{namespace}/{repo}/blobs/uploads/{uuid}`
  - `Range: 0-<new_offset>`
  - `Docker-Upload-UUID: <uuid>`

**Example:**
```bash
curl -X PATCH -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/octet-stream" \
  --data-binary @chunk.bin \
  https://cr.mecha.id/v2/test/alpine/blobs/uploads/abc-123-def
```

---

#### `PUT /v2/{namespace}/{repo}/blobs/uploads/{uuid}?digest={digest}`

Complete a blob upload.

**Query Parameters:**
- `digest` (required): Expected SHA256 digest of the blob

**Body:**
- Final chunk data (or empty for chunked uploads)

**Response:**
- `201 Created`
- Headers:
  - `Location: /v2/{namespace}/{repo}/blobs/{digest}`
  - `Docker-Content-Digest: <digest>`

**Example:**
```bash
curl -X PUT -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/octet-stream" \
  --data-binary @final-chunk.bin \
  "https://cr.mecha.id/v2/test/alpine/blobs/uploads/abc-123-def?digest=sha256:abc123..."
```

---

#### `DELETE /v2/{namespace}/{repo}/blobs/{digest}`

Delete a blob (image layer).

**Path Parameters:**
- `digest`: Blob digest (e.g., `sha256:abc123...`)

**Behavior:**
- Decrements the blob's `ref_count` (reference counter)
- If `ref_count > 0`: Blob remains (still referenced by other manifests)
- If `ref_count = 0`: Blob is marked for deletion (physically deleted by GC)

**Important Notes:**
- Blobs are **content-addressable** (same digest = same content)
- Multiple images can share the same blob (layer deduplication)
- Blob is only physically deleted when no manifests reference it
- Use `/admin/gc/trigger` to actually free disk space

**Response:**
- `202 Accepted`: Blob ref_count decremented (or deleted if ref_count = 0)
- `404 Not Found`: Blob doesn't exist

**Example:**
```bash
# Delete a blob (decrements ref_count)
curl -X DELETE -H "Authorization: Bearer $TOKEN" \
  https://cr.mecha.id/v2/test/alpine/blobs/sha256:abc123...

# To actually free disk space, trigger GC (admin only)
curl -X POST -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://cr.mecha.id/admin/gc/trigger
```

---

### Manifest Operations

#### `GET /v2/{namespace}/{repo}/manifests/{reference}`

Get a manifest by tag or digest.

**Path Parameters:**
- `namespace`: Namespace name
- `repo`: Repository name
- `reference`: Tag name (e.g., `latest`) or digest (e.g., `sha256:abc123...`)

**Headers:**
- `Accept`: Manifest media types (e.g., `application/vnd.docker.distribution.manifest.v2+json`)

**Response:**
- `200 OK`: Manifest JSON
- `404 Not Found`: Manifest/tag doesn't exist

**Headers:**
- `Content-Type: <media-type>`
- `Docker-Content-Digest: <digest>` (calculated from actual content, auto-corrected if stored digest mismatches)
- `Content-Length: <size>`

**Digest Auto-Correction:**
HSLREG automatically calculates the manifest digest from the actual content being returned. If the stored digest doesn't match, it's automatically updated in the database. This ensures Docker clients can always fetch manifests by digest, even if they were stored with incorrect digests.

**Example:**
```bash
curl -H "Authorization: Bearer $TOKEN" \
  -H "Accept: application/vnd.docker.distribution.manifest.v2+json" \
  https://cr.mecha.id/v2/test/alpine/manifests/latest
```

---

#### `PUT /v2/{namespace}/{repo}/manifests/{reference}`

Push a manifest (create or update tag).

**Path Parameters:**
- `reference`: Tag name (e.g., `latest`) or digest

**Headers:**
- `Content-Type`: Manifest media type (required)
  - `application/vnd.docker.distribution.manifest.v2+json`
  - `application/vnd.oci.image.manifest.v1+json`

**Body:**
- Manifest JSON

**Response:**
- `201 Created`
- Headers:
  - `Location: /v2/{namespace}/{repo}/manifests/{digest}`
  - `Docker-Content-Digest: <digest>`

**Example:**
```bash
curl -X PUT -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/vnd.docker.distribution.manifest.v2+json" \
  --data-binary @manifest.json \
  https://cr.mecha.id/v2/test/alpine/manifests/latest
```

---

#### `DELETE /v2/{namespace}/{repo}/manifests/{reference}`

Delete a manifest or tag.

**Path Parameters:**
- `reference`: Tag name or digest

**Behavior:**
- If `reference` is a **tag**: Deletes the tag (manifest remains if other tags reference it)
- If `reference` is a **digest**: Deletes the manifest and all tags pointing to it

**Important Notes:**
- Deleting a tag does **not** delete the underlying blobs (layers)
- Blobs are reference-counted and only deleted when `ref_count = 0` (via GC)
- Multiple tags can point to the same manifest digest
- Deleting by digest removes all tags pointing to that manifest

**Response:**
- `202 Accepted`: Manifest/tag deleted
- `404 Not Found`: Manifest/tag doesn't exist

**Example - Delete Tag:**
```bash
# Delete the 'latest' tag (manifest may still exist if other tags reference it)
curl -X DELETE -H "Authorization: Bearer $TOKEN" \
  https://cr.mecha.id/v2/test/alpine/manifests/latest
```

**Example - Delete by Digest:**
```bash
# First get the manifest digest
MANIFEST_DIGEST=$(curl -I -H "Authorization: Bearer $TOKEN" \
  -H "Accept: application/vnd.docker.distribution.manifest.v2+json" \
  https://cr.mecha.id/v2/test/alpine/manifests/latest \
  | grep -i "docker-content-digest" | cut -d' ' -f2 | tr -d '\r')

# Delete manifest and all tags
curl -X DELETE -H "Authorization: Bearer $TOKEN" \
  "https://cr.mecha.id/v2/test/alpine/manifests/${MANIFEST_DIGEST}"
```

---

### Catalog Operations

#### `GET /v2/_catalog`

List all repositories.

**Query Parameters:**
- `n` (optional): Number of results (default: 100, max: 1000)
- `last` (optional): Last repository name from previous page (for pagination)

**Response:**
```json
{
  "repositories": [
    "namespace1/repo1",
    "namespace1/repo2",
    "namespace2/repo1"
  ]
}
```

**Example:**
```bash
curl -H "Authorization: Bearer $TOKEN" \
  "https://cr.mecha.id/v2/_catalog?n=10"
```

---

#### `GET /v2/{namespace}/{repo}/tags/list`

List all tags for a repository.

**Query Parameters:**
- `n` (optional): Number of results (default: 100, max: 1000)
- `last` (optional): Last tag name from previous page (for pagination)

**Response:**
```json
{
  "name": "test/alpine",
  "tags": ["latest", "v1.0.0", "v1.1.0"]
}
```

**Example:**
```bash
curl -H "Authorization: Bearer $TOKEN" \
  "https://cr.mecha.id/v2/test/alpine/tags/list"
```

---

## Admin API

All admin endpoints require admin privileges (`is_admin = true` in user record).

### User Management

#### `GET /admin/users`

List all users.

**Response:**
```json
[
  {
    "id": 1,
    "username": "admin",
    "is_admin": true,
    "created_at": "2026-01-21T02:00:00Z"
  },
  {
    "id": 2,
    "username": "user1",
    "is_admin": false,
    "created_at": "2026-01-21T02:01:00Z"
  }
]
```

**Example:**
```bash
curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://cr.mecha.id/admin/users
```

---

#### `POST /admin/users`

Create a new user.

**Request Body:**
```json
{
  "username": "newuser",
  "password": "secret123",
  "is_admin": false
}
```

**Response:**
- `201 Created`: User created
- `409 Conflict`: Username already exists
- `400 Bad Request`: Invalid username format

**Example:**
```bash
curl -X POST -H "Authorization: Bearer $ADMIN_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"username":"newuser","password":"secret123","is_admin":false}' \
  https://cr.mecha.id/admin/users
```

---

#### `DELETE /admin/users/{username}`

Delete a user.

**Response:**
- `204 No Content`: User deleted
- `404 Not Found`: User doesn't exist
- `400 Bad Request`: Cannot delete last admin

**Example:**
```bash
curl -X DELETE -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://cr.mecha.id/admin/users/newuser
```

---

### Namespace Management

#### `GET /admin/namespaces`

List all namespaces.

**Response:**
```json
[
  {
    "id": 1,
    "name": "test",
    "owner": "admin",
    "created_at": "2026-01-21T02:00:00Z"
  }
]
```

**Example:**
```bash
curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://cr.mecha.id/admin/namespaces
```

---

#### `POST /admin/namespaces`

Create a new namespace.

**Request Body:**
```json
{
  "name": "myproject",
  "owner": "admin"
}
```

**Response:**
- `201 Created`: Namespace created
- `409 Conflict`: Namespace name already exists
- `404 Not Found`: Owner user doesn't exist
- `400 Bad Request`: Invalid namespace name format

**Example:**
```bash
curl -X POST -H "Authorization: Bearer $ADMIN_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"name":"myproject","owner":"admin"}' \
  https://cr.mecha.id/admin/namespaces
```

---

#### `DELETE /admin/namespaces/{name}`

Delete a namespace and all its repositories.

**Warning:** This is destructive! All repositories and images in the namespace will be deleted.

**Response:**
- `204 No Content`: Namespace deleted
- `404 Not Found`: Namespace doesn't exist

**Example:**
```bash
curl -X DELETE -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://cr.mecha.id/admin/namespaces/myproject
```

---

### Garbage Collection

#### `POST /admin/gc/trigger`

Manually trigger garbage collection.

**Response:**
- `202 Accepted`: GC started in background
- `409 Conflict`: GC already running

**Example:**
```bash
curl -X POST -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://cr.mecha.id/admin/gc/trigger
```

---

#### `GET /admin/gc/status`

Get garbage collection status.

**Response:**
```json
{
  "running": false,
  "last_run": "1705800000",
  "last_blobs_deleted": 5,
  "last_bytes_freed": 1048576,
  "pending_blobs": 3
}
```

**Example:**
```bash
curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://cr.mecha.id/admin/gc/status
```

---

## Health Check

#### `GET /health`

Health check endpoint (no authentication required).

**Response:**
- `200 OK`: Service is healthy
- `503 Service Unavailable`: Database unreachable

**Response Body:**
```json
{
  "status": "healthy"
}
```

**Example:**
```bash
curl https://cr.mecha.id/health
```

**Kubernetes Integration:**
```yaml
livenessProbe:
  httpGet:
    path: /health
    port: 8080
readinessProbe:
  httpGet:
    path: /health
    port: 8080
```

---

## Image Management Workflows

### Complete Image Deletion Workflow

To completely remove an image and free disk space:

```bash
# 1. List all tags for the repository
curl -H "Authorization: Bearer $TOKEN" \
  https://cr.mecha.id/v2/test/alpine/tags/list

# 2. Delete all tags (or specific tag)
curl -X DELETE -H "Authorization: Bearer $TOKEN" \
  https://cr.mecha.id/v2/test/alpine/manifests/latest

# 3. Delete manifest by digest (removes all remaining tags)
MANIFEST_DIGEST="sha256:..."  # From step 1 or manifest inspection
curl -X DELETE -H "Authorization: Bearer $TOKEN" \
  "https://cr.mecha.id/v2/test/alpine/manifests/${MANIFEST_DIGEST}"

# 4. Trigger GC to delete unreferenced blobs (admin only)
curl -X POST -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://cr.mecha.id/admin/gc/trigger

# 5. Check GC status
curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://cr.mecha.id/admin/gc/status
```

### Understanding Image Components

When you push an image, the registry stores:

1. **Manifest** - JSON describing the image (config + layers)
2. **Config Blob** - Image configuration (env vars, entrypoint, etc.)
3. **Layer Blobs** - Filesystem layers (tar.gz files)

**Example:**
```bash
# Inspect manifest to see all components
curl -H "Authorization: Bearer $TOKEN" \
  -H "Accept: application/vnd.docker.distribution.manifest.v2+json" \
  https://cr.mecha.id/v2/test/alpine/manifests/latest | jq

# Response shows:
# {
#   "config": {
#     "digest": "sha256:config123...",  # Config blob
#     "size": 1234
#   },
#   "layers": [
#     {
#       "digest": "sha256:layer1...",   # Layer blob 1
#       "size": 5678900
#     },
#     {
#       "digest": "sha256:layer2...",   # Layer blob 2
#       "size": 1234567
#     }
#   ]
# }
```

### Layer Deduplication

If two images share the same layer (e.g., both based on `alpine:latest`), the layer blob is stored once and referenced by both manifests. This saves storage and bandwidth.

**Example:**
```bash
# Push alpine-based image
docker push cr.mecha.id/test/app1:latest

# Push another alpine-based image (shares base layers)
docker push cr.mecha.id/test/app2:latest

# Both images reference the same base layer blobs
# Deleting app1 doesn't delete shared layers (ref_count > 0)
```

### Bulk Operations

**Delete all tags for a repository:**
```bash
# Get all tags
TAGS=$(curl -s -H "Authorization: Bearer $TOKEN" \
  https://cr.mecha.id/v2/test/alpine/tags/list | jq -r '.tags[]')

# Delete each tag
for tag in $TAGS; do
  curl -X DELETE -H "Authorization: Bearer $TOKEN" \
    "https://cr.mecha.id/v2/test/alpine/manifests/${tag}"
done
```

**Delete entire namespace (admin only):**
```bash
# Delete namespace and all repositories/images
curl -X DELETE -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://cr.mecha.id/admin/namespaces/test

# Then trigger GC to free disk space
curl -X POST -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://cr.mecha.id/admin/gc/trigger
```

---

## Error Responses

All endpoints return errors in Docker Registry V2 format:

```json
{
  "errors": [
    {
      "code": "ERROR_CODE",
      "message": "Human-readable error message",
      "detail": {}
    }
  ]
}
```

### Common Error Codes

| Code | Description |
|------|-------------|
| `UNAUTHORIZED` | Authentication required |
| `NAME_UNKNOWN` | Repository not found |
| `MANIFEST_UNKNOWN` | Manifest not found |
| `BLOB_UNKNOWN` | Blob not found |
| `MANIFEST_INVALID` | Invalid manifest format |
| `BLOB_UPLOAD_INVALID` | Invalid upload session |
| `BLOB_UPLOAD_UNKNOWN` | Upload session not found |
| `DIGEST_INVALID` | Invalid digest format |
| `NAME_INVALID` | Invalid repository name |

---

## Docker CLI Examples

### Login
```bash
docker login cr.mecha.id -u admin -p admin123
```

### Push Image
```bash
docker tag alpine cr.mecha.id/test/alpine:latest
docker push cr.mecha.id/test/alpine:latest
```

### Pull Image
```bash
docker pull cr.mecha.id/test/alpine:latest
```

### Delete Local Image Reference
```bash
# Remove local tag (doesn't delete from registry)
docker rmi cr.mecha.id/test/alpine:latest

# To delete from registry, use API (see Image Management section)
```

### List Tags
```bash
curl -H "Authorization: Bearer $TOKEN" \
  https://cr.mecha.id/v2/test/alpine/tags/list
```

### Delete Image Tag
```bash
# Delete a specific tag (manifest remains, tag removed)
curl -X DELETE -H "Authorization: Bearer $TOKEN" \
  https://cr.mecha.id/v2/test/alpine/manifests/latest
```

**Note:** Docker CLI doesn't have a direct `docker rmi` command for remote registries. Use the API or admin tools.

### Delete Image by Digest
```bash
# Get manifest digest first
MANIFEST_DIGEST=$(curl -I -H "Authorization: Bearer $TOKEN" \
  -H "Accept: application/vnd.docker.distribution.manifest.v2+json" \
  https://cr.mecha.id/v2/test/alpine/manifests/latest \
  | grep -i "docker-content-digest" | cut -d' ' -f2 | tr -d '\r')

# Delete manifest and all tags pointing to it
curl -X DELETE -H "Authorization: Bearer $TOKEN" \
  "https://cr.mecha.id/v2/test/alpine/manifests/${MANIFEST_DIGEST}"
```

### List All Repositories
```bash
curl -H "Authorization: Bearer $TOKEN" \
  "https://cr.mecha.id/v2/_catalog?n=100"
```

### Inspect Image Manifest
```bash
# Get manifest JSON
curl -H "Authorization: Bearer $TOKEN" \
  -H "Accept: application/vnd.docker.distribution.manifest.v2+json" \
  https://cr.mecha.id/v2/test/alpine/manifests/latest | jq

# Response shows:
# - config digest (image configuration)
# - layers[] array (blob digests)
# - mediaType
```

### Delete Unused Blobs (Manual GC)
```bash
# Delete a specific blob (only if ref_count = 0)
curl -X DELETE -H "Authorization: Bearer $TOKEN" \
  https://cr.mecha.id/v2/test/alpine/blobs/sha256:abc123...

# Or trigger full GC (admin only)
curl -X POST -H "Authorization: Bearer $ADMIN_TOKEN" \
  https://cr.mecha.id/admin/gc/trigger
```

---

## Kubernetes Integration

### Create ImagePullSecret

```bash
kubectl create secret docker-registry hslreg-creds \
  --docker-server=cr.mecha.id \
  --docker-username=admin \
  --docker-password=YOUR_PASSWORD
```

### Use in Pod

```yaml
apiVersion: v1
kind: Pod
metadata:
  name: test-alpine
spec:
  containers:
  - name: alpine
    image: cr.mecha.id/test/alpine:latest
  imagePullSecrets:
  - name: hslreg-creds
```

### Attach to ServiceAccount

```bash
kubectl patch serviceaccount default \
  -p '{"imagePullSecrets": [{"name": "hslreg-creds"}]}'
```

---

## Rate Limits

Currently no rate limits are enforced. For production, consider implementing:
- Per-user rate limits
- Per-IP rate limits
- Global rate limits

---

## Version

**HSLREG Version:** `0.1.12`

**API version:** Docker Registry HTTP API V2

**Supported media types:**
- `application/vnd.docker.distribution.manifest.v2+json` (single-arch)
- `application/vnd.oci.image.manifest.v1+json` (OCI single-arch)
- `application/vnd.docker.distribution.manifest.list.v2+json` (multi-arch)
- `application/vnd.oci.image.index.v1+json` (OCI multi-arch)

**Features:**
- ✅ Full Docker Registry V2 API compliance
- ✅ Digest auto-correction (fixes stored vs calculated mismatches)
- ✅ Streaming uploads/downloads (handles multi-GB layers)
- ✅ Layer deduplication (content-addressable storage)
- ✅ Reference counting (GC-aware blob management)
- ✅ Full HTTPS realm URLs (WSL2 compatible)

---

## API Table (Cheatsheet)

| Method | Path | Description | Auth |
| --- | --- | --- | --- |
| GET | `/health` | Liveness/readiness check | None |
| GET | `/version` | Version info (deployment verification) | None |
| GET | `/health` | Health check (database connectivity) | None |
| GET | `/v2/` | Registry ping (triggers Docker auth flow) | Optional (200 if token, 401 if not) |
| GET | `/v2/token` | Issue JWT (`service`, `scope`; Basic auth) | Basic |
| HEAD | `/v2/{ns}/{repo}/blobs/{digest}` | Check blob exists | Token |
| GET | `/v2/{ns}/{repo}/blobs/{digest}` | Download blob | Token |
| POST | `/v2/{ns}/{repo}/blobs/uploads/` | Start blob upload | Token |
| GET | `/v2/{ns}/{repo}/blobs/uploads/{uuid}` | Upload status | Token |
| PATCH | `/v2/{ns}/{repo}/blobs/uploads/{uuid}` | Upload chunk | Token |
| PUT | `/v2/{ns}/{repo}/blobs/uploads/{uuid}?digest=…` | Complete upload | Token |
| DELETE | `/v2/{ns}/{repo}/blobs/{digest}` | Decrement/delete blob | Token |
| GET | `/v2/{ns}/{repo}/manifests/{ref}` | Get manifest (tag/digest) | Token |
| PUT | `/v2/{ns}/{repo}/manifests/{ref}` | Push manifest | Token |
| DELETE | `/v2/{ns}/{repo}/manifests/{ref}` | Delete tag/manifest | Token |
| GET | `/v2/_catalog` | List repositories (paginated) | Token |
| GET | `/v2/{ns}/{repo}/tags/list` | List tags (paginated) | Token |
| GET | `/admin/users` | List users | Admin token |
| POST | `/admin/users` | Create user | Admin token |
| DELETE | `/admin/users/{username}` | Delete user | Admin token |
| GET | `/admin/namespaces` | List namespaces | Admin token |
| POST | `/admin/namespaces` | Create namespace | Admin token |
| DELETE | `/admin/namespaces/{name}` | Delete namespace | Admin token |
| POST | `/admin/gc/trigger` | Trigger GC | Admin token |
| GET | `/admin/gc/status` | GC status | Admin token |
