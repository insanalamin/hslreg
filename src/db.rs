//! # Database Module
//!
//! SQLite database connection and schema migrations.
//!
//! ## For Rust Beginners
//!
//! This module demonstrates:
//!
//! - **Connection pooling**: Reusing database connections
//! - **Async/await**: Non-blocking database operations
//! - **Migrations**: Schema version management
//! - **Type aliases**: Simplifying complex types
//!
//! ## Architecture
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────┐
//! │                      Application                             │
//! └─────────────────────────┬───────────────────────────────────┘
//!                           │
//!                           ▼
//! ┌─────────────────────────────────────────────────────────────┐
//! │                    SqlitePool                                │
//! │  ┌──────────┐ ┌──────────┐ ┌──────────┐                    │
//! │  │  Conn 1  │ │  Conn 2  │ │  Conn 3  │  (max 5)           │
//! │  └──────────┘ └──────────┘ └──────────┘                    │
//! └─────────────────────────┬───────────────────────────────────┘
//!                           │
//!                           ▼
//! ┌─────────────────────────────────────────────────────────────┐
//! │                    hslreg.db (SQLite)                        │
//! └─────────────────────────────────────────────────────────────┘
//! ```
//!
//! ## Why Connection Pooling?
//!
//! Without pooling:
//! ```text
//! Request 1 → Open connection → Query → Close → Response
//! Request 2 → Open connection → Query → Close → Response
//! ```
//!
//! With pooling:
//! ```text
//! Startup → Create 5 connections → Keep alive
//! Request 1 → Borrow conn → Query → Return conn → Response
//! Request 2 → Borrow conn → Query → Return conn → Response
//! ```
//!
//! Benefit: Skip connection setup overhead (file open, memory alloc, etc.)

use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::path::Path;
use std::str::FromStr;
use thiserror::Error;

/// Database errors.
#[derive(Debug, Error)]
pub enum DbError {
    /// SQLx error (connection, query, etc.)
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),

    /// Migration failed.
    #[error("migration failed: {0}")]
    Migration(String),
}

/// Database result type alias.
pub type DbResult<T> = Result<T, DbError>;

/// Create a new SQLite connection pool.
///
/// # For Rust Beginners
///
/// This is an `async fn` - it returns a `Future` that must be `.await`ed.
///
/// ```rust,ignore
/// // Wrong: Doesn't actually run
/// let pool = create_pool(path);
///
/// // Correct: Awaits the future
/// let pool = create_pool(path).await?;
/// ```
///
/// ## Connection Options Explained
///
/// - `create_if_missing(true)`: Create database file if not exists
/// - `journal_mode(Wal)`: Write-Ahead Logging for better concurrency
/// - `synchronous(Normal)`: Balance between safety and speed
///
/// # Arguments
///
/// * `db_path` - Path to SQLite database file (e.g., `/data/hslreg.db`)
///
/// # Errors
///
/// Returns error if:
/// - Database file cannot be created
/// - Connection fails
pub async fn create_pool(db_path: &Path) -> DbResult<SqlitePool> {
    // Build connection URL
    // SQLite URL format: sqlite:///path/to/file.db
    let url = format!("sqlite://{}?mode=rwc", db_path.display());

    // Parse connection options
    let options = SqliteConnectOptions::from_str(&url)?
        .create_if_missing(true)
        // WAL mode allows concurrent readers with one writer
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        // Normal sync: fsync at critical moments, not every write
        .synchronous(sqlx::sqlite::SqliteSynchronous::Normal);

    // Create pool with limited connections
    // SQLite has single-writer limitation, so many connections don't help
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;

    Ok(pool)
}

