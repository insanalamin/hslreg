//! # HSLREG - Hyper Secure Lightspeed Registry
//!
//! A minimal, fast, and secure Docker-compatible container registry.
//!
//! ## For Rust Beginners
//!
//! This is the entry point of the application. It demonstrates:
//!
//! - **Async main**: Using `#[tokio::main]` for async runtime
//! - **Error handling**: Propagating errors with `?` operator
//! - **Logging setup**: Structured logging with `tracing`
//! - **Graceful shutdown**: Handling SIGTERM/SIGINT signals
//!
//! ## Application Startup Flow
//!
//! ```text
//! 1. Load configuration from environment
//! 2. Initialize logging (tracing-subscriber)
//! 3. Create database connection pool
//! 4. Run database migrations
//! 5. Initialize blob storage
//! 6. Create admin user if not exists
//! 7. Start GC scheduler (background task)
//! 8. Build HTTP router
//! 9. Start HTTP server
//! 10. Wait for shutdown signal
//! ```
//!
//! ## Module Organization
//!
//! ```text
//! hslreg
//! ├── config      - Environment configuration
//! ├── db          - SQLite connection and migrations
//! ├── auth        - Authentication (JWT, passwords)
//! │   ├── jwt         - Token encoding/decoding
//! │   └── middleware  - Request extractors
//! ├── storage     - Blob filesystem storage
//! │   └── blob        - Read/write operations
//! ├── v2          - Docker Registry V2 API
//! │   ├── base        - GET /v2/
//! │   ├── token       - Token endpoint
//! │   ├── blobs       - Blob operations
//! │   ├── manifests   - Manifest operations
//! │   └── catalog     - Repository/tag listing
//! ├── admin       - Management API
//! │   ├── users       - User CRUD
//! │   ├── namespaces  - Namespace CRUD
//! │   └── gc          - GC control
//! ├── gc          - Garbage collection scheduler
//! ├── security    - OWASP security modules (TODO)
//! └── lightspeed  - Performance optimizations (TODO)
//! ```

// Module declarations
mod admin;
mod auth;
mod config;
mod db;
mod gc;
mod lightspeed;
mod security;
mod storage;
mod v2;

use std::sync::Arc;
use tokio::sync::RwLock;
use axum::{
    body::Body,
    extract::{DefaultBodyLimit, State},
    http::{Request, StatusCode},
    middleware::{from_fn_with_state, Next},
    response::{IntoResponse, Response},
    Router,
};
use tracing_subscriber::EnvFilter;

use config::Config;
use db::DbPool;
use gc::SharedGcStats;
use auth::AuthError;
use auth::jwt;
use storage::BlobStore;
use crate::v2::{base, blobs, catalog, manifests, token};

/// Application state shared across all handlers.
///
/// # For Rust Beginners
///
/// This struct holds all shared resources:
/// - Database connection pool
/// - Blob storage
/// - Configuration
/// - GC statistics
///
/// It's wrapped in `Arc` by Axum's `with_state()`, so cloning is cheap.
///
/// ## Clone Semantics
///
/// When we `derive(Clone)`:
/// - `DbPool` (SqlitePool): Already Arc-wrapped, clone is cheap
/// - `BlobStore`: Contains PathBuf, clone allocates new string
/// - `Arc<String>`: Clone just increments reference count
/// - `SharedGcStats`: Arc<RwLock<...>>, clone is cheap
#[derive(Clone)]
pub struct AppState {
    /// Database connection pool.
    pub db: DbPool,
    /// Blob storage.
    pub store: BlobStore,
    /// JWT signing secret.
    pub jwt_secret: Arc<String>,
    /// GC statistics (shared with scheduler).
    pub gc_stats: SharedGcStats,
    /// Application configuration (for realm URL, etc.).
    pub config: Arc<Config>,
}

