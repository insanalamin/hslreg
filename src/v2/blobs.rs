//! # Blob Endpoints
//!
//! Implements blob (layer) operations:
//! - `HEAD /v2/{name}/blobs/{digest}` - Check existence
//! - `GET /v2/{name}/blobs/{digest}` - Download blob
//! - `POST /v2/{name}/blobs/uploads/` - Start upload
//! - `PUT /v2/{name}/blobs/uploads/{uuid}?digest=` - Complete upload
//!
//! ## For Rust Beginners
//!
//! This module shows:
//! - Path wildcards (`/*name`)
//! - Streaming responses
//! - Multipart uploads
//!
//! ## Upload Flow
//!
//! Docker supports two upload modes:
//!
//! ### Monolithic Upload
//! ```text
//! POST /v2/{name}/blobs/uploads/
//! → 202 Accepted, Location: /v2/{name}/blobs/uploads/{uuid}
//!
//! PUT /v2/{name}/blobs/uploads/{uuid}?digest=sha256:...
//! Body: <entire blob>
//! → 201 Created
//! ```
//!
//! ### Chunked Upload (for large blobs)
//! ```text
//! POST /v2/{name}/blobs/uploads/
//! → 202 Accepted, Location: /v2/{name}/blobs/uploads/{uuid}
//!
//! PATCH /v2/{name}/blobs/uploads/{uuid}
//! Content-Range: 0-1000
//! Body: <chunk 1>
//! → 202 Accepted
//!
//! PATCH /v2/{name}/blobs/uploads/{uuid}
//! Content-Range: 1001-2000
//! Body: <chunk 2>
//! → 202 Accepted
//!
//! PUT /v2/{name}/blobs/uploads/{uuid}?digest=sha256:...
//! → 201 Created
//! ```
//!
//! We implement monolithic first (simpler), chunked later (Phase 4).

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, head, post},
    Router,
};
use tokio_util::io::ReaderStream;
use tokio::io::AsyncWriteExt;
use tokio_stream::StreamExt;
use serde::Deserialize;

use crate::AppState;
use crate::storage::StorageError;

/// Create router for blob endpoints.
///
/// # For Rust Beginners
///
/// Note the route patterns (two segments for the repo name):
/// - `/:namespace/:repo/blobs/:digest` - Two path segments for the repo + digest
/// - `/:namespace/:repo/blobs/uploads/` - Trailing slash matters!
/// - `/:namespace/:repo/blobs/uploads/:uuid` - Upload session ID
///
/// The order matters - more specific routes should come first.
pub fn router() -> Router<AppState> {
    Router::new()
        // Check blob existence
        .route("/{namespace}/{repo}/blobs/{digest}", head(blob_head))
        // Download blob
        .route("/{namespace}/{repo}/blobs/{digest}", get(blob_get))
        // Delete blob
        .route("/{namespace}/{repo}/blobs/{digest}", axum::routing::delete(blob_delete))
        // Start upload
        .route("/{namespace}/{repo}/blobs/uploads/", post(upload_start))
        // Check upload status (Docker calls this before PATCH/PUT)
        .route("/{namespace}/{repo}/blobs/uploads/{uuid}", get(upload_status))
        // Chunked upload (PATCH to append data)
        .route("/{namespace}/{repo}/blobs/uploads/{uuid}", axum::routing::patch(upload_chunk))
        // Complete upload (PUT with ?digest=)
        .route("/{namespace}/{repo}/blobs/uploads/{uuid}", axum::routing::put(upload_complete))
}

/// Path parameters for blob operations.
///
/// # For Rust Beginners
///
/// This struct matches the path pattern `/:namespace/:repo/blobs/:digest`.
/// Axum extracts values from the URL into these fields.
#[derive(Debug, serde::Deserialize)]
pub struct BlobPath {
    /// Namespace (e.g., "insanalamin").
    pub namespace: String,
    /// Repository name (e.g., "blog").
    pub repo: String,
    /// Content digest (e.g., "sha256:abc123...").
    pub digest: String,
}

/// Path parameters for upload operations.
#[derive(Debug, serde::Deserialize)]
pub struct UploadPath {
    /// Namespace.
    pub namespace: String,
    /// Repository name.
    pub repo: String,
    /// Upload session UUID.
    pub uuid: String,
}

