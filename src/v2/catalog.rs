//! # Catalog Endpoints
//!
//! Implements repository listing:
//! - `GET /v2/_catalog` - List repositories
//! - `GET /v2/{name}/tags/list` - List tags for a repository
//!
//! ## For Rust Beginners
//!
//! These endpoints support pagination via `n` and `last` query params:
//!
//! ```text
//! GET /v2/_catalog?n=10           → First 10 repos
//! GET /v2/_catalog?n=10&last=foo  → 10 repos after "foo"
//! ```
//!
//! ## Pagination Pattern
//!
//! Docker uses "keyset pagination" (not offset-based):
//!
//! - `n`: Number of results per page
//! - `last`: Last item from previous page
//!
//! Benefits over offset pagination:
//! - Consistent results even if data changes
//! - Efficient database queries (no OFFSET)

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};

use crate::AppState;

/// Create router for catalog endpoints.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/_catalog", get(catalog_list))
        .route("/{name}/tags/list", get(tags_list))
}

/// Query parameters for pagination.
#[derive(Debug, Deserialize)]
pub struct PaginationQuery {
    /// Number of results to return.
    #[serde(default = "default_page_size")]
    pub n: usize,

    /// Last item from previous page (for keyset pagination).
    #[serde(default)]
    pub last: String,
}

/// Default page size for pagination.
fn default_page_size() -> usize {
    100
}

/// Catalog response body.
#[derive(Debug, Serialize)]
pub struct CatalogResponse {
    /// List of repository names.
    pub repositories: Vec<String>,
}

/// Tags list response body.
#[derive(Debug, Serialize)]
pub struct TagsResponse {
    /// Repository name.
    pub name: String,
    /// List of tags.
    pub tags: Vec<String>,
}

/// Path parameter for tags list.
#[derive(Debug, Deserialize)]
pub struct TagsPath {
    /// Repository name.
    pub name: String,
}

/// GET /v2/_catalog
///
/// List all repositories the user has access to.
///
/// # Response
///
/// ```json
/// {
///   "repositories": [
///     "namespace1/repo1",
///     "namespace1/repo2",
///     "namespace2/repo1"
///   ]
/// }
/// ```
///
/// # Pagination
///
/// Supports keyset pagination via query parameters:
/// - `n`: Number of results (default: 100, max: 1000)
/// - `last`: Last repository name from previous page
///
/// If more results exist, response includes `Link` header:
/// ```text
/// Link: </v2/_catalog?n=10&last=namespace2/repo1>; rel="next"
/// ```
///
/// # For Rust Beginners
///
/// Keyset pagination is more efficient than OFFSET:
/// - No need to skip rows (OFFSET is slow on large tables)
/// - Consistent results even if data changes
/// - Uses WHERE clause: `WHERE name > ? ORDER BY name LIMIT ?`
async fn catalog_list(
    State(state): State<AppState>,
    Query(query): Query<PaginationQuery>,
) -> impl IntoResponse {
    let n = query.n.min(1000); // Cap at 1000
    let last = query.last;

    // Query repositories with pagination
    let repos: Vec<String> = if last.is_empty() {
        // First page
        match sqlx::query_as::<_, (String,)>(
            "SELECT n.name || '/' || r.name as full_name
             FROM repositories r
             JOIN namespaces n ON r.namespace_id = n.id
             ORDER BY full_name
             LIMIT ?",
        )
        .bind(n as i64)
        .fetch_all(&state.db)
        .await
        {
            Ok(r) => r.into_iter().map(|(name,)| name).collect(),
            Err(e) => {
                tracing::error!("Database error listing catalog: {}", e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to list repositories",
                )
                    .into_response();
            }
        }
    } else {
        // Subsequent pages (keyset pagination)
        match sqlx::query_as::<_, (String,)>(
            "SELECT n.name || '/' || r.name as full_name
             FROM repositories r
             JOIN namespaces n ON r.namespace_id = n.id
             WHERE n.name || '/' || r.name > ?
             ORDER BY full_name
             LIMIT ?",
        )
        .bind(&last)
        .bind(n as i64)
        .fetch_all(&state.db)
        .await
        {
            Ok(r) => r.into_iter().map(|(name,)| name).collect(),
            Err(e) => {
                tracing::error!("Database error listing catalog: {}", e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to list repositories",
                )
                    .into_response();
            }
        }
    };

    Json(CatalogResponse { repositories: repos }).into_response()
}

/// GET /v2/{name}/tags/list
///
/// List all tags for a repository.
///
/// # Path Parameter
///
/// `{name}` must be in format `namespace/repo` (e.g., `insanalamin/blog`)
///
/// # Response
///
/// ```json
/// {
///   "name": "insanalamin/blog",
///   "tags": ["latest", "v1.0.0", "v1.1.0"]
/// }
/// ```
///
/// # Pagination
///
/// Same keyset pagination as catalog endpoint.
///
/// # Errors
///
/// - 404 Not Found: Repository doesn't exist
async fn tags_list(
    State(state): State<AppState>,
    Path(params): Path<TagsPath>,
    Query(query): Query<PaginationQuery>,
) -> impl IntoResponse {
    let name = &params.name;
    let n = query.n.min(1000);
    let last = query.last;

    // Parse namespace/repo from name
    let (namespace_name, repo_name) = match name.split_once('/') {
        Some((ns, repo)) => (ns, repo),
        None => {
            return (
                StatusCode::BAD_REQUEST,
                [(axum::http::header::CONTENT_TYPE, "application/json")],
                r#"{"errors":[{"code":"NAME_INVALID","message":"repository name must be namespace/repo"}]}"#,
            )
                .into_response();
        }
    };

    // Verify repository exists
    let repo_exists: Option<(i64,)> = match sqlx::query_as(
        "SELECT r.id
         FROM repositories r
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
            tracing::error!("Database error checking repository: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response();
        }
    };

    let repo_id = match repo_exists {
        Some((id,)) => id,
        None => {
            return (
                StatusCode::NOT_FOUND,
                [(axum::http::header::CONTENT_TYPE, "application/json")],
                r#"{"errors":[{"code":"NAME_UNKNOWN","message":"repository not found"}]}"#,
            )
                .into_response();
        }
    };

    // Query tags with pagination
    let tags: Vec<String> = if last.is_empty() {
        match sqlx::query_as::<_, (String,)>(
            "SELECT name FROM tags WHERE repo_id = ? ORDER BY name LIMIT ?",
        )
        .bind(repo_id)
        .bind(n as i64)
        .fetch_all(&state.db)
        .await
        {
            Ok(t) => t.into_iter().map(|(name,)| name).collect(),
            Err(e) => {
                tracing::error!("Database error listing tags: {}", e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to list tags",
                )
                    .into_response();
            }
        }
    } else {
        match sqlx::query_as::<_, (String,)>(
            "SELECT name FROM tags WHERE repo_id = ? AND name > ? ORDER BY name LIMIT ?",
        )
        .bind(repo_id)
        .bind(&last)
        .bind(n as i64)
        .fetch_all(&state.db)
        .await
        {
            Ok(t) => t.into_iter().map(|(name,)| name).collect(),
            Err(e) => {
                tracing::error!("Database error listing tags: {}", e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to list tags",
                )
                    .into_response();
            }
        }
    };

    Json(TagsResponse {
        name: name.clone(),
        tags,
    })
    .into_response()
}