/// Application entry point.
///
/// # For Rust Beginners
///
/// `#[tokio::main]` is a macro that:
/// 1. Creates a Tokio runtime
/// 2. Runs our `async fn main()` on it
///
/// Without it, we'd need to manually create the runtime:
/// ```rust,ignore
/// fn main() {
///     let rt = tokio::runtime::Runtime::new().unwrap();
///     rt.block_on(async { ... });
/// }
/// ```
///
/// The `flavor = "multi_thread"` means Tokio uses a thread pool.
/// The `worker_threads = 4` sets the pool size (adjust for your CPU).
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Initialize logging
    // RUST_LOG=info,hslreg=debug to enable debug for this crate only
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    // Version from Cargo.toml (compile-time constant)
    const VERSION: &str = env!("CARGO_PKG_VERSION");
    
    tracing::info!("🚀 Enjoy the lightspeed! HSLREG v{}", VERSION);

    // Load configuration
    let config = Config::from_env()?;
    tracing::info!("Loaded configuration, binding to {}", config.bind_addr);

    // Initialize database
    let db = db::create_pool(&config.db_path()).await?;
    db::run_migrations(&db).await?;

    // Initialize blob storage
    let store = BlobStore::new(config.blob_dir());
    store.init().await?;
    tracing::info!("Initialized blob storage at {:?}", config.blob_dir());

    // Create admin user if not exists
    create_initial_admin(&db, &config).await?;

    // Initialize GC stats
    let gc_stats: SharedGcStats = Arc::new(RwLock::new(gc::GcStats::default()));

    // Start GC scheduler
    gc::start_scheduler(&config.gc_cron, db.clone(), store.clone(), gc_stats.clone()).await?;

    // Build application state
    let state = AppState {
        db: db.clone(),
        store,
        jwt_secret: Arc::new(config.jwt_secret.clone()),
        gc_stats,
        config: Arc::new(config.clone()),
    };

    // Build router
    let app = build_router(state, &config);

    // Create TCP listener
    let listener = tokio::net::TcpListener::bind(config.bind_addr).await?;
    tracing::info!("Listening on {}", config.bind_addr);

    // Start server with graceful shutdown
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    tracing::info!("Server shut down gracefully");
    Ok(())
}

/// Build the application router.
///
/// # For Rust Beginners
///
/// Axum routers are composable trees:
///
/// ```text
/// /
/// ├── /v2/*           → Registry V2 API
/// ├── /admin/*        → Admin API
/// └── /health         → Health check
/// ```
///
/// `nest("/prefix", router)` mounts a sub-router at a path prefix.
/// `with_state(state)` makes state available to all handlers.
/// Build full realm URL from config or request headers.
/// Docker Registry V2 spec requires absolute URL (not relative path).
///
/// Priority:
/// 1. HSLREG_PUBLIC_URL env var (if set)
/// 2. Host header from request + X-Forwarded-Proto
/// 3. Default to https + Host header
fn build_realm_url(config: &Config, headers: &axum::http::HeaderMap) -> String {
    // Use HSLREG_PUBLIC_URL if configured
    if let Some(ref public_url) = config.public_url {
        // If it already includes /v2/token, use as-is, otherwise append
        if public_url.ends_with("/v2/token") {
            return public_url.clone();
        } else {
            // Remove trailing slash if present, then append /v2/token
            let base = public_url.trim_end_matches('/');
            return format!("{}/v2/token", base);
        }
    }

    // Fallback: derive from Host header
    let host = headers
        .get("host")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("localhost");
    
    // Determine scheme from X-Forwarded-Proto or default to https
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("https");
    
    format!("{}://{}/v2/token", scheme, host)
}

