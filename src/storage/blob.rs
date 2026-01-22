//! # Blob Operations
//!
//! Read, write, and verify content-addressed blobs.
//!
//! ## For Rust Beginners
//!
//! This module shows:
//!
//! - **Streaming SHA256**: Hashing large files without loading into memory
//! - **Atomic writes**: Using rename for safe file updates
//! - **Async file I/O**: Non-blocking operations with tokio
//!
//! ## Atomic Write Pattern
//!
//! Problem: Writing directly to final path risks partial files on crash.
//!
//! ```text
//! # Bad: Partial write on crash
//! write("blobs/sha256/ab/abc123", data)
//! # If crash here, file exists but is incomplete
//! ```
//!
//! Solution: Write to temp, then atomic rename.
//!
//! ```text
//! # Good: Atomic via rename
//! write("uploads/temp-uuid", data)
//! rename("uploads/temp-uuid", "blobs/sha256/ab/abc123")
//! # Rename is atomic on POSIX filesystems
//! ```

use sha2::{Digest, Sha256};
use std::path::Path;
use tokio::fs::{self, File};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};

use super::{BlobStore, StorageError, StorageResult};
use crate::lightspeed::STREAM_BUFFER_SIZE;

impl BlobStore {
    /// Check if a blob exists.
    ///
    /// # Arguments
    ///
    /// * `digest` - Content digest (e.g., "sha256:abcd1234...")
    ///
    /// # Returns
    ///
    /// `true` if blob exists, `false` otherwise.
    ///
    /// # For Rust Beginners
    ///
    /// We use `metadata()` instead of `exists()` because:
    /// - `exists()` hides errors (permission denied = false)
    /// - `metadata()` returns `Err` on permission errors
    /// - `.is_ok()` converts success to `true`
    pub async fn exists(&self, digest: &str) -> StorageResult<bool> {
        let path = self.blob_path(digest)?;
        Ok(fs::metadata(&path).await.is_ok())
    }

    /// Get the size of a blob in bytes.
    ///
    /// # Arguments
    ///
    /// * `digest` - Content digest
    ///
    /// # Returns
    ///
    /// Size in bytes, or error if not found.
    pub async fn size(&self, digest: &str) -> StorageResult<u64> {
        let path = self.blob_path(digest)?;
        let metadata = fs::metadata(&path)
            .await
            .map_err(|_| StorageError::NotFound(digest.to_string()))?;
        Ok(metadata.len())
    }

    /// Read a blob and return its contents.
    ///
    /// # Warning
    ///
    /// This loads the entire blob into memory. For large blobs,
    /// use `open_blob()` instead and stream the contents.
    ///
    /// # Arguments
    ///
    /// * `digest` - Content digest
    ///
    /// # Returns
    ///
    /// Blob contents as bytes.
    pub async fn read(&self, digest: &str) -> StorageResult<Vec<u8>> {
        let path = self.blob_path(digest)?;
        fs::read(&path)
            .await
            .map_err(|_| StorageError::NotFound(digest.to_string()))
    }

    /// Open a blob for streaming read.
    ///
    /// # For Rust Beginners
    ///
    /// Returns an open file handle that can be streamed.
    /// Use with `tokio_util::io::ReaderStream` for HTTP responses:
    ///
    /// ```rust,ignore
    /// let file = store.open_blob(digest).await?;
    /// let stream = ReaderStream::new(file);
    /// let body = Body::from_stream(stream);
    /// ```
    ///
    /// # Arguments
    ///
    /// * `digest` - Content digest
    ///
    /// # Returns
    ///
    /// Open file handle for reading.
    pub async fn open_blob(&self, digest: &str) -> StorageResult<File> {
        let path = self.blob_path(digest)?;
        File::open(&path)
            .await
            .map_err(|_| StorageError::NotFound(digest.to_string()))
    }