/// Path parameters for upload start.
#[derive(Debug, serde::Deserialize)]
pub struct UploadStartPath {
    /// Namespace.
    pub namespace: String,
    /// Repository name.
    pub repo: String,
}

/// HEAD /v2/{name}/blobs/{digest}
///
/// Check if a blob exists without downloading it.
///
/// # Response Headers
///
/// - `Content-Length`: Blob size in bytes
/// - `Docker-Content-Digest`: The digest (same as requested)
///
/// # Status Codes
///
/// - 200: Blob exists
/// - 404: Blob not found
async fn blob_head(
    State(state): State<AppState>,
    Path(params): Path<BlobPath>,
) -> impl IntoResponse {
    let digest = &params.digest;

    // Check if blob exists
    match state.store.exists(digest).await {
        Ok(true) => {
            // Get blob size
            match state.store.size(digest).await {
                Ok(size) => (
                    StatusCode::OK,
                    [
                        (header::CONTENT_LENGTH, size.to_string()),
                        (header::HeaderName::from_static("docker-content-digest"), digest.clone()),
                    ],
                    "",
                )
                    .into_response(),
                Err(_) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to get blob size",
                )
                    .into_response(),
            }
        }
        Ok(false) => (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"errors":[{"code":"BLOB_UNKNOWN","message":"blob unknown to registry"}]}"#,
        )
            .into_response(),
        Err(e) => {
            tracing::error!("Storage error checking blob: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response()
        }
    }
}

/// GET /v2/{name}/blobs/{digest}
///
/// Download a blob (layer).
///
/// # Response
///
/// - Body: Raw blob bytes (streamed)
/// - Content-Type: application/octet-stream
/// - Docker-Content-Digest: The digest
///
/// # For Rust Beginners
///
/// We stream the blob directly from disk to avoid loading
/// large files into memory. This is critical for multi-GB layers.
async fn blob_get(
    State(state): State<AppState>,
    Path(params): Path<BlobPath>,
) -> impl IntoResponse {
    let digest = &params.digest;

    // Open blob file for streaming
    let file = match state.store.open_blob(digest).await {
        Ok(f) => f,
        Err(StorageError::NotFound(_)) => {
            return (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"errors":[{"code":"BLOB_UNKNOWN","message":"blob unknown to registry"}]}"#,
            )
                .into_response();
        }
        Err(e) => {
            tracing::error!("Storage error opening blob: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response();
        }
    };

    // Get blob size for Content-Length header
    let size = match state.store.size(digest).await {
        Ok(s) => s,
        Err(_) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to get blob size",
            )
                .into_response();
        }
    };

    // Stream file to response
    let stream = ReaderStream::new(file);
    let body = Body::from_stream(stream);

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, size.to_string())
        .header(
            header::HeaderName::from_static("docker-content-digest"),
            digest.clone(),
        )
        .body(body)
        .unwrap()
        .into_response()
}

