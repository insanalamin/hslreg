//! # Namespace Management Endpoints
//!
//! CRUD operations for namespaces (multi-tenancy).
//!
//! ## For Rust Beginners
//!
//! Namespaces are the first part of an image name:
//! ```text
//! reg.mecha.id/insanalamin/blog:latest
//!              ^^^^^^^^^^^
//!              namespace
//! ```
//!
//! They provide:
//! - **Isolation**: Users only see their namespaces
//! - **Ownership**: Each namespace has an owner
//! - **Organization**: Group related repositories

use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::IntoResponse,
    routing::{delete, get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};

use crate::AppState;

/// Create router for namespace endpoints.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_namespaces))
        .route("/", post(create_namespace))
        .route("/{name}", delete(delete_namespace))
}

/// Request body for creating a namespace.
#[derive(Debug, Deserialize)]
pub struct CreateNamespaceRequest {
    /// Namespace name (must be unique, lowercase alphanumeric).
    pub name: String,
    /// Owner username.
    pub owner: String,
}

/// Namespace response.
#[derive(Debug, Serialize)]
pub struct NamespaceResponse {
    /// Namespace ID.
    pub id: i64,
    /// Namespace name.
    pub name: String,
    /// Owner username.
    pub owner: String,
    /// Creation timestamp.
    pub created_at: String,
}

/// GET /admin/namespaces
///
/// List all namespaces with their owners.
///
/// # Response
///
/// ```json
/// [
///   {
///     "id": 1,
///     "name": "insanalamin",
///     "owner": "admin",
///     "created_at": "2026-01-21T02:00:00Z"
///   }
/// ]
/// ```
async fn list_namespaces(State(state): State<AppState>) -> impl IntoResponse {
    // Query namespaces with owner username
    let namespaces: Vec<(i64, String, String, String)> = match sqlx::query_as(
        "SELECT n.id, n.name, u.username, n.created_at
         FROM namespaces n
         JOIN users u ON n.owner_id = u.id
         ORDER BY n.name",
    )
    .fetch_all(&state.db)
    .await
    {
        Ok(n) => n,
        Err(e) => {
            tracing::error!("Database error listing namespaces: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to list namespaces",
            )
                .into_response();
        }
    };

    let response: Vec<NamespaceResponse> = namespaces
        .into_iter()
        .map(|(id, name, owner, created_at)| NamespaceResponse {
            id,
            name,
            owner,
            created_at,
        })
        .collect();

    Json(response).into_response()
}

/// POST /admin/namespaces
///
/// Create a new namespace.
///
/// # Validation
///
/// Namespace names must:
/// - Be lowercase
/// - Contain only alphanumeric and hyphens
/// - Not start or end with a hyphen
/// - Be 2-64 characters
///
/// # Request Body
///
/// ```json
/// {
///   "name": "myproject",
///   "owner": "admin"
/// }
/// ```
///
/// # Response
///
/// - 201 Created with namespace details
/// - 409 Conflict if name exists
/// - 404 Not Found if owner doesn't exist
/// - 400 Bad Request if name format invalid
async fn create_namespace(
    State(state): State<AppState>,
    Json(req): Json<CreateNamespaceRequest>,
) -> impl IntoResponse {
    // Validate name format
    if req.name.len() < 2 || req.name.len() > 64 {
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"error":"namespace name must be 2-64 characters"}"#,
        )
            .into_response();
    }

    if !req.name.chars().all(|c| c.is_alphanumeric() || c == '-') {
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"error":"namespace name must contain only lowercase alphanumeric and hyphens"}"#,
        )
            .into_response();
    }

    if req.name != req.name.to_lowercase() {
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"error":"namespace name must be lowercase"}"#,
        )
            .into_response();
    }

    if req.name.starts_with('-') || req.name.ends_with('-') {
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"error":"namespace name must not start or end with hyphen"}"#,
        )
            .into_response();
    }

    // Find owner by username
    let owner_id: Option<i64> = match sqlx::query_as::<_, (i64,)>(
        "SELECT id FROM users WHERE username = ?",
    )
    .bind(&req.owner)
    .fetch_optional(&state.db)
    .await
    {
        Ok(Some((id,))) => Some(id),
        Ok(None) => None,
        Err(e) => {
            tracing::error!("Database error finding owner: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response();
        }
    };

    let owner_id = match owner_id {
        Some(id) => id,
        None => {
            return (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"error":"owner user not found"}"#,
            )
                .into_response();
        }
    };

    // Insert namespace
    let result = sqlx::query("INSERT INTO namespaces (name, owner_id) VALUES (?, ?)")
        .bind(&req.name)
        .bind(owner_id)
        .execute(&state.db)
        .await;

    match result {
        Ok(r) => {
            let namespace_id = r.last_insert_rowid();
            tracing::info!("Created namespace: {} (id: {})", req.name, namespace_id);

            // Fetch created namespace for response
            let ns: Option<(i64, String, String, String)> = sqlx::query_as(
                "SELECT n.id, n.name, u.username, n.created_at
                 FROM namespaces n
                 JOIN users u ON n.owner_id = u.id
                 WHERE n.id = ?",
            )
            .bind(namespace_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();

            if let Some((id, name, owner, created_at)) = ns {
                (
                    StatusCode::CREATED,
                    Json(NamespaceResponse {
                        id,
                        name,
                        owner,
                        created_at,
                    }),
                )
                    .into_response()
            } else {
                (
                    StatusCode::CREATED,
                    Json(serde_json::json!({"message": "namespace created", "id": namespace_id})),
                )
                    .into_response()
            }
        }
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            (
                StatusCode::CONFLICT,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"error":"namespace name already exists"}"#,
            )
                .into_response()
        }
        Err(e) => {
            tracing::error!("Database error creating namespace: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to create namespace",
            )
                .into_response()
        }
    }
}

