//! # Lightspeed Module - Performance Optimization Layer
//!
//! This module contains all performance optimizations for the registry.
//! Each submodule addresses a specific optimization domain.
//!
//! ## Philosophy
//!
//! ```text
//! "Premature optimization is the root of all evil" - Knuth
//! "But measured optimization is engineering excellence" - Us
//! ```
//!
//! All optimizations here are:
//! 1. **Measured** - Benchmarked before/after
//! 2. **Justified** - Solves a real bottleneck
//! 3. **Documented** - Explains the tradeoff
//!
//! ## Architecture
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────┐
//! │                     Request Path                             │
//! └─────────────────────────┬───────────────────────────────────┘
//!                           ▼
//! ┌─────────────────────────────────────────────────────────────┐
//! │  Lightspeed Optimizations                                    │
//! │  ┌──────────┐ ┌──────────┐ ┌──────────┐ ┌──────────┐       │
//! │  │ Caching  │ │ Streaming│ │ Pooling  │ │ Zero-Copy│       │
//! │  │          │ │          │ │          │ │          │       │
//! │  └──────────┘ └──────────┘ └──────────┘ └──────────┘       │
//! └─────────────────────────────────────────────────────────────┘
//! ```
//!
//! ## Optimization Categories
//!
//! | Category | Module | Impact | Status |
//! |----------|--------|--------|--------|
//! | Memory Caching | [`cache`] | Hot path | 🔲 TODO |
//! | Connection Pooling | [`pool`] | DB/IO | 🔲 TODO |
//! | Streaming IO | [`streaming`] | Large blobs | 🔲 TODO |
//! | Zero-Copy | [`zerocopy`] | Memory | 🔲 TODO |
//! | Compression | [`compress`] | Network | 🔲 TODO |
//! | Async Batching | [`batch`] | Throughput | 🔲 TODO |
//!
//! ## Registry-Specific Optimizations
//!
//! ### 1. Blob Streaming (Critical)
//!
//! Container images can be gigabytes. Never load entire blob into memory.
//!
//! ```rust,ignore
//! // ❌ BAD: Loads entire file into memory
//! let data = std::fs::read("blob.tar.gz")?;
//! Response::new(Body::from(data))
//!
//! // ✅ GOOD: Streams directly from disk
//! use tokio::fs::File;
//! use tokio_util::io::ReaderStream;
//!
//! let file = File::open("blob.tar.gz").await?;
//! let stream = ReaderStream::new(file);
//! Response::new(Body::from_stream(stream))
//! ```
//!
//! ### 2. Manifest Caching
//!
//! Manifests are small JSON, frequently accessed. Cache in memory.
//!
//! ```rust,ignore
//! use std::sync::Arc;
//! use tokio::sync::RwLock;
//! use std::collections::HashMap;
//!
//! /// LRU cache for manifests.
//! ///
//! /// # For Rust Beginners
//! ///
//! /// - `Arc` (Atomic Reference Count): Allows multiple owners across threads
//! /// - `RwLock`: Allows many readers OR one writer (not both)
//! /// - Combined: Thread-safe shared mutable state
//! pub struct ManifestCache {
//!     inner: Arc<RwLock<HashMap<String, CachedManifest>>>,
//!     max_size: usize,
//! }
//! ```
//!
//! ### 3. SQLite Connection Pooling
//!
//! SQLite is single-writer but multi-reader. Pool connections wisely.
//!
//! ```rust,ignore
//! use sqlx::sqlite::{SqlitePool, SqlitePoolOptions};
//!
//! /// Create optimized SQLite pool.
//! ///
//! /// # For Rust Beginners
//! ///
//! /// Connection pooling reuses database connections instead of
//! /// creating new ones per request. This saves TCP handshake,
//! /// authentication, and memory allocation overhead.
//! pub async fn create_pool(url: &str) -> Result<SqlitePool, sqlx::Error> {
//!     SqlitePoolOptions::new()
//!         .max_connections(5)  // SQLite: keep low due to locking
//!         .connect(url)
//!         .await
//! }
//! ```
//!
//! ### 4. Digest Computation (SHA256)
//!
//! Computing SHA256 of large blobs is CPU-intensive. Use streaming.
//!
//! ```rust,ignore
//! use sha2::{Sha256, Digest};
//! use tokio::io::AsyncReadExt;
//!
//! /// Compute SHA256 of file without loading into memory.
//! ///
//! /// Processes file in 64KB chunks to balance:
//! /// - Memory usage (lower = less RAM)
//! /// - Syscall overhead (higher = fewer read() calls)
//! pub async fn sha256_file(path: &Path) -> Result<String, io::Error> {
//!     let mut file = File::open(path).await?;
//!     let mut hasher = Sha256::new();
//!     let mut buffer = [0u8; 65536]; // 64KB chunks
//!     
//!     loop {
//!         let n = file.read(&mut buffer).await?;
//!         if n == 0 { break; }
//!         hasher.update(&buffer[..n]);
//!     }
//!     
//!     Ok(hex::encode(hasher.finalize()))
//! }
//! ```
//!
//! ### 5. HTTP/2 and Keep-Alive
//!
//! Docker client reuses connections. Ensure server supports this.
//!
//! ```rust,ignore
//! // Axum with hyper defaults support keep-alive
//! // No action needed, but document for awareness
//! ```
//!
//! ### 6. Response Compression
//!
//! Manifests and catalog responses compress well (JSON).
//!
//! ```rust,ignore
//! use tower_http::compression::CompressionLayer;
//!
//! let app = Router::new()
//!     .route("/v2/_catalog", get(catalog))
//!     .layer(CompressionLayer::new()); // gzip, br, deflate
//! ```
//!
//! ## Memory Management Patterns
//!
//! ### Arc vs Rc
//!
//! ```rust,ignore
//! use std::rc::Rc;      // Single-threaded reference counting
//! use std::sync::Arc;   // Multi-threaded (atomic) reference counting
//!
//! // In async Rust with Tokio, ALWAYS use Arc (tasks may move between threads)
//! let shared = Arc::new(MyData::new());
//! ```
//!
//! ### Mutex vs RwLock
//!
//! ```rust,ignore
//! use std::sync::Mutex;          // One accessor at a time
//! use tokio::sync::RwLock;       // Many readers OR one writer
//!
//! // Use RwLock when reads >> writes (e.g., caches)
//! // Use Mutex when writes are frequent or critical sections are short
//! ```
//!
//! ### Clone vs Arc::clone
//!
//! ```rust,ignore
//! let data = Arc::new(expensive_data);
//!
//! // Both are equivalent and cheap (just increments counter):
//! let a = data.clone();
//! let b = Arc::clone(&data);  // Preferred: explicit that it's cheap
//! ```
//!
//! ## Benchmarking Guide
//!
//! Before optimizing, measure. After optimizing, measure again.
//!
//! ```rust,ignore
//! // In Cargo.toml:
//! // [dev-dependencies]
//! // criterion = "0.5"
//!
//! // In benches/blob_read.rs:
//! use criterion::{criterion_group, criterion_main, Criterion};
//!
//! fn bench_blob_read(c: &mut Criterion) {
//!     c.bench_function("read_1mb_blob", |b| {
//!         b.iter(|| {
//!             // Your code here
//!         })
//!     });
//! }
//!
//! criterion_group!(benches, bench_blob_read);
//! criterion_main!(benches);
//! ```
//!
//! ## For Implementers (Lesser LLM Guide)
//!
//! When implementing an optimization:
//!
//! 1. **Identify bottleneck**: Use `tracing` spans to find slow paths
//! 2. **Create submodule**: `lightspeed/cache.rs`
//! 3. **Benchmark before**: Write criterion benchmark first
//! 4. **Implement optimization**: Keep it simple
//! 5. **Benchmark after**: Must show improvement
//! 6. **Document tradeoff**: Every optimization has a cost
//!
//! ```rust,ignore
//! /// In-memory manifest cache using LRU eviction.
//! ///
//! /// # Performance
//! /// - Benefit: Avoids SQLite query for hot manifests
//! /// - Cost: Memory usage (~1KB per cached manifest)
//! /// - Tradeoff: Stale reads possible for 1 TTL period
//! ///
//! /// # Benchmarks
//! /// - Before: 2.3ms per manifest GET (SQLite)
//! /// - After: 0.1ms per manifest GET (cached)
//! pub struct ManifestCache { ... }
//! ```

// ============================================================================
// SUBMODULES - Uncomment as implemented
// ============================================================================

// pub mod cache;
// pub mod pool;
// pub mod streaming;
// pub mod zerocopy;
// pub mod compress;
// pub mod batch;

// ============================================================================
// SHARED UTILITIES
// ============================================================================

/// Buffer size for streaming operations (64KB).
///
/// # For Rust Beginners
///
/// `pub const` declares a compile-time constant visible outside this module.
/// Unlike `static`, constants are inlined at each usage site (no memory address).
///
/// 64KB balances:
/// - Fewer syscalls (larger = better throughput)
/// - Less memory per concurrent request (smaller = more parallelism)
pub const STREAM_BUFFER_SIZE: usize = 65536;

/// Default cache TTL in seconds.
pub const DEFAULT_CACHE_TTL_SECS: u64 = 300; // 5 minutes

/// Maximum cached manifest size in bytes.
///
/// Manifests larger than this are not cached (rare edge case).
pub const MAX_CACHED_MANIFEST_SIZE: usize = 1024 * 1024; // 1MB