/// DELETE /v2/{name}/blobs/{digest}
///
/// Delete a blob.
///
/// # Behavior
///
/// This endpoint decrements the blob's `ref_count`. If `ref_count` reaches 0,
/// the blob is deleted from both filesystem and database. If `ref_count > 0`,
/// only the database record is updated (blob is still referenced by other manifests).
///
/// # Response
///
/// - 202 Accepted: Blob deleted or ref_count decremented
/// - 404 Not Found: Blob doesn't exist
///
/// # For Rust Beginners
///
/// Content-addressable storage means the same blob (same digest) can be
/// referenced by multiple images. We use reference counting to track usage:
///
/// ```text
/// Image A uses blob sha256:abc123 (ref_count = 1)
/// Image B also uses blob sha256:abc123 (ref_count = 2)
/// Delete Image A → ref_count = 1 (blob still needed by B)
/// Delete Image B → ref_count = 0 (blob can be GC'd)
/// ```
async fn blob_delete(
    State(state): State<AppState>,
    Path(params): Path<BlobPath>,
) -> impl IntoResponse {
    let digest = &params.digest;

    // Check if blob exists in database
    let blob: Option<(i64,)> = match sqlx::query_as(
        "SELECT ref_count FROM blobs WHERE digest = ?",
    )
    .bind(digest)
    .fetch_optional(&state.db)
    .await
    {
        Ok(b) => b,
        Err(e) => {
            tracing::error!("Database error checking blob: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response();
        }
    };

    let ref_count = match blob {
        Some((count,)) => count,
        None => {
            return (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"errors":[{"code":"BLOB_UNKNOWN","message":"blob unknown to registry"}]}"#,
            )
                .into_response();
        }
    };

    // Decrement ref_count
    let new_count = ref_count.saturating_sub(1);

    if new_count == 0 {
        // Delete from filesystem
        if let Err(e) = state.store.delete(digest).await {
            tracing::warn!("Failed to delete blob {} from filesystem: {}", digest, e);
            // Continue to delete from DB anyway
        }

        // Delete from database
        match sqlx::query("DELETE FROM blobs WHERE digest = ?")
            .bind(digest)
            .execute(&state.db)
            .await
        {
            Ok(_) => {
                tracing::info!("Deleted blob: {}", digest);
            }
            Err(e) => {
                tracing::error!("Database error deleting blob: {}", e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to delete blob",
                )
                    .into_response();
            }
        }
    } else {
        // Update ref_count
        match sqlx::query("UPDATE blobs SET ref_count = ? WHERE digest = ?")
            .bind(new_count)
            .bind(digest)
            .execute(&state.db)
            .await
        {
            Ok(_) => {
                tracing::debug!("Decremented ref_count for blob {}: {} -> {}", digest, ref_count, new_count);
            }
            Err(e) => {
                tracing::error!("Database error updating blob ref_count: {}", e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to update blob",
                )
                    .into_response();
            }
        }
    }

    // Return 202 Accepted (Docker Registry V2 spec)
    StatusCode::ACCEPTED.into_response()
}

/// POST /v2/{name}/blobs/uploads/
///
/// Start a new blob upload session.
///
/// # Response
///
/// - 202 Accepted
/// - Location: /v2/{name}/blobs/uploads/{uuid}
/// - Docker-Upload-UUID: {uuid}
///
/// # For Rust Beginners
///
/// The `Location` header tells the client where to send the blob data.
/// The `uuid` is a unique identifier for this upload session.
///
/// We create an upload record in the database to track the session.
async fn upload_start(
    State(state): State<AppState>,
    Path(params): Path<UploadStartPath>,
) -> impl IntoResponse {
    // Reconstruct "namespace/repo" from path segments
    let name = format!("{}/{}", params.namespace, params.repo);

    // Parse namespace/repo from name (e.g., "insanalamin/blog")
    let (namespace_name, repo_name) = match name.split_once('/') {
        Some((ns, repo)) => (ns, repo),
        None => {
            return (
                StatusCode::BAD_REQUEST,
                "invalid repository name format (expected namespace/repo)",
            )
                .into_response();
        }
    };

    // Get or create namespace and repository
    let repo_id = match get_or_create_repo(&state.db, namespace_name, repo_name).await {
        Ok(id) => id,
        Err(e) => {
            tracing::error!("Failed to get/create repo: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to initialize repository",
            )
                .into_response();
        }
    };

    // Generate upload UUID
    let uuid = uuid::Uuid::new_v4().to_string();

    tracing::info!("[UPLOAD_START] repo={}, uuid={}", name, uuid);

    // Create upload record in database
    if let Err(e) = sqlx::query(
        "INSERT INTO uploads (uuid, repo_id, state) VALUES (?, ?, 'uploading')",
    )
    .bind(&uuid)
    .bind(repo_id)
    .execute(&state.db)
    .await
    {
        tracing::error!("[UPLOAD_START] Failed to create upload record: repo={}, uuid={}, error={}", name, uuid, e);
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to create upload session",
        )
            .into_response();
    }

    // Build Location header
    let location = format!("/v2/{}/blobs/uploads/{}", name, uuid);
    
    tracing::info!("[UPLOAD_START] Session created: repo={}, uuid={}, location={}", name, uuid, location);

    (
        StatusCode::ACCEPTED,
        [
            (header::LOCATION, location),
            (header::HeaderName::from_static("docker-upload-uuid"), uuid),
            (header::HeaderName::from_static("range"), "0-0".to_string()),
        ],
        "",
    )
        .into_response()
}