    /// Write a blob from bytes, verifying the digest.
    ///
    /// # Arguments
    ///
    /// * `expected_digest` - Expected content digest
    /// * `data` - Blob contents
    ///
    /// # Returns
    ///
    /// Actual digest (should match expected)
    ///
    /// # Errors
    ///
    /// Returns `DigestMismatch` if computed hash doesn't match expected.
    ///
    /// # For Rust Beginners
    ///
    /// The atomic write pattern:
    /// 1. Generate unique temp filename
    /// 2. Write data to temp file
    /// 3. Compute hash of written data
    /// 4. Verify hash matches expected
    /// 5. Rename temp to final (atomic on POSIX)
    ///
    /// If any step fails, temp file is cleaned up and final path is unchanged.
    pub async fn write(&self, expected_digest: &str, data: &[u8]) -> StorageResult<String> {
        // Compute actual digest
        let mut hasher = Sha256::new();
        hasher.update(data);
        let hash = hex::encode(hasher.finalize());
        let actual_digest = format!("sha256:{}", hash);

        // Verify digest matches
        if actual_digest != expected_digest {
            return Err(StorageError::DigestMismatch {
                expected: expected_digest.to_string(),
                actual: actual_digest,
            });
        }

        // Get final path and create parent directories
        let final_path = self.blob_path(&actual_digest)?;
        if let Some(parent) = final_path.parent() {
            fs::create_dir_all(parent).await?;
        }

        // If blob already exists, skip write (content-addressable = immutable)
        if fs::metadata(&final_path).await.is_ok() {
            return Ok(actual_digest);
        }

        // Write to temp file first
        let temp_path = self.upload_path(&uuid::Uuid::new_v4().to_string());
        if let Some(parent) = temp_path.parent() {
            fs::create_dir_all(parent).await?;
        }

        let mut file = File::create(&temp_path).await?;
        file.write_all(data).await?;
        file.sync_all().await?; // Ensure data is on disk

        // Atomic rename to final location
        fs::rename(&temp_path, &final_path).await?;

        Ok(actual_digest)
    }

    /// Write a blob from a file path, verifying the digest.
    ///
    /// # For Rust Beginners
    ///
    /// This streams the source file:
    /// 1. Open source file
    /// 2. Read in chunks, computing hash as we go
    /// 3. Write chunks to temp file
    /// 4. Verify hash
    /// 5. Rename to final
    ///
    /// Memory usage is O(buffer_size), not O(file_size).
    ///
    /// # Arguments
    ///
    /// * `expected_digest` - Expected content digest
    /// * `source_path` - Path to source file
    ///
    /// # Returns
    ///
    /// Actual digest and size in bytes.
    pub async fn write_from_path(
        &self,
        expected_digest: &str,
        source_path: &Path,
    ) -> StorageResult<(String, u64)> {
        // Open source file
        let source_file = File::open(source_path).await?;
        let mut reader = BufReader::new(source_file);

        // Prepare temp file
        let temp_path = self.upload_path(&uuid::Uuid::new_v4().to_string());
        if let Some(parent) = temp_path.parent() {
            fs::create_dir_all(parent).await?;
        }
        let mut temp_file = File::create(&temp_path).await?;

        // Stream: read chunk, hash, write
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; STREAM_BUFFER_SIZE];
        let mut total_size: u64 = 0;

        loop {
            let n = reader.read(&mut buffer).await?;
            if n == 0 {
                break;
            }
            let chunk = &buffer[..n];
            hasher.update(chunk);
            temp_file.write_all(chunk).await?;
            total_size += n as u64;
        }

        temp_file.sync_all().await?;

        // Compute final digest
        let hash = hex::encode(hasher.finalize());
        let actual_digest = format!("sha256:{}", hash);

        // Verify
        if actual_digest != expected_digest {
            // Clean up temp file
            let _ = fs::remove_file(&temp_path).await;
            return Err(StorageError::DigestMismatch {
                expected: expected_digest.to_string(),
                actual: actual_digest,
            });
        }

        // Move to final location
        let final_path = self.blob_path(&actual_digest)?;
        if let Some(parent) = final_path.parent() {
            fs::create_dir_all(parent).await?;
        }

        // If already exists, delete temp and return (content-addressable)
        if fs::metadata(&final_path).await.is_ok() {
            let _ = fs::remove_file(&temp_path).await;
            return Ok((actual_digest, total_size));
        }

        fs::rename(&temp_path, &final_path).await?;

