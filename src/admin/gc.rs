//! # Garbage Collection Endpoints
//!
//! Manual GC triggers and status reporting.
//!
//! ## For Rust Beginners
//!
//! Container images share layers (blobs). When an image is deleted,
//! we can't immediately delete its blobs because other images might
//! reference them.
//!
//! ## GC Algorithm
//!
//! ```text
//! 1. Find blobs where ref_count = 0
//! 2. For each unreferenced blob:
//!    a. Delete from filesystem
//!    b. Delete from database
//! 3. Report statistics
//! ```
//!
//! ## Reference Counting
//!
//! ```text
//! Push image A (layers: L1, L2):
//!   L1.ref_count = 1
//!   L2.ref_count = 1
//!
//! Push image B (layers: L2, L3):
//!   L2.ref_count = 2  (shared!)
//!   L3.ref_count = 1
//!
//! Delete image A:
//!   L1.ref_count = 0  (can be GC'd)
//!   L2.ref_count = 1  (still needed by B)
//!
//! GC runs:
//!   Delete L1 (ref_count = 0)
//!   Keep L2 (ref_count = 1)
//! ```

use axum::{
    extract::State,
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use serde::Serialize;

use crate::{gc, AppState};

/// Create router for GC endpoints.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/trigger", post(trigger_gc))
        .route("/status", get(gc_status))
}

/// GC status response.
#[derive(Debug, Serialize)]
pub struct GcStatus {
    /// Whether GC is currently running.
    pub running: bool,
    /// Last GC run timestamp (ISO 8601).
    pub last_run: Option<String>,
    /// Blobs deleted in last run.
    pub last_blobs_deleted: u64,
    /// Bytes freed in last run.
    pub last_bytes_freed: u64,
    /// Total unreferenced blobs (pending GC).
    pub pending_blobs: u64,
}

/// POST /admin/gc/trigger
///
/// Manually trigger garbage collection.
///
/// # Response
///
/// - 202 Accepted: GC started in background
/// - 409 Conflict: GC already running
///
/// # Note
///
/// GC runs asynchronously. Use `/admin/gc/status` to check progress.
///
/// # For Rust Beginners
///
/// We use `tokio::spawn` to run GC in the background:
///
/// ```rust,ignore
/// tokio::spawn(async move {
///     // This runs concurrently with HTTP handlers
///     gc::run_gc(&db, &store, &stats).await
/// });
/// ```
///
/// The spawned task runs independently, so the HTTP handler
/// returns immediately with 202 Accepted.
async fn trigger_gc(State(state): State<AppState>) -> impl IntoResponse {
    // Check if GC is already running
    {
        let guard = state.gc_stats.read().await;
        if guard.running {
            return (
                StatusCode::CONFLICT,
                Json(serde_json::json!({"error": "GC already running"})),
            )
                .into_response();
        }
    }

    // Clone for move into spawned task
    let db = state.db.clone();
    let store = state.store.clone();
    let stats = state.gc_stats.clone();

    // Spawn GC task
    tokio::spawn(async move {
        if let Err(e) = gc::run_gc(&db, &store, &stats).await {
            tracing::error!("Manual GC trigger failed: {}", e);
        }
    });

    tracing::info!("Manual GC trigger requested");
    (
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"message": "GC triggered"})),
    )
        .into_response()
}

/// GET /admin/gc/status
///
/// Get garbage collection status.
///
/// # Response
///
/// ```json
/// {
///   "running": false,
///   "last_run": "2026-01-21T02:30:00Z",
///   "last_blobs_deleted": 5,
///   "last_bytes_freed": 1048576,
///   "pending_blobs": 3
/// }
/// ```
///
/// # For Rust Beginners
///
/// We read from shared state (Arc<RwLock<...>>):
///
/// ```rust,ignore
/// let guard = stats.read().await;  // Many readers allowed
/// let running = guard.running;
/// ```
///
/// The `read()` method returns a guard that automatically
/// releases the lock when dropped (RAII pattern).
async fn gc_status(State(state): State<AppState>) -> impl IntoResponse {
    // Read GC stats
    let stats_guard = state.gc_stats.read().await;

    // Get pending blob count
    let pending = match gc::pending_count(&state.db).await {
        Ok(count) => count,
        Err(e) => {
            tracing::warn!("Failed to get pending blob count: {}", e);
            0
        }
    };

    // Format last_run timestamp (Unix timestamp as string)
    // For production, consider using chrono crate for proper ISO 8601 formatting
    let last_run = stats_guard.last_run.map(|ts| ts.to_string());

    Json(GcStatus {
        running: stats_guard.running,
        last_run,
        last_blobs_deleted: stats_guard.last_blobs_deleted,
        last_bytes_freed: stats_guard.last_bytes_freed,
        pending_blobs: pending,
    })
    .into_response()
}