/// GET /v2/{name}/blobs/uploads/{uuid}
///
/// Get upload status. Docker calls this to check progress before PATCH/PUT.
///
/// # Response
///
/// - 204 No Content
/// - Range: 0-<offset>
/// - Docker-Upload-UUID: <uuid>
async fn upload_status(
    State(state): State<AppState>,
    Path(params): Path<UploadPath>,
) -> impl IntoResponse {
    let uuid = &params.uuid;
    let name = format!("{}/{}", params.namespace, params.repo);

    tracing::debug!("[UPLOAD_STATUS] Checking status: repo={}, uuid={}", name, uuid);

    // Check upload session exists
    let upload: Option<(i64,)> = match sqlx::query_as(
        "SELECT repo_id FROM uploads WHERE uuid = ? AND state = 'uploading'",
    )
    .bind(uuid)
    .fetch_optional(&state.db)
    .await
    {
        Ok(u) => u,
        Err(e) => {
            tracing::error!("[UPLOAD_STATUS] Database error: repo={}, uuid={}, error={}", name, uuid, e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response();
        }
    };

    if upload.is_none() {
        tracing::warn!("[UPLOAD_STATUS] Session not found: repo={}, uuid={}", name, uuid);
        return (
            StatusCode::NOT_FOUND,
            "upload session not found",
        )
            .into_response();
    }

    // Get current upload size
    let current_size = match state.store.upload_size(uuid).await {
        Ok(s) => s,
        Err(_) => 0,
    };
    
    tracing::debug!("[UPLOAD_STATUS] Current size: repo={}, uuid={}, size={} bytes ({:.2} MB)", 
        name, uuid, current_size, current_size as f64 / 1_000_000.0);

    let location = format!("/v2/{}/blobs/uploads/{}", name, uuid);
    let range = if current_size > 0 {
        format!("0-{}", current_size - 1)
    } else {
        "0-0".to_string()
    };

    (
        StatusCode::NO_CONTENT,
        [
            (header::LOCATION, location),
            (header::HeaderName::from_static("range"), range),
            (header::HeaderName::from_static("docker-upload-uuid"), uuid.clone()),
            (header::CONTENT_LENGTH, "0".to_string()),
        ],
        "",
    )
        .into_response()
}

/// PATCH /v2/{name}/blobs/uploads/{uuid}
///
/// Upload a chunk of blob data.
///
/// # Response
///
/// - 202 Accepted
/// - Location: /v2/{name}/blobs/uploads/{uuid}
/// - Range: 0-<current_size>
///
/// Docker uploads data in chunks via PATCH, then finalizes with PUT.
async fn upload_chunk(
    State(state): State<AppState>,
    Path(params): Path<UploadPath>,
    body: Body,
) -> impl IntoResponse {
    let uuid = &params.uuid;
    let name = format!("{}/{}", params.namespace, params.repo);

    // Check upload session exists
    let upload: Option<(i64,)> = match sqlx::query_as(
        "SELECT repo_id FROM uploads WHERE uuid = ? AND state = 'uploading'",
    )
    .bind(uuid)
    .fetch_optional(&state.db)
    .await
    {
        Ok(u) => u,
        Err(e) => {
            tracing::error!("Database error checking upload: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response();
        }
    };

    if upload.is_none() {
        tracing::warn!("[UPLOAD_CHUNK] Session not found: repo={}, uuid={}", name, uuid);
        return (
            StatusCode::NOT_FOUND,
            "upload session not found or already completed",
        )
            .into_response();
    }

    // Get existing size before chunk
    let size_before = match state.store.upload_size(uuid).await {
        Ok(s) => s,
        Err(_) => 0,
    };
    
    tracing::info!("[UPLOAD_CHUNK] Starting chunk upload: repo={}, uuid={}, size_before={} bytes ({:.2} MB)", 
        name, uuid, size_before, size_before as f64 / 1_000_000.0);

    // Stream body directly to disk (don't load entire chunk into memory)
    // For large layers, Docker may send large chunks that exceed memory limits
    let upload_path = state.store.upload_path(uuid);
    
    // Create parent dir if needed
    if let Some(parent) = upload_path.parent() {
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            tracing::error!("[UPLOAD_CHUNK] Failed to create upload directory: repo={}, uuid={}, error={}", name, uuid, e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to create upload directory",
            )
                .into_response();
        }
    }

    // Open file in append mode
    let mut file = match tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&upload_path)
        .await
    {
        Ok(f) => f,
        Err(e) => {
            tracing::error!("[UPLOAD_CHUNK] Failed to open upload file: repo={}, uuid={}, path={:?}, error={}", 
                name, uuid, upload_path, e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to open upload file",
            )
                .into_response();
        }
    };

    // Stream body to file in chunks
    let mut stream = body.into_data_stream();
    let mut bytes_written = 0u64;
    let mut chunk_count = 0u64;

    while let Some(chunk_result) = stream.next().await {
        let chunk = match chunk_result {
            Ok(bytes) => bytes,
            Err(e) => {
                tracing::error!("[UPLOAD_CHUNK] Failed to read chunk from stream: repo={}, uuid={}, bytes_written={}, error={}", 
                    name, uuid, bytes_written, e);
                return (
                    StatusCode::BAD_REQUEST,
                    "failed to read request body",
                )
                    .into_response();
            }
        };

        if chunk.is_empty() {
            continue; // Skip empty chunks
        }

        chunk_count += 1;
        let chunk_size = chunk.len() as u64;
        bytes_written += chunk_size;
        
        tracing::debug!("[UPLOAD_CHUNK] Writing chunk {}: repo={}, uuid={}, chunk_size={} bytes, total_written={} bytes ({:.2} MB)", 
            chunk_count, name, uuid, chunk_size, bytes_written, bytes_written as f64 / 1_000_000.0);
        
        if let Err(e) = file.write_all(&chunk).await {
            tracing::error!("[UPLOAD_CHUNK] Failed to write chunk to disk: repo={}, uuid={}, bytes_written={}, chunk_count={}, error={}", 
                name, uuid, bytes_written, chunk_count, e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to write chunk",
            )
                .into_response();
        }
    }

    tracing::info!("[UPLOAD_CHUNK] Finished streaming: repo={}, uuid={}, chunks={}, bytes_written={} bytes ({:.2} MB)", 
        name, uuid, chunk_count, bytes_written, bytes_written as f64 / 1_000_000.0);

    // Sync to disk before closing file
    if let Err(e) = file.sync_all().await {
        tracing::error!("[UPLOAD_CHUNK] Failed to sync upload file: repo={}, uuid={}, error={}", name, uuid, e);
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to sync upload file",
        )
            .into_response();
    }

    // Drop file handle before getting metadata
    drop(file);

    // Get final size
    let total_size = match tokio::fs::metadata(&upload_path).await {
        Ok(m) => m.len(),
        Err(e) => {
            tracing::error!("[UPLOAD_CHUNK] Failed to get upload file size: repo={}, uuid={}, error={}", name, uuid, e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to get upload size",
            )
                .into_response();
        }
    };

    tracing::info!("[UPLOAD_CHUNK] Chunk upload complete: repo={}, uuid={}, chunk_bytes={}, total_size={} bytes ({:.2} MB)", 
        name, uuid, bytes_written, total_size, total_size as f64 / 1_000_000.0);

    // Build response
    let location = format!("/v2/{}/blobs/uploads/{}", name, uuid);
    let range = format!("0-{}", total_size.saturating_sub(1));

    (
        StatusCode::ACCEPTED,
        [
            (header::LOCATION, location),
            (header::HeaderName::from_static("docker-upload-uuid"), uuid.clone()),
            (header::HeaderName::from_static("range"), range),
        ],
        "",
    )
        .into_response()
}

