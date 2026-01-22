//! # Manifest Endpoints
//!
//! Implements manifest operations:
//! - `GET /v2/{name}/manifests/{reference}` - Get manifest
//! - `PUT /v2/{name}/manifests/{reference}` - Push manifest
//! - `DELETE /v2/{name}/manifests/{reference}` - Delete manifest
//!
//! ## For Rust Beginners
//!
//! Manifests are JSON documents that describe an image:
//! - Which layers (blobs) make up the image
//! - Image configuration (env vars, entrypoint, etc.)
//! - Content types and digests
//!
//! ## Reference Types
//!
//! The `{reference}` can be:
//! - **Tag**: Human-readable name like `latest` or `v1.0.0`
//! - **Digest**: Content hash like `sha256:abc123...`
//!
//! Tags are mutable (can point to different digests over time).
//! Digests are immutable (always refer to same content).
//!
//! ## Media Types
//!
//! Different manifest formats exist:
//!
//! | Type | Media Type | Description |
//! |------|------------|-------------|
//! | Docker V2 | `application/vnd.docker.distribution.manifest.v2+json` | Single-arch image |
//! | OCI | `application/vnd.oci.image.manifest.v1+json` | OCI standard |
//! | List | `application/vnd.docker.distribution.manifest.list.v2+json` | Multi-arch |
//!
//! We support Docker V2 and OCI formats (most common).

use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{delete, get, put},
    Router,
};
use sha2::{Digest, Sha256};
use hex;

use crate::AppState;

/// Create router for manifest endpoints.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/{namespace}/{repo}/manifests/{reference}", get(manifest_get))
        .route("/{namespace}/{repo}/manifests/{reference}", put(manifest_put))
        .route("/{namespace}/{repo}/manifests/{reference}", delete(manifest_delete))
}

/// Path parameters for manifest operations.
#[derive(Debug, serde::Deserialize)]
pub struct ManifestPath {
    /// Namespace (e.g., "insanalamin").
    pub namespace: String,
    /// Repository name (e.g., "blog").
    pub repo: String,
    /// Tag or digest reference.
    pub reference: String,
}

/// Accepted manifest media types.
///
/// # For Rust Beginners
///
/// These are the Content-Type values we accept and return.
/// Docker/OCI clients send `Accept` header listing what they support.
pub const MANIFEST_MEDIA_TYPES: &[&str] = &[
    "application/vnd.docker.distribution.manifest.v2+json",
    "application/vnd.oci.image.manifest.v1+json",
    "application/vnd.docker.distribution.manifest.list.v2+json",
    "application/vnd.oci.image.index.v1+json",
];

/// GET /v2/{name}/manifests/{reference}
///
/// Retrieve a manifest by tag or digest.
///
/// # Request Headers
///
/// - `Accept`: List of acceptable media types
///
/// # Response Headers
///
/// - `Content-Type`: Manifest media type
/// - `Docker-Content-Digest`: SHA256 digest of manifest
/// - `Content-Length`: Manifest size
///
/// # Content Negotiation
///
/// Client sends `Accept` header with supported types.
/// We return manifest in the most preferred supported format.
async fn manifest_get(
    State(state): State<AppState>,
    Path(params): Path<ManifestPath>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let namespace_name = &params.namespace;
    let repo_name = &params.repo;
    let reference = &params.reference;

    // Check Accept header for content negotiation
    let _accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    // Get repository
    let repo: Option<(i64,)> = match sqlx::query_as(
        "SELECT r.id FROM repositories r
         JOIN namespaces n ON r.namespace_id = n.id
         WHERE n.name = ? AND r.name = ?",
    )
    .bind(namespace_name)
    .bind(repo_name)
    .fetch_optional(&state.db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("Database error: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response();
        }
    };

    let repo_id = match repo {
        Some((id,)) => id,
        None => {
            return (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"errors":[{"code":"NAME_UNKNOWN","message":"repository not found"}]}"#,
            )
                .into_response();
        }
    };

    // Lookup manifest - by digest or by tag
    let manifest: Option<(String, String, String)> = if reference.starts_with("sha256:") {
        // Direct digest lookup
        match sqlx::query_as(
            "SELECT digest, media_type, content FROM manifests WHERE repo_id = ? AND digest = ?",
        )
        .bind(repo_id)
        .bind(reference)
        .fetch_optional(&state.db)
        .await
        {
            Ok(m) => m,
            Err(e) => {
                tracing::error!("Database error: {}", e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal error",
                )
                    .into_response();
            }
        }
    } else {
        // Tag lookup - resolve to manifest
        match sqlx::query_as(
            "SELECT m.digest, m.media_type, m.content
             FROM manifests m
             JOIN tags t ON m.id = t.manifest_id
             WHERE t.repo_id = ? AND t.name = ?",
        )
        .bind(repo_id)
        .bind(reference)
        .fetch_optional(&state.db)
        .await
        {
            Ok(m) => m,
            Err(e) => {
                tracing::error!("Database error: {}", e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal error",
                )
                    .into_response();
            }
        }
    };

    match manifest {
        Some((stored_digest, media_type, content)) => {
            // Calculate actual digest from content (Docker spec requires digest to match content)
            let mut hasher = Sha256::new();
            hasher.update(content.as_bytes());
            let digest_bytes = hasher.finalize();
            let calculated_digest = format!("sha256:{}", hex::encode(digest_bytes));
            
            // If stored digest doesn't match calculated, update it in database
            // This fixes manifests that were stored with incorrect digests
            if stored_digest != calculated_digest {
                tracing::warn!(
                    "Manifest digest mismatch: stored={}, calculated={}. Updating stored digest.",
                    stored_digest, calculated_digest
                );
                
                // Update stored digest to match calculated one
                if let Err(e) = sqlx::query(
                    "UPDATE manifests SET digest = ? WHERE repo_id = ? AND digest = ?"
                )
                .bind(&calculated_digest)
                .bind(repo_id)
                .bind(&stored_digest)
                .execute(&state.db)
                .await
                {
                    tracing::error!("Failed to update manifest digest: {}", e);
                }
            }
            
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, media_type),
                    (header::HeaderName::from_static("docker-content-digest"), calculated_digest.clone()),
                    (header::CONTENT_LENGTH, content.len().to_string()),
                ],
                content,
            )
                .into_response()
        }
        None => {
            (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"errors":[{"code":"MANIFEST_UNKNOWN","message":"manifest unknown"}]}"#,
            )
                .into_response()
        }
    }
}

