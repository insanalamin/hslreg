//! # Admin API Module
//!
//! Management endpoints for users, namespaces, and garbage collection.
//!
//! ## For Rust Beginners
//!
//! This module provides administrative functions:
//! - User management (create, list, delete)
//! - Namespace management
//! - GC control (trigger, status)
//!
//! ## Security
//!
//! All admin endpoints require:
//! 1. Valid JWT token
//! 2. `is_admin = true` in user record
//!
//! ## API Overview
//!
//! ```text
//! /admin
//! ├── /users
//! │   ├── GET    /           → List users
//! │   ├── POST   /           → Create user
//! │   └── DELETE /{username} → Delete user
//! │
//! ├── /namespaces
//! │   ├── GET    /           → List namespaces
//! │   ├── POST   /           → Create namespace
//! │   └── DELETE /{name}     → Delete namespace
//! │
//! └── /gc
//!     ├── POST   /trigger    → Trigger GC now
//!     └── GET    /status     → GC statistics
//! ```

pub mod gc;
pub mod namespaces;
pub mod users;

use axum::Router;
use crate::AppState;

/// Create the admin API router.
///
/// # Security Note
///
/// This router should be protected by admin-only middleware.
/// See `auth::middleware` for implementation.
pub fn router() -> Router<AppState> {
    Router::new()
        .nest("/users", users::router())
        .nest("/namespaces", namespaces::router())
        .nest("/gc", gc::router())
}