/// Query parameters for upload complete.
#[derive(Debug, Deserialize)]
pub struct UploadCompleteQuery {
    /// Expected digest of the blob.
    pub digest: String,
}

/// PUT /v2/{name}/blobs/uploads/{uuid}?digest=sha256:...
///
/// Complete a blob upload.
///
/// # Request
///
/// - Body: Blob data (monolithic upload)
/// - Query: `digest=sha256:...` (expected digest)
///
/// # Response
///
/// - 201 Created
/// - Location: /v2/{name}/blobs/{digest}
/// - Docker-Content-Digest: {digest}
///
/// # Verification
///
/// We compute SHA256 of received data and verify it matches
/// the provided digest. If not, return 400 Bad Request.
async fn upload_complete(
    State(state): State<AppState>,
    Path(params): Path<UploadPath>,
    Query(query): Query<UploadCompleteQuery>,
    body: Body,
) -> impl IntoResponse {
    // Reconstruct "namespace/repo" from path segments
    let name = format!("{}/{}", params.namespace, params.repo);
    let uuid = &params.uuid;
    let expected_digest = &query.digest;

    tracing::info!("[UPLOAD_COMPLETE] Starting finalization: repo={}, uuid={}, expected_digest={}", 
        name, uuid, expected_digest);

    // Validate digest format
    if !expected_digest.starts_with("sha256:") || expected_digest.len() != 71 {
        tracing::error!("[UPLOAD_COMPLETE] Invalid digest format: repo={}, uuid={}, digest={}", name, uuid, expected_digest);
        return (
            StatusCode::BAD_REQUEST,
            "invalid digest format (expected sha256:...)",
        )
            .into_response();
    }

    // Check upload session exists
    let upload: Option<(i64,)> = match sqlx::query_as(
        "SELECT repo_id FROM uploads WHERE uuid = ? AND state = 'uploading'",
    )
    .bind(uuid)
    .fetch_optional(&state.db)
    .await
    {
        Ok(u) => u,
        Err(e) => {
            tracing::error!("[UPLOAD_COMPLETE] Database error: repo={}, uuid={}, error={}", name, uuid, e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response();
        }
    };

    let _repo_id = match upload {
        Some((id,)) => id,
        None => {
            tracing::warn!("[UPLOAD_COMPLETE] Session not found: repo={}, uuid={}", name, uuid);
            return (
                StatusCode::NOT_FOUND,
                "upload session not found or already completed",
            )
                .into_response();
        }
    };

    // Check if we have chunked data already uploaded
    let existing_size = match state.store.upload_size(uuid).await {
        Ok(s) => s,
        Err(_) => 0,
    };
    
    tracing::info!("[UPLOAD_COMPLETE] Existing upload size: repo={}, uuid={}, size={} bytes ({:.2} MB)", 
        name, uuid, existing_size, existing_size as f64 / 1_000_000.0);

    // Stream body to file if not empty (for monolithic or final chunk)
    let mut stream = body.into_data_stream();
    let mut has_body_data = false;
    
    // Check if body has data by peeking first chunk
    let mut first_chunk_opt = stream.next().await;
    
    if let Some(Ok(chunk)) = first_chunk_opt.as_ref() {
        if !chunk.is_empty() {
            has_body_data = true;
            tracing::info!("[UPLOAD_COMPLETE] Body has data (monolithic or final chunk): repo={}, uuid={}, first_chunk_size={} bytes", 
                name, uuid, chunk.len());
            
            // Stream all chunks to file
            let upload_path = state.store.upload_path(uuid);
            
            // Create parent dir if needed
            if let Some(parent) = upload_path.parent() {
                if let Err(e) = tokio::fs::create_dir_all(parent).await {
                    tracing::error!("[UPLOAD_COMPLETE] Failed to create upload directory: repo={}, uuid={}, error={}", name, uuid, e);
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "failed to create upload directory",
                    )
                        .into_response();
                }
            }

            // Open file in append mode
            let mut file = match tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&upload_path)
                .await
            {
                Ok(f) => f,
                Err(e) => {
                    tracing::error!("[UPLOAD_COMPLETE] Failed to open upload file: repo={}, uuid={}, path={:?}, error={}", 
                        name, uuid, upload_path, e);
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "failed to open upload file",
                    )
                        .into_response();
                }
            };

            let mut put_bytes_written = 0u64;
            let mut put_chunk_count = 0u64;

            // Write first chunk
            if let Some(Ok(chunk)) = first_chunk_opt.take() {
                put_chunk_count += 1;
                put_bytes_written += chunk.len() as u64;
                tracing::debug!("[UPLOAD_COMPLETE] Writing first chunk: repo={}, uuid={}, chunk_size={} bytes", 
                    name, uuid, chunk.len());
                if let Err(e) = file.write_all(&chunk).await {
                    tracing::error!("[UPLOAD_COMPLETE] Failed to write first chunk: repo={}, uuid={}, error={}", name, uuid, e);
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "failed to write chunk",
                    )
                        .into_response();
                }
            }

            // Stream remaining chunks
            while let Some(chunk_result) = stream.next().await {
                let chunk = match chunk_result {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        tracing::error!("[UPLOAD_COMPLETE] Failed to read chunk: repo={}, uuid={}, bytes_written={}, error={}", 
                            name, uuid, put_bytes_written, e);
                        return (
                            StatusCode::BAD_REQUEST,
                            "failed to read request body",
                        )
                            .into_response();
                    }
                };

                if !chunk.is_empty() {
                    put_chunk_count += 1;
                    put_bytes_written += chunk.len() as u64;
                    tracing::debug!("[UPLOAD_COMPLETE] Writing chunk {}: repo={}, uuid={}, chunk_size={} bytes, total={} bytes ({:.2} MB)", 
                        put_chunk_count, name, uuid, chunk.len(), put_bytes_written, put_bytes_written as f64 / 1_000_000.0);
                }

                if let Err(e) = file.write_all(&chunk).await {
                    tracing::error!("[UPLOAD_COMPLETE] Failed to write chunk: repo={}, uuid={}, bytes_written={}, error={}", 
                        name, uuid, put_bytes_written, e);
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "failed to write chunk",
                    )
                        .into_response();
                }
            }

            tracing::info!("[UPLOAD_COMPLETE] Finished streaming PUT body: repo={}, uuid={}, chunks={}, bytes_written={} bytes ({:.2} MB)", 
                name, uuid, put_chunk_count, put_bytes_written, put_bytes_written as f64 / 1_000_000.0);

            // Sync to disk
            if let Err(e) = file.sync_all().await {
                tracing::error!("[UPLOAD_COMPLETE] Failed to sync upload file: repo={}, uuid={}, error={}", name, uuid, e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to sync upload file",
                )
                    .into_response();
            }
        }
    }

    let actual_digest = if existing_size > 0 {
        // Chunked upload: data already in temp file (possibly with final chunk appended)
        tracing::info!("[UPLOAD_COMPLETE] Finalizing chunked upload: repo={}, uuid={}, existing_size={} bytes ({:.2} MB), expected_digest={}", 
            name, uuid, existing_size, existing_size as f64 / 1_000_000.0, expected_digest);
        
        // Finalize from temp file
        match state.store.finalize_upload(uuid, expected_digest).await {
            Ok(d) => {
                tracing::info!("[UPLOAD_COMPLETE] Chunked upload finalized successfully: repo={}, uuid={}, digest={}", name, uuid, d);
                d
            },
            Err(StorageError::DigestMismatch { expected, actual }) => {
                tracing::error!("[UPLOAD_COMPLETE] Digest mismatch: repo={}, uuid={}, expected={}, actual={}", 
                    name, uuid, expected, actual);
                return (
                    StatusCode::BAD_REQUEST,
                    format!("digest mismatch: expected {}, got {}", expected, actual),
                )
                    .into_response();
            }
            Err(e) => {
                tracing::error!("[UPLOAD_COMPLETE] Storage error finalizing chunked upload: repo={}, uuid={}, error={}", name, uuid, e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to finalize upload",
                )
                    .into_response();
            }
        }
    } else if has_body_data {
        // Monolithic upload: all data was streamed to temp file, now finalize it
        tracing::info!("[UPLOAD_COMPLETE] Finalizing monolithic upload: repo={}, uuid={}, expected_digest={}", 
            name, uuid, expected_digest);
        
        match state.store.finalize_upload(uuid, expected_digest).await {
            Ok(d) => {
                tracing::info!("[UPLOAD_COMPLETE] Monolithic upload finalized successfully: repo={}, uuid={}, digest={}", name, uuid, d);
                d
            },
            Err(StorageError::DigestMismatch { expected, actual }) => {
                tracing::error!("[UPLOAD_COMPLETE] Digest mismatch: repo={}, uuid={}, expected={}, actual={}", 
                    name, uuid, expected, actual);
                return (
                    StatusCode::BAD_REQUEST,
                    format!("digest mismatch: expected {}, got {}", expected, actual),
                )
                    .into_response();
            }
            Err(e) => {
                tracing::error!("[UPLOAD_COMPLETE] Storage error finalizing monolithic upload: repo={}, uuid={}, error={}", name, uuid, e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to finalize upload",
                )
                    .into_response();
            }
        }
    } else {
        // Empty body and no existing upload - invalid request
        tracing::error!("[UPLOAD_COMPLETE] No data provided: repo={}, uuid={}, existing_size={}, has_body_data={}", 
            name, uuid, existing_size, has_body_data);
        return (
            StatusCode::BAD_REQUEST,
            "no data provided",
        )
            .into_response();
    };

    // Get blob size
    let blob_size = match state.store.size(&actual_digest).await {
        Ok(s) => s as i64,
        Err(_) => 0,
    };
    
    tracing::info!("[UPLOAD_COMPLETE] Blob size: repo={}, uuid={}, digest={}, size={} bytes ({:.2} MB)", 
        name, uuid, actual_digest, blob_size, blob_size as f64 / 1_000_000.0);
    
    if let Err(e) = sqlx::query(
        "INSERT INTO blobs (digest, size, ref_count) VALUES (?, ?, 1)
         ON CONFLICT(digest) DO UPDATE SET ref_count = ref_count + 1",
    )
    .bind(&actual_digest)
    .bind(blob_size)
    .execute(&state.db)
    .await
    {
        tracing::error!("[UPLOAD_COMPLETE] Failed to update blob record: repo={}, uuid={}, digest={}, error={}", 
            name, uuid, actual_digest, e);
        // Continue anyway - blob is stored, just DB record failed
    }

    // Delete upload record
    if let Err(e) = sqlx::query("DELETE FROM uploads WHERE uuid = ?")
        .bind(uuid)
        .execute(&state.db)
        .await
    {
        tracing::warn!("[UPLOAD_COMPLETE] Failed to delete upload record: repo={}, uuid={}, error={}", name, uuid, e);
    } else {
        tracing::debug!("[UPLOAD_COMPLETE] Upload record deleted: repo={}, uuid={}", name, uuid);
    }

    // Build response
    let location = format!("/v2/{}/blobs/{}", name, actual_digest);
    
    tracing::info!("[UPLOAD_COMPLETE] Upload complete: repo={}, uuid={}, digest={}, size={} bytes ({:.2} MB), location={}", 
        name, uuid, actual_digest, blob_size, blob_size as f64 / 1_000_000.0, location);

    (
        StatusCode::CREATED,
        [
            (header::LOCATION, location),
            (
                header::HeaderName::from_static("docker-content-digest"),
                actual_digest,
            ),
        ],
        "",
    )
        .into_response()
}