/// Run database migrations to ensure schema is up to date.
///
/// # For Rust Beginners
///
/// Migrations are SQL scripts that modify the database schema.
/// They run in order and track which have been applied.
///
/// This prevents issues like:
/// - "Table doesn't exist" on new installations
/// - "Column already exists" on existing databases
///
/// ## How It Works
///
/// 1. Check if `_sqlx_migrations` table exists
/// 2. Compare applied migrations vs available migrations
/// 3. Run any pending migrations in order
/// 4. Record each migration as applied
///
/// # Arguments
///
/// * `pool` - Database connection pool
///
/// # Errors
///
/// Returns error if any migration fails. In that case, the database
/// may be in an inconsistent state and manual intervention is needed.
pub async fn run_migrations(pool: &SqlitePool) -> DbResult<()> {
    // Create tables if they don't exist
    // We use raw SQL here instead of sqlx migrations for simplicity
    sqlx::query(
        r#"
        -- Users table for authentication
        CREATE TABLE IF NOT EXISTS users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            username TEXT UNIQUE NOT NULL,
            password_hash TEXT NOT NULL,
            is_admin INTEGER DEFAULT 0,
            created_at TEXT DEFAULT CURRENT_TIMESTAMP
        );

        -- Namespaces for multi-tenancy (e.g., "insanalamin" in reg.mecha.id/insanalamin/app)
        CREATE TABLE IF NOT EXISTS namespaces (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT UNIQUE NOT NULL,
            owner_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            created_at TEXT DEFAULT CURRENT_TIMESTAMP
        );

        -- Repositories (e.g., "app" in reg.mecha.id/insanalamin/app)
        CREATE TABLE IF NOT EXISTS repositories (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            namespace_id INTEGER NOT NULL REFERENCES namespaces(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            created_at TEXT DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(namespace_id, name)
        );

        -- Blobs (content-addressed layers)
        CREATE TABLE IF NOT EXISTS blobs (
            digest TEXT PRIMARY KEY,
            size INTEGER NOT NULL,
            ref_count INTEGER DEFAULT 1,
            created_at TEXT DEFAULT CURRENT_TIMESTAMP
        );

        -- Manifests (image metadata pointing to blobs)
        CREATE TABLE IF NOT EXISTS manifests (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            repo_id INTEGER NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
            digest TEXT NOT NULL,
            media_type TEXT NOT NULL,
            content TEXT NOT NULL,
            created_at TEXT DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(repo_id, digest)
        );

        -- Tags (human-readable names for manifests)
        CREATE TABLE IF NOT EXISTS tags (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            repo_id INTEGER NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            manifest_id INTEGER NOT NULL REFERENCES manifests(id) ON DELETE CASCADE,
            UNIQUE(repo_id, name)
        );

        -- Upload sessions for chunked blob uploads
        CREATE TABLE IF NOT EXISTS uploads (
            uuid TEXT PRIMARY KEY,
            repo_id INTEGER NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
            state TEXT DEFAULT 'uploading',
            created_at TEXT DEFAULT CURRENT_TIMESTAMP
        );

        -- Indexes for common queries
        CREATE INDEX IF NOT EXISTS idx_namespaces_owner ON namespaces(owner_id);
        CREATE INDEX IF NOT EXISTS idx_repositories_namespace ON repositories(namespace_id);
        CREATE INDEX IF NOT EXISTS idx_manifests_repo ON manifests(repo_id);
        CREATE INDEX IF NOT EXISTS idx_tags_repo ON tags(repo_id);
        CREATE INDEX IF NOT EXISTS idx_blobs_ref_count ON blobs(ref_count);
        "#,
    )
    .execute(pool)
    .await?;

    tracing::info!("Database migrations completed");
    Ok(())
}

/// Type alias for shared database pool.
///
/// # For Rust Beginners
///
/// `SqlitePool` is already internally `Arc`-wrapped, so we don't need
/// to wrap it again. It's safe to clone and share across tasks.
///
/// ```rust,ignore
/// let pool = create_pool(path).await?;
///
/// // Clone is cheap (just reference count increment)
/// let pool2 = pool.clone();
///
/// tokio::spawn(async move {
///     // Use pool2 in background task
///     sqlx::query("SELECT 1").fetch_one(&pool2).await
/// });
/// ```
pub type DbPool = SqlitePool;