fn build_router(state: AppState, config: &Config) -> Router {
    // Version endpoint - shows current version for deployment verification
    async fn version_handler() -> impl axum::response::IntoResponse {
        const VERSION: &str = env!("CARGO_PKG_VERSION");
        axum::Json(serde_json::json!({
            "name": "hslreg",
            "version": VERSION,
            "description": "Hyper Secure Lightspeed Registry"
        }))
    }

    // V2 base handler - 401 for no/invalid token, 200 when token is valid.
    async fn v2_base_auth(
        headers: axum::http::HeaderMap,
        State(state): State<AppState>,
    ) -> impl axum::response::IntoResponse {
        // Build full realm URL (Docker Registry V2 spec requires absolute URL)
        let realm = build_realm_url(&state.config, &headers);
        let www_auth = format!(r#"Bearer realm="{}",service="registry""#, realm);

        // If a valid Bearer token is present, return 200 per Docker registry behavior.
        if let Some(authz) = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
        {
            if jwt::decode_token(authz, &state.jwt_secret).is_ok() {
                let mut res = (
                    StatusCode::OK,
                    axum::Json(serde_json::json!({})),
                )
                    .into_response();
                res.headers_mut().insert(
                    "Docker-Distribution-Api-Version",
                    "registry/2.0".parse().unwrap(),
                );
                return res;
            }
        }

        // Otherwise, challenge with 401
        let mut res = (
            StatusCode::UNAUTHORIZED,
            axum::Json(serde_json::json!({})),
        )
            .into_response();
        res.headers_mut().insert(
            "Docker-Distribution-Api-Version",
            "registry/2.0".parse().unwrap(),
        );
        res.headers_mut().insert(
            "WWW-Authenticate",
            www_auth.parse().unwrap(),
        );
        res
    }

    let mut router = Router::new()
        // Version endpoint (no auth, for deployment verification)
        .route("/version", axum::routing::get(version_handler))
        // V2 base with trailing slash (Docker always uses /v2/)
        .route("/v2/", axum::routing::get(v2_base_auth))
        // Registry V2 API
        .nest(
            "/v2",
            Router::new()
                // Public: token issuance
                .merge(token::router())
                // Protected: all other registry endpoints (private by default)
                .merge(
                    Router::new()
                        .merge(base::router())
                        .merge(catalog::router())
                        .merge(blobs::router())
                        .merge(manifests::router())
                        // Future: visibility flag (public/private) can relax this middleware.
                        // For now: everything under /v2 (except /v2/token) is private/admin-only.
                        .layer(from_fn_with_state(state.clone(), jwt_guard)),
                ),
        )
        // Admin API
        .nest("/admin", admin::router())
        // Health check (no auth required)
        .route("/health", axum::routing::get(health_check));

    // Configure max body size for Docker layer uploads
    // Docker layers can be multi-GB, so we allow large uploads
    if config.max_body_size == 0 {
        // Disable limit (unlimited)
        router = router.layer(DefaultBodyLimit::disable());
        tracing::info!("Body size limit: disabled (unlimited)");
    } else {
        // Set custom limit
        router = router.layer(DefaultBodyLimit::max(config.max_body_size));
        tracing::info!("Body size limit: {} bytes ({:.2} GB)", 
            config.max_body_size, 
            config.max_body_size as f64 / 1_000_000_000.0);
    }

    // Attach state to all routes
    router.with_state(state)
}

/// JWT guard for /v2 (except /v2/token).
///
/// - Requires `Authorization: Bearer <token>`
/// - Validates token signature and expiry
/// - Designed for private registry (admin-only) by default
/// - Future: can check repo visibility/public flag to allow anonymous pulls
async fn jwt_guard(
    State(state): State<AppState>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    // Check for Authorization header
    let auth_header = match req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
    {
        Some(h) => h,
        None => {
            let realm = build_realm_url(&state.config, req.headers());
            let www_auth = format!(r#"Bearer realm="{}",service="registry""#, realm);
            let mut res = (StatusCode::UNAUTHORIZED, "missing authorization header").into_response();
            res.headers_mut().insert(
                "WWW-Authenticate",
                www_auth.parse().unwrap(),
            );
            return res;
        }
    };

    let token = match auth_header.strip_prefix("Bearer ") {
        Some(t) => t,
        None => {
            let realm = build_realm_url(&state.config, req.headers());
            let www_auth = format!(r#"Bearer realm="{}",service="registry""#, realm);
            let mut res = (StatusCode::UNAUTHORIZED, "invalid token format").into_response();
            res.headers_mut().insert(
                "WWW-Authenticate",
                www_auth.parse().unwrap(),
            );
            return res;
        }
    };

    // Validate token
    if jwt::decode_token(token, &state.jwt_secret).is_err() {
        let realm = build_realm_url(&state.config, req.headers());
        let www_auth = format!(r#"Bearer realm="{}",service="registry""#, realm);
        let mut res = (StatusCode::UNAUTHORIZED, "invalid or expired token").into_response();
        res.headers_mut().insert(
            "WWW-Authenticate",
            www_auth.parse().unwrap(),
        );
        return res;
    }

    // TODO: inject claims into request extensions if handlers need them
    // req.extensions_mut().insert(claims);

    next.run(req).await
}

/// Health check endpoint.
///
/// Used by Kubernetes liveness/readiness probes.
///
/// # Response
///
/// - 200 OK: Service is healthy (database accessible)
/// - 503 Service Unavailable: Database connection failed
///
/// # For Rust Beginners
///
/// Health checks verify the service can perform its core function.
/// For a registry, that means the database must be accessible.
/// We use a simple `SELECT 1` query to test connectivity.
///
/// # Kubernetes Integration
///
/// ```yaml
/// livenessProbe:
///   httpGet:
///     path: /health
///     port: 8080
/// readinessProbe:
///   httpGet:
///     path: /health
///     port: 8080
/// ```
async fn health_check(State(state): State<AppState>) -> impl IntoResponse {
    // Test database connectivity
    match sqlx::query("SELECT 1").execute(&state.db).await {
        Ok(_) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({"status": "healthy"})),
        )
            .into_response(),
        Err(e) => {
            tracing::error!("Health check failed: database unreachable: {}", e);
            (
                StatusCode::SERVICE_UNAVAILABLE,
                axum::Json(serde_json::json!({"status": "unhealthy", "error": "database unreachable"})),
            )
                .into_response()
        }
    }
}

/// Create initial admin user if not exists.
///
/// # For Rust Beginners
///
/// This runs on startup to ensure there's always an admin account.
/// If the user already exists, this does nothing (idempotent).
async fn create_initial_admin(db: &DbPool, config: &Config) -> anyhow::Result<()> {
    // Check if admin exists
    let existing: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM users WHERE username = ?",
    )
    .bind(&config.admin_user)
    .fetch_optional(db)
    .await?;

    if existing.is_some() {
        tracing::debug!("Admin user already exists");
        return Ok(());
    }

    // Hash password
    let password_hash = auth::hash_password(&config.admin_pass)?;

    // Insert admin user
    sqlx::query(
        "INSERT INTO users (username, password_hash, is_admin) VALUES (?, ?, 1)",
    )
    .bind(&config.admin_user)
    .bind(&password_hash)
    .execute(db)
    .await?;

    tracing::info!("Created initial admin user: {}", config.admin_user);
    Ok(())
}

/// Wait for shutdown signal (SIGTERM or SIGINT).
///
/// # For Rust Beginners
///
/// Graceful shutdown allows in-flight requests to complete:
///
/// 1. Signal received (Ctrl+C or `kill`)
/// 2. Stop accepting new connections
/// 3. Wait for existing requests to finish
/// 4. Exit cleanly
///
/// This is important for Kubernetes, which sends SIGTERM
/// and waits before force-killing the container.
async fn shutdown_signal() {
    // Wait for Ctrl+C
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    // Wait for SIGTERM (Unix only)
    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {
            tracing::info!("Received Ctrl+C, shutting down");
        }
        _ = terminate => {
            tracing::info!("Received SIGTERM, shutting down");
        }
    }
}
