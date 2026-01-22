//! # Garbage Collection Module
//!
//! Background task for cleaning up unreferenced blobs.
//!
//! ## For Rust Beginners
//!
//! This module demonstrates:
//!
//! - **Background tasks**: Long-running async work
//! - **Cron scheduling**: Running tasks on a schedule
//! - **Shared state**: Communicating between tasks
//!
//! ## Architecture
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────┐
//! │                      Main Task                               │
//! │  (handles HTTP requests)                                     │
//! └─────────────────────────────────────────────────────────────┘
//!                           │
//!                           │ spawn
//!                           ▼
//! ┌─────────────────────────────────────────────────────────────┐
//! │                    GC Scheduler                              │
//! │  (tokio-cron-scheduler)                                      │
//! │                                                              │
//! │  Every hour:                                                 │
//! │    1. Query blobs with ref_count = 0                        │
//! │    2. Delete each blob from filesystem                       │
//! │    3. Delete each blob from database                         │
//! │    4. Log statistics                                         │
//! └─────────────────────────────────────────────────────────────┘
//! ```
//!
//! ## Tokio Background Tasks
//!
//! In Tokio, we use `tokio::spawn` to run concurrent tasks:
//!
//! ```rust,ignore
//! // Spawn a background task
//! let handle = tokio::spawn(async move {
//!     // This runs concurrently with main task
//!     loop {
//!         do_gc().await;
//!         tokio::time::sleep(Duration::from_secs(3600)).await;
//!     }
//! });
//!
//! // Main task continues immediately
//! // handle.await would wait for task to finish
//! ```
//!
//! ## Cron Expression Format
//!
//! `tokio-cron-scheduler` uses 6-field cron:
//!
//! ```text
//! ┌───────────── second (0-59)
//! │ ┌───────────── minute (0-59)
//! │ │ ┌───────────── hour (0-23)
//! │ │ │ ┌───────────── day of month (1-31)
//! │ │ │ │ ┌───────────── month (1-12)
//! │ │ │ │ │ ┌───────────── day of week (0-6, Sun=0)
//! │ │ │ │ │ │
//! * * * * * *
//! ```
//!
//! Examples:
//! - `0 0 * * * *` → Every hour at minute 0
//! - `0 0 0 * * *` → Every day at midnight
//! - `0 */15 * * * *` → Every 15 minutes

use sqlx::SqlitePool;
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio_cron_scheduler::{Job, JobScheduler};

use crate::storage::BlobStore;

/// GC runtime statistics.
///
/// # For Rust Beginners
///
/// This struct tracks GC state across runs.
/// It's wrapped in `Arc<RwLock<...>>` for thread-safe access:
///
/// - `Arc`: Multiple tasks can hold a reference
/// - `RwLock`: Many readers OR one writer at a time
///
/// ```rust,ignore
/// let stats = Arc::new(RwLock::new(GcStats::default()));
///
/// // Read (many can read simultaneously)
/// let guard = stats.read().await;
/// println!("{}", guard.blobs_deleted);
///
/// // Write (exclusive access)
/// let mut guard = stats.write().await;
/// guard.blobs_deleted += 1;
/// ```
#[derive(Debug, Default, Clone)]
pub struct GcStats {
    /// Whether GC is currently running.
    pub running: bool,
    /// Last run timestamp (Unix seconds).
    pub last_run: Option<u64>,
    /// Blobs deleted in last run.
    pub last_blobs_deleted: u64,
    /// Bytes freed in last run.
    pub last_bytes_freed: u64,
}

/// Shared GC state type.
///
/// # For Rust Beginners
///
/// Type aliases make complex types more readable:
///
/// ```rust,ignore
/// // Without alias (verbose)
/// fn get_stats(stats: Arc<RwLock<GcStats>>) -> ...
///
/// // With alias (clear)
/// fn get_stats(stats: SharedGcStats) -> ...
/// ```
pub type SharedGcStats = Arc<RwLock<GcStats>>;