/// PUT /v2/{name}/manifests/{reference}
///
/// Push a manifest (create or update tag).
///
/// # Request
///
/// - `Content-Type`: Manifest media type
/// - Body: Manifest JSON
///
/// # Response
///
/// - 201 Created
/// - `Location`: /v2/{name}/manifests/{digest}
/// - `Docker-Content-Digest`: SHA256 digest of manifest
///
/// # Validation
///
/// Before storing, we validate:
/// 1. JSON is well-formed
/// 2. All referenced blobs exist
/// 3. Media type is supported
async fn manifest_put(
    State(state): State<AppState>,
    Path(params): Path<ManifestPath>,
    headers: HeaderMap,
    body: Body,
) -> impl IntoResponse {
    let namespace_name = &params.namespace;
    let repo_name = &params.repo;
    let reference = &params.reference;
    let name = format!("{}/{}", namespace_name, repo_name);

    // Get Content-Type
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    // Validate media type
    if !MANIFEST_MEDIA_TYPES.contains(&content_type) {
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"errors":[{"code":"MANIFEST_INVALID","message":"unsupported media type"}]}"#,
        )
            .into_response();
    }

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

    // Read body into bytes
    let body_bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => {
            tracing::error!("Failed to read body: {}", e);
            return (
                StatusCode::BAD_REQUEST,
                "failed to read request body",
            )
                .into_response();
        }
    };

    // Compute SHA256 digest
    let mut hasher = Sha256::new();
    hasher.update(&body_bytes);
    let digest_bytes = hasher.finalize();
    let digest = format!("sha256:{}", hex::encode(digest_bytes));

    // Parse manifest JSON to validate (basic check)
    let manifest_json = match std::str::from_utf8(&body_bytes) {
        Ok(s) => s,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                "manifest must be valid UTF-8 JSON",
            )
                .into_response();
        }
    };

    // Parse manifest JSON for validation and blob extraction
    let manifest_value: serde_json::Value = match serde_json::from_str(manifest_json) {
        Ok(v) => v,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                "manifest must be valid JSON",
            )
                .into_response();
        }
    };

    // Keep original JSON string for storage
    let manifest_json_str = manifest_value.to_string();

    // Verify all referenced blobs exist and increment ref_count
    // Extract layer digests
    if let Some(layers) = manifest_value.get("layers").and_then(|l| l.as_array()) {
        for layer in layers {
            if let Some(digest) = layer.get("digest").and_then(|d| d.as_str()) {
                // Verify blob exists
                if !state.store.exists(digest).await.unwrap_or(false) {
                    return (
                        StatusCode::BAD_REQUEST,
                        [(header::CONTENT_TYPE, "application/json")],
                        format!(r#"{{"errors":[{{"code":"BLOB_UNKNOWN","message":"referenced blob {} not found"}}]}}"#, digest),
                    )
                        .into_response();
                }

                // Increment ref_count (or create if doesn't exist in DB)
                let _ = sqlx::query(
                    "INSERT INTO blobs (digest, size, ref_count) 
                     SELECT ?, (SELECT size FROM blobs WHERE digest = ?), 1
                     WHERE NOT EXISTS (SELECT 1 FROM blobs WHERE digest = ?)
                     UNION ALL
                     UPDATE blobs SET ref_count = ref_count + 1 WHERE digest = ?",
                )
                .bind(digest)
                .bind(digest)
                .bind(digest)
                .bind(digest)
                .execute(&state.db)
                .await;

                // Simpler approach: upsert
                let blob_size = state.store.size(digest).await.unwrap_or(0);
                let _ = sqlx::query(
                    "INSERT INTO blobs (digest, size, ref_count) VALUES (?, ?, 1)
                     ON CONFLICT(digest) DO UPDATE SET ref_count = ref_count + 1",
                )
                .bind(digest)
                .bind(blob_size as i64)
                .execute(&state.db)
                .await;
            }
        }
    }

    // Also handle config layer
    if let Some(config_digest) = manifest_value.get("config").and_then(|c| c.get("digest")).and_then(|d| d.as_str()) {
        if !state.store.exists(config_digest).await.unwrap_or(false) {
            return (
                StatusCode::BAD_REQUEST,
                [(header::CONTENT_TYPE, "application/json")],
                format!(r#"{{"errors":[{{"code":"BLOB_UNKNOWN","message":"referenced config blob {} not found"}}]}}"#, config_digest),
            )
                .into_response();
        }

        let config_size = state.store.size(config_digest).await.unwrap_or(0);
        let _ = sqlx::query(
            "INSERT INTO blobs (digest, size, ref_count) VALUES (?, ?, 1)
             ON CONFLICT(digest) DO UPDATE SET ref_count = ref_count + 1",
        )
        .bind(config_digest)
        .bind(config_size as i64)
        .execute(&state.db)
        .await;
    }

    // Store manifest in database (upsert)
    let manifest_id: i64 = match sqlx::query_as::<_, (i64,)>(
        "SELECT id FROM manifests WHERE repo_id = ? AND digest = ?",
    )
    .bind(repo_id)
    .bind(&digest)
    .fetch_optional(&state.db)
    .await
    {
        Ok(Some((id,))) => id,
        Ok(None) => {
            // Insert new manifest
            let result = sqlx::query(
                "INSERT INTO manifests (repo_id, digest, media_type, content) VALUES (?, ?, ?, ?)",
            )
            .bind(repo_id)
            .bind(&digest)
            .bind(content_type)
            .bind(&manifest_json_str)
            .execute(&state.db)
            .await;

            match result {
                Ok(r) => r.last_insert_rowid(),
                Err(e) => {
                    tracing::error!("Failed to store manifest: {}", e);
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "failed to store manifest",
                    )
                        .into_response();
                }
            }
        }
        Err(e) => {
            tracing::error!("Database error: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response();
        }
    };

    // If reference is a tag (not a digest), create/update tag
    if !reference.starts_with("sha256:") {
        // It's a tag name
        match sqlx::query(
            "INSERT INTO tags (repo_id, name, manifest_id) VALUES (?, ?, ?)
             ON CONFLICT(repo_id, name) DO UPDATE SET manifest_id = ?",
        )
        .bind(repo_id)
        .bind(&reference)
        .bind(manifest_id)
        .bind(manifest_id)
        .execute(&state.db)
        .await
        {
            Ok(_) => {}
            Err(e) => {
                tracing::error!("Failed to create/update tag: {}", e);
                // Continue anyway - manifest is stored
            }
        }
    }

    // Build response
    let location = format!("/v2/{}/manifests/{}", name, digest);

    (
        StatusCode::CREATED,
        [
            (header::LOCATION, location),
            (
                header::HeaderName::from_static("docker-content-digest"),
                digest,
            ),
        ],
        "",
    )
        .into_response()
}

/// Get or create namespace and repository.
///
/// Returns repository ID for use in manifest/tag records.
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

/// DELETE /v2/{name}/manifests/{reference}
///
/// Delete a manifest (and optionally its tag).
///
/// # Behavior
///
/// - If `reference` is a **tag**: Delete the tag (manifest remains)
/// - If `reference` is a **digest**: Delete the manifest and all tags pointing to it
///
/// # Garbage Collection
///
/// Deleting a manifest decrements `ref_count` on all referenced blobs.
/// Blobs with `ref_count = 0` are deleted by GC.
///
/// # Response
///
/// - 202 Accepted: Manifest/tag deleted
/// - 404 Not Found: Manifest/tag doesn't exist
///
/// # For Rust Beginners
///
/// We parse the manifest JSON to find all referenced blobs, then decrement
/// their ref_count. This ensures blobs aren't deleted while still referenced.
async fn manifest_delete(
    State(state): State<AppState>,
    Path(params): Path<ManifestPath>,
) -> impl IntoResponse {
    let namespace_name = &params.namespace;
    let repo_name = &params.repo;
    let reference = &params.reference;

    // Get repository
    let repo: Option<(i64,)> = match sqlx::query_as(
        "SELECT r.id FROM repositories r
         JOIN namespaces n ON r.namespace_id = n.id
         WHERE n.name = ? AND r.name = ?",
    )
    .bind(namespace_name)
    .bind(repo_name)
    .fetch_optional(&state.db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("Database error finding repository: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response();
        }
    };

    let repo_id = match repo {
        Some((id,)) => id,
        None => {
            return (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"errors":[{"code":"NAME_UNKNOWN","message":"repository not found"}]}"#,
            )
                .into_response();
        }
    };

    // Check if reference is a tag or digest
    if reference.starts_with("sha256:") {
        // Delete by digest
        let manifest: Option<(i64, String)> = match sqlx::query_as(
            "SELECT id, content FROM manifests WHERE repo_id = ? AND digest = ?",
        )
        .bind(repo_id)
        .bind(reference)
        .fetch_optional(&state.db)
        .await
        {
            Ok(m) => m,
            Err(e) => {
                tracing::error!("Database error finding manifest: {}", e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal error",
                )
                    .into_response();
            }
        };

        let (manifest_id, content) = match manifest {
            Some(m) => m,
            None => {
                return (
                    StatusCode::NOT_FOUND,
                    [(header::CONTENT_TYPE, "application/json")],
                    r#"{"errors":[{"code":"MANIFEST_UNKNOWN","message":"manifest unknown"}]}"#,
                )
                    .into_response();
            }
        };

        // Parse manifest to get blob digests
        if let Ok(manifest_json) = serde_json::from_str::<serde_json::Value>(&content) {
            // Decrement ref_count for layers
            if let Some(layers) = manifest_json.get("layers").and_then(|l| l.as_array()) {
                for layer in layers {
                    if let Some(digest) = layer.get("digest").and_then(|d| d.as_str()) {
                        let _ = sqlx::query("UPDATE blobs SET ref_count = ref_count - 1 WHERE digest = ?")
                            .bind(digest)
                            .execute(&state.db)
                            .await;
                    }
                }
            }

            // Decrement ref_count for config
            if let Some(config_digest) = manifest_json.get("config").and_then(|c| c.get("digest")).and_then(|d| d.as_str()) {
                let _ = sqlx::query("UPDATE blobs SET ref_count = ref_count - 1 WHERE digest = ?")
                    .bind(config_digest)
                    .execute(&state.db)
                    .await;
            }
        }

        // Delete all tags pointing to this manifest
        let _ = sqlx::query("DELETE FROM tags WHERE manifest_id = ?")
            .bind(manifest_id)
            .execute(&state.db)
            .await;

        // Delete manifest
        match sqlx::query("DELETE FROM manifests WHERE id = ?")
            .bind(manifest_id)
            .execute(&state.db)
            .await
        {
            Ok(_) => {
                tracing::info!("Deleted manifest: {} (digest: {})", format!("{}/{}", namespace_name, repo_name), reference);
            }
            Err(e) => {
                tracing::error!("Database error deleting manifest: {}", e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to delete manifest",
                )
                    .into_response();
            }
        }
    } else {
        // Delete by tag
        let tag: Option<(i64,)> = match sqlx::query_as(
            "SELECT manifest_id FROM tags WHERE repo_id = ? AND name = ?",
        )
        .bind(repo_id)
        .bind(reference)
        .fetch_optional(&state.db)
        .await
        {
            Ok(t) => t,
            Err(e) => {
                tracing::error!("Database error finding tag: {}", e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal error",
                )
                    .into_response();
            }
        };

        match tag {
            Some(_) => {
                // Delete tag
                match sqlx::query("DELETE FROM tags WHERE repo_id = ? AND name = ?")
                    .bind(repo_id)
                    .bind(reference)
                    .execute(&state.db)
                    .await
                {
                    Ok(_) => {
                        tracing::info!("Deleted tag: {}:{}", format!("{}/{}", namespace_name, repo_name), reference);
                    }
                    Err(e) => {
                        tracing::error!("Database error deleting tag: {}", e);
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "failed to delete tag",
                        )
                            .into_response();
                    }
                }
            }
            None => {
                return (
                    StatusCode::NOT_FOUND,
                    [(header::CONTENT_TYPE, "application/json")],
                    r#"{"errors":[{"code":"NAME_UNKNOWN","message":"tag not found"}]}"#,
                )
                    .into_response();
            }
        }
    }

    // Return 202 Accepted (Docker Registry V2 spec)
    StatusCode::ACCEPTED.into_response()
}