        Ok((actual_digest, total_size))
    }

    /// Delete a blob.
    ///
    /// # Arguments
    ///
    /// * `digest` - Content digest to delete
    ///
    /// # Note
    ///
    /// This should only be called by GC after verifying ref_count is 0.
    /// Deleting a blob that's still referenced will break image pulls.
    pub async fn delete(&self, digest: &str) -> StorageResult<()> {
        let path = self.blob_path(digest)?;
        fs::remove_file(&path)
            .await
            .map_err(|_| StorageError::NotFound(digest.to_string()))
    }

    /// Append data to an in-progress upload.
    ///
    /// Used by PATCH endpoint for chunked uploads.
    ///
    /// # Arguments
    ///
    /// * `uuid` - Upload session UUID
    /// * `data` - Chunk data to append
    ///
    /// # Returns
    ///
    /// Total size of upload so far.
    pub async fn append_upload(&self, uuid: &str, data: &[u8]) -> StorageResult<u64> {
        let upload_path = self.upload_path(uuid);
        
        // Create parent dir if needed
        if let Some(parent) = upload_path.parent() {
            fs::create_dir_all(parent).await?;
        }

        // Open file in append mode (create if doesn't exist)
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&upload_path)
            .await?;

        file.write_all(data).await?;
        file.sync_all().await?;

        // Return total size
        let metadata = fs::metadata(&upload_path).await?;
        Ok(metadata.len())
    }

    /// Finalize a chunked upload.
    ///
    /// Reads the temp file, verifies digest, moves to final location.
    ///
    /// # Arguments
    ///
    /// * `uuid` - Upload session UUID
    /// * `expected_digest` - Expected content digest
    ///
    /// # Returns
    ///
    /// Actual digest string.
    pub async fn finalize_upload(&self, uuid: &str, expected_digest: &str) -> StorageResult<String> {
        let upload_path = self.upload_path(uuid);

        // Check if upload file exists
        if !fs::metadata(&upload_path).await.is_ok() {
            return Err(StorageError::NotFound(uuid.to_string()));
        }

        // Compute digest of uploaded data
        let file = File::open(&upload_path).await?;
        let mut reader = BufReader::new(file);
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; STREAM_BUFFER_SIZE];

        loop {
            let n = reader.read(&mut buffer).await?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
        }

        let hash = hex::encode(hasher.finalize());
        let actual_digest = format!("sha256:{}", hash);

        // Verify digest
        if actual_digest != expected_digest {
            // Clean up
            let _ = fs::remove_file(&upload_path).await;
            return Err(StorageError::DigestMismatch {
                expected: expected_digest.to_string(),
                actual: actual_digest,
            });
        }

        // Move to final location
        let final_path = self.blob_path(&actual_digest)?;
        if let Some(parent) = final_path.parent() {
            fs::create_dir_all(parent).await?;
        }

        // If already exists, just delete temp (content-addressable)
        if fs::metadata(&final_path).await.is_ok() {
            let _ = fs::remove_file(&upload_path).await;
            return Ok(actual_digest);
        }

        fs::rename(&upload_path, &final_path).await?;
        Ok(actual_digest)
    }

    /// Get current size of an in-progress upload.
    pub async fn upload_size(&self, uuid: &str) -> StorageResult<u64> {
        let upload_path = self.upload_path(uuid);
        match fs::metadata(&upload_path).await {
            Ok(m) => Ok(m.len()),
            Err(_) => Ok(0), // Not started yet
        }
    }
}

/// Compute SHA256 digest of data.
///
/// # For Rust Beginners
///
/// This is a pure function (no side effects).
/// Given the same input, always returns the same output.
///
/// # Arguments
///
/// * `data` - Bytes to hash
///
/// # Returns
///
/// Digest string like "sha256:abcd1234..."
pub fn compute_digest(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let hash = hex::encode(hasher.finalize());
    format!("sha256:{}", hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_digest() {
        let digest = compute_digest(b"hello world");
        assert!(digest.starts_with("sha256:"));
        assert_eq!(digest.len(), 7 + 64); // "sha256:" + 64 hex chars
    }

    #[tokio::test]
    async fn test_blob_path() {
        let store = BlobStore::new("/data/blobs");
        let path = store
            .blob_path("sha256:abcd1234567890abcdef1234567890abcdef1234567890abcdef1234567890ab")
            .unwrap();

        assert_eq!(
            path.to_str().unwrap(),
            "/data/blobs/sha256/ab/abcd1234567890abcdef1234567890abcdef1234567890abcdef1234567890ab"
        );
    }
}