/// Get or create namespace and repository.
///
/// Returns repository ID for use in upload records.
async fn get_or_create_repo(
    db: &sqlx::SqlitePool,
    namespace_name: &str,
    repo_name: &str,
) -> anyhow::Result<i64> {
    // Get or create namespace (using admin user as owner for now)
    let namespace_id: i64 = match sqlx::query_as::<_, (i64,)>(
        "SELECT id FROM namespaces WHERE name = ?",
    )
    .bind(namespace_name)
    .fetch_optional(db)
    .await?
    {
        Some((id,)) => id,
        None => {
            // Get admin user ID
            let admin_id: (i64,) = sqlx::query_as(
                "SELECT id FROM users WHERE is_admin = 1 LIMIT 1",
            )
            .fetch_one(db)
            .await?;

            // Create namespace
            let result = sqlx::query(
                "INSERT INTO namespaces (name, owner_id) VALUES (?, ?)",
            )
            .bind(namespace_name)
            .bind(admin_id.0)
            .execute(db)
            .await?;

            result.last_insert_rowid()
        }
    };

    // Get or create repository
    let repo_id: i64 = match sqlx::query_as::<_, (i64,)>(
        "SELECT id FROM repositories WHERE namespace_id = ? AND name = ?",
    )
    .bind(namespace_id)
    .bind(repo_name)
    .fetch_optional(db)
    .await?
    {
        Some((id,)) => id,
        None => {
            let result = sqlx::query(
                "INSERT INTO repositories (namespace_id, name) VALUES (?, ?)",
            )
            .bind(namespace_id)
            .bind(repo_name)
            .execute(db)
            .await?;

            result.last_insert_rowid()
        }
    };

    Ok(repo_id)
}