/// Path parameter for namespace operations.
#[derive(Debug, Deserialize)]
pub struct NamespacePath {
    /// Namespace name.
    pub name: String,
}

/// DELETE /admin/namespaces/{name}
///
/// Delete a namespace and all its repositories.
///
/// # Warning
///
/// This is destructive! All repositories and images in the namespace
/// will be deleted. Blob ref_counts will be decremented (GC cleans up).
///
/// # Cascade Behavior
///
/// 1. Find all repositories in namespace
/// 2. For each repository:
///    - Find all manifests
///    - For each manifest, decrement ref_count on referenced blobs
///    - Delete all tags
///    - Delete all manifests
/// 3. Delete all repositories
/// 4. Delete namespace
///
/// # Response
///
/// - 204 No Content on success
/// - 404 Not Found if namespace doesn't exist
async fn delete_namespace(
    State(state): State<AppState>,
    Path(params): Path<NamespacePath>,
) -> impl IntoResponse {
    let name = &params.name;

    // Find namespace
    let namespace_id: Option<i64> = match sqlx::query_as::<_, (i64,)>(
        "SELECT id FROM namespaces WHERE name = ?",
    )
    .bind(name)
    .fetch_optional(&state.db)
    .await
    {
        Ok(Some((id,))) => Some(id),
        Ok(None) => None,
        Err(e) => {
            tracing::error!("Database error finding namespace: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response();
        }
    };

    let namespace_id = match namespace_id {
        Some(id) => id,
        None => {
            return (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"error":"namespace not found"}"#,
            )
                .into_response();
        }
    };

    // Find all repositories in namespace
    let repos: Vec<i64> = match sqlx::query_as::<_, (i64,)>(
        "SELECT id FROM repositories WHERE namespace_id = ?",
    )
    .bind(namespace_id)
    .fetch_all(&state.db)
    .await
    {
        Ok(r) => r.into_iter().map(|(id,)| id).collect(),
        Err(e) => {
            tracing::error!("Database error finding repositories: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response();
        }
    };

    // For each repository, delete manifests and decrement blob ref_counts
    for repo_id in &repos {
        // Get all manifests for this repo
        let manifests: Vec<(i64, String)> = match sqlx::query_as::<_, (i64, String)>(
            "SELECT id, content FROM manifests WHERE repo_id = ?",
        )
        .bind(repo_id)
        .fetch_all(&state.db)
        .await
        {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!("Error fetching manifests for repo {}: {}", repo_id, e);
                continue;
            }
        };

        // For each manifest, parse and decrement blob ref_counts
        for (_manifest_id, content) in manifests {
            // Parse manifest JSON to extract layer digests
            if let Ok(manifest_json) = serde_json::from_str::<serde_json::Value>(&content) {
                // Extract layers array
                if let Some(layers) = manifest_json.get("layers").and_then(|l| l.as_array()) {
                    for layer in layers {
                        if let Some(digest) = layer.get("digest").and_then(|d| d.as_str()) {
                            // Decrement ref_count
                            let _ = sqlx::query("UPDATE blobs SET ref_count = ref_count - 1 WHERE digest = ?")
                                .bind(digest)
                                .execute(&state.db)
                                .await;
                        }
                    }
                }

                // Also check config layer
                if let Some(config_digest) = manifest_json.get("config").and_then(|c| c.get("digest")).and_then(|d| d.as_str()) {
                    let _ = sqlx::query("UPDATE blobs SET ref_count = ref_count - 1 WHERE digest = ?")
                        .bind(config_digest)
                        .execute(&state.db)
                        .await;
                }
            }
        }

        // Delete tags
        let _ = sqlx::query("DELETE FROM tags WHERE repo_id = ?")
            .bind(repo_id)
            .execute(&state.db)
            .await;

        // Delete manifests
        let _ = sqlx::query("DELETE FROM manifests WHERE repo_id = ?")
            .bind(repo_id)
            .execute(&state.db)
            .await;
    }

    // Delete repositories
    let _ = sqlx::query("DELETE FROM repositories WHERE namespace_id = ?")
        .bind(namespace_id)
        .execute(&state.db)
        .await;

    // Delete namespace
    match sqlx::query("DELETE FROM namespaces WHERE id = ?")
        .bind(namespace_id)
        .execute(&state.db)
        .await
    {
        Ok(_) => {
            tracing::info!("Deleted namespace: {} (id: {})", name, namespace_id);
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => {
            tracing::error!("Database error deleting namespace: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to delete namespace",
            )
                .into_response()
        }
    }
}
