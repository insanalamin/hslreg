//! # Storage Module
//!
//! Content-addressable blob storage on the filesystem.
//!
//! ## For Rust Beginners
//!
//! This module demonstrates:
//!
//! - **Content-addressable storage**: Files named by their content hash
//! - **Async file I/O**: Non-blocking file operations
//! - **Streaming**: Processing large files without loading into memory
//!
//! ## Content-Addressable Storage
//!
//! Traditional storage: Name → Content
//! ```text
//! /images/photo.jpg → <binary data>
//! ```
//!
//! Content-addressable: Hash(Content) → Content
//! ```text
//! /blobs/sha256/ab/abcd1234... → <binary data>
//! ```
//!
//! Benefits:
//! - **Deduplication**: Same content = same hash = stored once
//! - **Integrity**: Hash verifies content wasn't corrupted
//! - **Immutability**: Can't modify without changing the name
//!
//! ## Filesystem Layout
//!
//! ```text
//! /data/blobs/
//! └── sha256/
//!     ├── ab/                      # First 2 chars of digest
//!     │   ├── abcd1234...          # Full digest as filename
//!     │   └── ab9876fe...
//!     └── cd/
//!         └── cdef5678...
//! ```
//!
//! Why nested directories?
//! - Filesystems slow down with millions of files in one directory
//! - 2-char prefix = 256 subdirectories = ~4000 files each (for 1M blobs)
//!
//! ## Upload Flow
//!
//! ```text
//! 1. Client: POST /v2/{name}/blobs/uploads/
//!    Server: 202 + Location: /v2/{name}/blobs/uploads/{uuid}
//!
//! 2. Client: PUT /v2/{name}/blobs/uploads/{uuid}?digest=sha256:abc...
//!    Body: <blob data>
//!    Server: Writes to temp file, verifies hash, moves to final location
//!
//! 3. Server: 201 Created
//!    Location: /v2/{name}/blobs/sha256:abc...
//! ```

pub mod blob;

use std::path::{Path, PathBuf};
use thiserror::Error;

/// Storage errors.
#[derive(Debug, Error)]
pub enum StorageError {
    /// IO error (file not found, permission denied, etc.)
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// Blob not found.
    #[error("blob not found: {0}")]
    NotFound(String),

    /// Digest mismatch (content doesn't match expected hash).
    #[error("digest mismatch: expected {expected}, got {actual}")]
    DigestMismatch {
        /// Expected digest from client.
        expected: String,
        /// Actual digest computed from content.
        actual: String,
    },

    /// Invalid digest format.
    #[error("invalid digest format: {0}")]
    InvalidDigest(String),
}

/// Storage result type alias.
pub type StorageResult<T> = Result<T, StorageError>;

/// Blob storage manager.
///
/// # For Rust Beginners
///
/// This struct holds configuration for blob storage.
/// It doesn't hold any open file handles - those are opened per-operation.
///
/// `#[derive(Clone)]` is cheap because `PathBuf` is just a `Vec<u8>` (heap allocated).
#[derive(Debug, Clone)]
pub struct BlobStore {
    /// Root directory for blob storage.
    root: PathBuf,
}

impl BlobStore {
    /// Create a new blob store at the given path.
    ///
    /// # Arguments
    ///
    /// * `root` - Root directory for blob storage (e.g., `/data/blobs`)
    ///
    /// # For Rust Beginners
    ///
    /// `impl AsRef<Path>` accepts many path-like types:
    /// - `&str`: `BlobStore::new("/data/blobs")`
    /// - `String`: `BlobStore::new(my_string)`
    /// - `PathBuf`: `BlobStore::new(my_pathbuf)`
    /// - `&Path`: `BlobStore::new(my_path)`
    ///
    /// This flexibility is a Rust idiom for path-accepting functions.
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_path_buf(),
        }
    }

    /// Get the filesystem path for a digest.
    ///
    /// # Arguments
    ///
    /// * `digest` - Content digest (e.g., "sha256:abcd1234...")
    ///
    /// # Returns
    ///
    /// Path like `/data/blobs/sha256/ab/abcd1234...`
    ///
    /// # For Rust Beginners
    ///
    /// `PathBuf::join()` intelligently handles path separators:
    /// - On Unix: uses `/`
    /// - On Windows: uses `\`
    ///
    /// This makes code portable across operating systems.
    pub fn blob_path(&self, digest: &str) -> StorageResult<PathBuf> {
        // Parse "sha256:abcd1234..." format
        let (algo, hash) = digest
            .split_once(':')
            .ok_or_else(|| StorageError::InvalidDigest(digest.to_string()))?;

        // Validate algorithm (only sha256 supported)
        if algo != "sha256" {
            return Err(StorageError::InvalidDigest(format!(
                "unsupported algorithm: {}",
                algo
            )));
        }

        // Validate hash length (SHA256 = 64 hex chars)
        if hash.len() != 64 {
            return Err(StorageError::InvalidDigest(format!(
                "invalid hash length: {} (expected 64)",
                hash.len()
            )));
        }

        // Build path: /root/sha256/ab/abcd1234...
        let prefix = &hash[..2]; // First 2 chars for subdirectory
        let path = self.root.join(algo).join(prefix).join(hash);

        Ok(path)
    }

    /// Get path for upload staging directory.
    ///
    /// Uploads are staged in a temp directory before moving to final location.
    /// This ensures atomic writes (either complete or not present).
    pub fn upload_path(&self, uuid: &str) -> PathBuf {
        self.root.join("uploads").join(uuid)
    }

    /// Ensure storage directories exist.
    ///
    /// # For Rust Beginners
    ///
    /// `create_dir_all` is like `mkdir -p`:
    /// - Creates all parent directories if needed
    /// - Succeeds if directory already exists
    /// - Fails only on permission errors, etc.
    pub async fn init(&self) -> StorageResult<()> {
        tokio::fs::create_dir_all(&self.root).await?;
        tokio::fs::create_dir_all(self.root.join("sha256")).await?;
        tokio::fs::create_dir_all(self.root.join("uploads")).await?;
        Ok(())
    }
}
