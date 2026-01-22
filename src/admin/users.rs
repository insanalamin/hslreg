//! # User Management Endpoints
//!
//! CRUD operations for user accounts.
//!
//! ## For Rust Beginners
//!
//! This module shows:
//! - Request body parsing with `Json<T>`
//! - Database operations with sqlx
//! - Password hashing before storage

use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::IntoResponse,
    routing::{delete, get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};

use crate::AppState;

/// Create router for user endpoints.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_users))
        .route("/", post(create_user))
        .route("/{username}", delete(delete_user))
}

/// Request body for creating a user.
#[derive(Debug, Deserialize)]
pub struct CreateUserRequest {
    /// Username (must be unique).
    pub username: String,
    /// Plain-text password (will be hashed).
    pub password: String,
    /// Whether user has admin privileges.
    #[serde(default)]
    pub is_admin: bool,
}

/// User response (without password hash).
#[derive(Debug, Serialize)]
pub struct UserResponse {
    /// User ID.
    pub id: i64,
    /// Username.
    pub username: String,
    /// Admin status.
    pub is_admin: bool,
    /// Creation timestamp.
    pub created_at: String,
}

/// GET /admin/users
///
/// List all users.
///
/// # Response
///
/// ```json
/// [
///   {"id": 1, "username": "admin", "is_admin": true, "created_at": "..."},
///   {"id": 2, "username": "user1", "is_admin": false, "created_at": "..."}
/// ]
/// ```
///
/// # Security
///
/// Password hashes are never returned in responses.
async fn list_users(State(state): State<AppState>) -> impl IntoResponse {
    // Query users from database (excluding password_hash)
    // SQLite stores booleans as INTEGER (0 or 1)
    let users: Vec<(i64, String, i64, String)> = match sqlx::query_as(
        "SELECT id, username, is_admin, created_at FROM users ORDER BY id",
    )
    .fetch_all(&state.db)
    .await
    {
        Ok(u) => u,
        Err(e) => {
            tracing::error!("Database error listing users: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to list users",
            )
                .into_response();
        }
    };

    // Map to response struct
    let response: Vec<UserResponse> = users
        .into_iter()
        .map(|(id, username, is_admin, created_at)| UserResponse {
            id,
            username,
            is_admin: is_admin != 0, // Convert INTEGER to bool
            created_at,
        })
        .collect();

    Json(response).into_response()
}

/// POST /admin/users
///
/// Create a new user.
///
/// # Request Body
///
/// ```json
/// {
///   "username": "newuser",
///   "password": "secret123",
///   "is_admin": false
/// }
/// ```
///
/// # Response
///
/// - 201 Created with user details
/// - 409 Conflict if username exists
/// - 400 Bad Request if username format invalid
///
/// # Validation
///
/// Username must:
/// - Be 3-32 characters
/// - Contain only alphanumeric and underscores
/// - Not start with a number
async fn create_user(
    State(state): State<AppState>,
    Json(req): Json<CreateUserRequest>,
) -> impl IntoResponse {
    // Validate username format
    if req.username.len() < 3 || req.username.len() > 32 {
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"error":"username must be 3-32 characters"}"#,
        )
            .into_response();
    }

    if !req.username.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"error":"username must contain only alphanumeric and underscore"}"#,
        )
            .into_response();
    }

    if req.username.chars().next().unwrap_or('0').is_ascii_digit() {
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"error":"username must not start with a number"}"#,
        )
            .into_response();
    }

    // Hash password
    let password_hash = match crate::auth::hash_password(&req.password) {
        Ok(h) => h,
        Err(e) => {
            tracing::error!("Failed to hash password: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to process password",
            )
                .into_response();
        }
    };

    // Insert into database
    let result = sqlx::query(
        "INSERT INTO users (username, password_hash, is_admin) VALUES (?, ?, ?)",
    )
    .bind(&req.username)
    .bind(&password_hash)
    .bind(if req.is_admin { 1 } else { 0 })
    .execute(&state.db)
    .await;

    match result {
        Ok(r) => {
            let user_id = r.last_insert_rowid();
            tracing::info!("Created user: {} (id: {})", req.username, user_id);

            // Fetch created user for response
            let user: Option<(i64, String, i64, String)> = sqlx::query_as(
                "SELECT id, username, is_admin, created_at FROM users WHERE id = ?",
            )
            .bind(user_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();

            if let Some((id, username, is_admin, created_at)) = user {
                (
                    StatusCode::CREATED,
                    Json(UserResponse {
                        id,
                        username,
                        is_admin: is_admin != 0, // Convert INTEGER to bool
                        created_at,
                    }),
                )
                    .into_response()
            } else {
                (
                    StatusCode::CREATED,
                    Json(serde_json::json!({"message": "user created", "id": user_id})),
                )
                    .into_response()
            }
        }
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            (
                StatusCode::CONFLICT,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"error":"username already exists"}"#,
            )
                .into_response()
        }
        Err(e) => {
            tracing::error!("Database error creating user: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to create user",
            )
                .into_response()
        }
    }
}

/// Path parameter for user operations.
#[derive(Debug, Deserialize)]
pub struct UserPath {
    /// Username to operate on.
    pub username: String,
}

/// DELETE /admin/users/{username}
///
/// Delete a user.
///
/// # Cascade
///
/// Deleting a user:
/// - Invalidates all their JWT tokens (they expire naturally)
/// - Does NOT delete their namespaces (namespaces may have other owners)
/// - Does NOT delete their repositories (repos belong to namespaces)
///
/// # Response
///
/// - 204 No Content on success
/// - 404 Not Found if user doesn't exist
/// - 400 Bad Request if trying to delete last admin
async fn delete_user(
    State(state): State<AppState>,
    Path(params): Path<UserPath>,
) -> impl IntoResponse {
    let username = &params.username;

    // Check if user exists
    // SQLite stores booleans as INTEGER (0 or 1)
    let user: Option<(i64, i64)> = match sqlx::query_as(
        "SELECT id, is_admin FROM users WHERE username = ?",
    )
    .bind(username)
    .fetch_optional(&state.db)
    .await
    {
        Ok(u) => u,
        Err(e) => {
            tracing::error!("Database error finding user: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            )
                .into_response();
        }
    };

    let (user_id, is_admin_int) = match user {
        Some((id, admin)) => (id, admin),
        None => {
            return (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"error":"user not found"}"#,
            )
                .into_response();
        }
    };

    // Prevent deleting last admin
    let is_admin = is_admin_int != 0; // Convert INTEGER to bool
    if is_admin {
        let admin_count: (i64,) = match sqlx::query_as("SELECT COUNT(*) FROM users WHERE is_admin = 1")
            .fetch_one(&state.db)
            .await
        {
            Ok(c) => c,
            Err(e) => {
                tracing::error!("Database error checking admin count: {}", e);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal error",
                )
                    .into_response();
            }
        };

        if admin_count.0 <= 1 {
            return (
                StatusCode::BAD_REQUEST,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"error":"cannot delete last admin user"}"#,
            )
                .into_response();
        }
    }

    // Delete user
    match sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(user_id)
        .execute(&state.db)
        .await
    {
        Ok(_) => {
            tracing::info!("Deleted user: {} (id: {})", username, user_id);
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => {
            tracing::error!("Database error deleting user: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to delete user",
            )
                .into_response()
        }
    }
}
