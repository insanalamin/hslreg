# HSLREG - Hyper Secure Lightspeed Registry

Minimal Docker-compatible container registry. Single binary, SQLite metadata, filesystem blobs. Production-ready for personal/team use.

**Version:** `0.1.12`

## Features

- ✅ Full Docker Registry V2 API compliance
- ✅ JWT authentication (works on Mac, Linux, WSL2)
- ✅ Streaming uploads/downloads (handles multi-GB layers)
- ✅ Layer deduplication (content-addressable storage)
- ✅ Multi-tenancy (`namespace/repo` structure)
- ✅ Garbage collection (automatic cleanup)
- ✅ Kubernetes compatible (`imagePullSecret`)

## Environment Variables

### Required

- `HSLREG_JWT_SECRET` - JWT signing key (32+ characters, REQUIRED)
- `HSLREG_ADMIN_PASS` - Admin password (REQUIRED, no default in production)

### Optional (with defaults)

- `HSLREG_BIND` - Listen address (default: `0.0.0.0:5000`)
- `HSLREG_DATA_DIR` - Data directory (default: `/data`)
- `HSLREG_ADMIN_USER` - Admin username (default: `admin`)
- `HSLREG_GC_CRON` - GC schedule (default: `"0 0 * * * *"` = hourly)
- `HSLREG_MAX_BODY_SIZE` - Max upload size in bytes (default: `0` = unlimited)
- `HSLREG_PUBLIC_URL` - Public URL for WWW-Authenticate realm (optional, recommended for production)

**HSLREG_PUBLIC_URL:**
- Set to your public domain (e.g., `https://registry.example.com`)
- Ensures Docker clients receive full HTTPS URLs (required by Docker Registry V2 spec)
- If not set, registry derives from `Host` header + `X-Forwarded-Proto`

## Docker Quickstart

```bash
# Pull image
docker pull insanalamin/hslreg:latest

# Run with persistent storage
docker run -d --name hslreg \
  -p 8080:5000 \
  -e HSLREG_JWT_SECRET=$(openssl rand -hex 32) \
  -e HSLREG_ADMIN_USER=admin \
  -e HSLREG_ADMIN_PASS=change_me \
  -e HSLREG_PUBLIC_URL=https://registry.example.com \
  -v $(pwd)/data:/data \
  insanalamin/hslreg:latest

# Test
curl -i http://localhost:8080/v2/
curl http://localhost:8080/version

# Docker login
docker login localhost:8080 -u admin -p change_me

# Push image
docker tag alpine localhost:8080/test/alpine:latest
docker push localhost:8080/test/alpine:latest

# Pull image
docker pull localhost:8080/test/alpine:latest
```

## Kubernetes Quickstart

```yaml
apiVersion: v1
kind: PersistentVolumeClaim
metadata:
  name: hslreg-data
spec:
  accessModes: [ReadWriteOnce]
  resources:
    requests:
      storage: 50Gi
---
apiVersion: v1
kind: Secret
metadata:
  name: hslreg-secrets
type: Opaque
stringData:
  jwt-secret: "<your-32+char-secret>"
  admin-pass: "<strong-password>"
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: hslreg
spec:
  replicas: 1
  selector:
    matchLabels: { app: hslreg }
  template:
    metadata:
      labels: { app: hslreg }
    spec:
      containers:
        - name: hslreg
          image: insanalamin/hslreg:latest
          imagePullPolicy: IfNotPresent
          ports: [{ containerPort: 5000, name: http }]
          env:
            - name: HSLREG_BIND
              value: "0.0.0.0:5000"
            - name: HSLREG_DATA_DIR
              value: "/data"
            - name: HSLREG_JWT_SECRET
              valueFrom: { secretKeyRef: { name: hslreg-secrets, key: jwt-secret } }
            - name: HSLREG_ADMIN_USER
              value: "admin"
            - name: HSLREG_ADMIN_PASS
              valueFrom: { secretKeyRef: { name: hslreg-secrets, key: admin-pass } }
            - name: HSLREG_PUBLIC_URL
              value: "https://registry.example.com"  # Set your public domain
            - name: HSLREG_GC_CRON
              value: "0 0 * * * *"
            - name: HSLREG_MAX_BODY_SIZE
              value: "0"  # Unlimited (recommended for Docker registries)
            - name: RUST_LOG
              value: "info,hslreg=debug"
          volumeMounts:
            - name: data
              mountPath: /data
          livenessProbe:
            httpGet: { path: /health, port: http }
            initialDelaySeconds: 5
            periodSeconds: 10
          readinessProbe:
            httpGet: { path: /health, port: http }
            initialDelaySeconds: 2
            periodSeconds: 5
      volumes:
        - name: data
          persistentVolumeClaim:
            claimName: hslreg-data
---
apiVersion: v1
kind: Service
metadata:
  name: hslreg
spec:
  type: ClusterIP
  selector: { app: hslreg }
  ports:
    - port: 5000
      targetPort: http
```

### Create imagePullSecret

```bash
kubectl create secret docker-registry hslreg-creds \
  --docker-server=registry.example.com \
  --docker-username=admin \
  --docker-password=YOUR_PASSWORD

# Use in pod
spec:
  containers:
  - image: registry.example.com/ns/app:v1
  imagePullSecrets:
  - name: hslreg-creds
```

## API Endpoints

| Method | Path | Description | Auth |
| --- | --- | --- | --- |
| GET | `/health` | Health check | None |
| GET | `/version` | Version info | None |
| GET | `/v2/` | Registry ping | Optional |
| GET | `/v2/token` | Issue JWT | Basic |
| HEAD | `/v2/{ns}/{repo}/blobs/{digest}` | Check blob | Token |
| GET | `/v2/{ns}/{repo}/blobs/{digest}` | Download blob | Token |
| POST | `/v2/{ns}/{repo}/blobs/uploads/` | Start upload | Token |
| GET | `/v2/{ns}/{repo}/blobs/uploads/{uuid}` | Upload status | Token |
| PATCH | `/v2/{ns}/{repo}/blobs/uploads/{uuid}` | Upload chunk | Token |
| PUT | `/v2/{ns}/{repo}/blobs/uploads/{uuid}?digest=…` | Complete upload | Token |
| DELETE | `/v2/{ns}/{repo}/blobs/{digest}` | Delete blob | Token |
| GET | `/v2/{ns}/{repo}/manifests/{ref}` | Get manifest | Token |
| PUT | `/v2/{ns}/{repo}/manifests/{ref}` | Push manifest | Token |
| DELETE | `/v2/{ns}/{repo}/manifests/{ref}` | Delete manifest | Token |
| GET | `/v2/_catalog` | List repositories | Token |
| GET | `/v2/{ns}/{repo}/tags/list` | List tags | Token |
| GET | `/admin/users` | List users | Admin |
| POST | `/admin/users` | Create user | Admin |
| DELETE | `/admin/users/{username}` | Delete user | Admin |
| GET | `/admin/namespaces` | List namespaces | Admin |
| POST | `/admin/namespaces` | Create namespace | Admin |
| DELETE | `/admin/namespaces/{name}` | Delete namespace | Admin |
| POST | `/admin/gc/trigger` | Trigger GC | Admin |
| GET | `/admin/gc/status` | GC status | Admin |

## Documentation

- **Full API Docs**: See `DOCS.md` in repository
- **README**: See `README.md` for development guide
- **GitHub**: [Repository URL]

## License

[Your License]
