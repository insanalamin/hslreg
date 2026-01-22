//! # Docker Registry V2 API Module
//!
//! Implements the Docker Registry HTTP API V2 specification.
//!
//! ## For Rust Beginners
//!
//! This module demonstrates:
//!
//! - **Router composition**: Building complex routes from simple parts
//! - **Path parameters**: Extracting values from URL paths
//! - **Query parameters**: Parsing URL query strings
//! - **Headers**: Reading and setting HTTP headers
//!
//! ## API Overview
//!
//! ```text
//! /v2/
//! ├── GET  /                     → Base check (requires auth)
//! ├── GET  /token                → Get JWT token
//! ├── GET  /_catalog             → List repositories
//! │
//! └── /{name}/                   → name = "namespace/repo"
//!     ├── blobs/
//!     │   ├── HEAD /{digest}     → Check blob exists
//!     │   ├── GET  /{digest}     → Download blob
//!     │   ├── POST /uploads/     → Start upload
//!     │   └── PUT  /uploads/{uuid}?digest=... → Complete upload
//!     │
//!     ├── manifests/
//!     │   ├── GET  /{ref}        → Get manifest (tag or digest)
//!     │   ├── PUT  /{ref}        → Push manifest
//!     │   └── DELETE /{ref}      → Delete manifest
//!     │
//!     └── tags/
//!         └── GET  /list         → List tags
//! ```
//!
//! ## Path Parameter: `{name}`
//!
//! The `{name}` parameter is special - it contains a slash:
//! - `namespace/repo` (e.g., `insanalamin/blog`)
//!
//! In Axum, we use a wildcard route `/*name` to capture this.
//!
//! ## Docker Client Behavior
//!
//! Understanding how `docker push/pull` works helps implement the API:
//!
//! ### Push Flow
//! ```text
//! 1. Check /v2/ → Get token if 401
//! 2. For each layer:
//!    a. HEAD /v2/{name}/blobs/{digest} → Skip if 200
//!    b. POST /v2/{name}/blobs/uploads/ → Get upload URL
//!    c. PUT  upload URL with data → Complete
//! 3. PUT /v2/{name}/manifests/{tag} → Push manifest
//! ```
//!
//! ### Pull Flow
//! ```text
//! 1. Check /v2/ → Get token if 401
//! 2. GET /v2/{name}/manifests/{ref} → Get manifest
//! 3. Parse manifest for layer digests
//! 4. For each layer:
//!    a. GET /v2/{name}/blobs/{digest} → Download
//! 5. Assemble image locally
//! ```

pub mod base;
pub mod blobs;
pub mod catalog;
pub mod manifests;
pub mod token;

use axum::Router;
use crate::AppState;

/// Create the V2 API router.
///
/// # For Rust Beginners
///
/// Axum routers are composable:
///
/// ```rust,ignore
/// let app = Router::new()
///     .nest("/v2", v2_router())        // Mount at /v2
///     .nest("/admin", admin_router()); // Mount at /admin
/// ```
///
/// The `nest` method prepends a path prefix to all routes.
///
/// Uses `AppState` for access to database and JWT secret.
pub fn router() -> Router<AppState> {
    Router::new()
        // Base endpoint
        .merge(base::router())
        // Token endpoint
        .merge(token::router())
        // Blob operations
        .merge(blobs::router())
        // Manifest operations
        .merge(manifests::router())
        // Catalog and tags
        .merge(catalog::router())
}