/// Start the GC scheduler.
///
/// # Arguments
///
/// * `cron` - Cron expression (e.g., "0 0 * * * *" for hourly)
/// * `db` - Database connection pool
/// * `store` - Blob storage
/// * `stats` - Shared statistics
///
/// # For Rust Beginners
///
/// This function spawns a background task that:
/// 1. Creates a cron scheduler
/// 2. Adds a job that runs the GC function
/// 3. Starts the scheduler
/// 4. Returns immediately (scheduler runs in background)
///
/// The `'static` lifetimes mean the data must live for the entire program.
/// This is why we use `Arc` - it ensures data isn't dropped while tasks use it.
pub async fn start_scheduler(
    cron: &str,
    db: SqlitePool,
    store: BlobStore,
    stats: SharedGcStats,
) -> anyhow::Result<()> {
    // Create scheduler
    let sched = JobScheduler::new().await?;

    // Clone for move into closure
    let db = db.clone();
    let store = store.clone();
    let stats = stats.clone();

    // Create job
    let job = Job::new_async(cron, move |_uuid, _lock| {
        // Clone again for each invocation
        let db = db.clone();
        let store = store.clone();
        let stats = stats.clone();

        Box::pin(async move {
            tracing::info!("Starting scheduled garbage collection");
            if let Err(e) = run_gc(&db, &store, &stats).await {
                tracing::error!("GC failed: {}", e);
            }
        })
    })?;

    sched.add(job).await?;
    sched.start().await?;

    tracing::info!("GC scheduler started with cron: {}", cron);
    Ok(())
}

/// Run garbage collection.
///
/// # Algorithm
///
/// 1. Set running = true
/// 2. Query blobs with ref_count = 0
/// 3. For each blob:
///    a. Delete from filesystem
///    b. Delete from database
///    c. Accumulate stats
/// 4. Update stats
/// 5. Set running = false
pub async fn run_gc(
    db: &SqlitePool,
    store: &BlobStore,
    stats: &SharedGcStats,
) -> anyhow::Result<()> {
    // Mark as running
    {
        let mut guard = stats.write().await;
        if guard.running {
            tracing::warn!("GC already running, skipping");
            return Ok(());
        }
        guard.running = true;
    }

    let mut blobs_deleted = 0u64;
    let mut bytes_freed = 0u64;

    // Query unreferenced blobs
    let unreferenced: Vec<(String, i64)> = sqlx::query_as(
        "SELECT digest, size FROM blobs WHERE ref_count = 0",
    )
    .fetch_all(db)
    .await?;

    tracing::info!("Found {} unreferenced blobs", unreferenced.len());

    // Delete each blob
    for (digest, size) in unreferenced {
        // Delete from filesystem
        if let Err(e) = store.delete(&digest).await {
            tracing::warn!("Failed to delete blob {}: {}", digest, e);
            continue;
        }

        // Delete from database
        if let Err(e) = sqlx::query("DELETE FROM blobs WHERE digest = ?")
            .bind(&digest)
            .execute(db)
            .await
        {
            tracing::warn!("Failed to delete blob record {}: {}", digest, e);
            continue;
        }

        blobs_deleted += 1;
        bytes_freed += size as u64;
    }

    // Update stats
    {
        let mut guard = stats.write().await;
        guard.running = false;
        guard.last_run = Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        );
        guard.last_blobs_deleted = blobs_deleted;
        guard.last_bytes_freed = bytes_freed;
    }

    tracing::info!(
        "GC complete: deleted {} blobs, freed {} bytes",
        blobs_deleted,
        bytes_freed
    );

    Ok(())
}

/// Get count of pending (unreferenced) blobs.
///
/// Used by status endpoint to show pending work.
pub async fn pending_count(db: &SqlitePool) -> anyhow::Result<u64> {
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM blobs WHERE ref_count = 0")
        .fetch_one(db)
        .await?;
    Ok(count as u64)
}
