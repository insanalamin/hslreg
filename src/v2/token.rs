//! # Token Endpoint
//!
//! Implements `GET /v2/token` - JWT token issuance.
//!
//! ## For Rust Beginners
//!
//! This endpoint exchanges credentials for a JWT token.
//!
//! ## Request Format
//!
//! ```text
//! GET /v2/token?service=registry&scope=repository:ns/repo:pull,push
//! Authorization: Basic base64(username:password)
//! ```
//!
//! ## Query Parameters
//!
//! - `service`: Registry service name (for token audience)
//! - `scope`: Requested permissions (optional, format: `type:name:actions`)
//!
//! ## Response Format
//!
//! ```json
//! {
//!   "token": "eyJhbG...",
//!   "expires_in": 86400,
//!   "issued_at": "2024-01-01T00:00:00Z"
//! }
//! ```

use axum::{
    extract::{Query, State},
    http::{header::AUTHORIZATION, HeaderMap, StatusCode},
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};

use crate::auth::{jwt, verify_password, Credentials};
use crate::AppState;

/// Create router for token endpoint.
pub fn router() -> Router<AppState> {
    Router::new().route("/token", get(token_handler))
}

/// Query parameters for token request.
///
/// # For Rust Beginners
///
/// `#[serde(default)]` means: if the field is missing from the query string,
/// use `Default::default()` (empty string for `String`).
///
/// This matches Docker's behavior - some parameters are optional.
#[derive(Debug, Deserialize)]
pub struct TokenQuery {
    /// Service name (registry identifier).
    #[serde(default)]
    pub service: String,

    /// Requested scope (e.g., "repository:ns/repo:pull,push").
    #[serde(default)]
    pub scope: String,
}

/// Token response body.
#[derive(Debug, Serialize)]
pub struct TokenResponse {
    /// JWT token string.
    pub token: String,

    /// Token lifetime in seconds.
    pub expires_in: u64,

    /// ISO 8601 timestamp of token issuance.
    pub issued_at: String,
}

/// Handle GET /v2/token
///
/// # Flow
///
/// 1. Extract Basic auth credentials from header
/// 2. Validate credentials against database
/// 3. Parse requested scope
/// 4. Generate JWT with appropriate claims
/// 5. Return token response
///
/// # For Rust Beginners
///
/// Multiple extractors in handler signature:
/// - `State(state)` - Application state (db, jwt_secret)
/// - `headers: HeaderMap` - All request headers
/// - `Query(query): Query<TokenQuery>` - Parsed query parameters
///
/// Axum extracts these automatically before calling the handler.
async fn token_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> impl IntoResponse {
    // Extract Authorization header
    let auth_header = match headers.get(AUTHORIZATION) {
        Some(h) => match h.to_str() {
            Ok(s) => s,
            Err(_) => return (StatusCode::BAD_REQUEST, "invalid header").into_response(),
        },
        None => {
            // No auth header - return 401 with WWW-Authenticate
            return (
                StatusCode::UNAUTHORIZED,
                [(
                    "WWW-Authenticate",
                    r#"Basic realm="registry""#,
                )],
                "authentication required",
            )
                .into_response();
        }
    };

    // Parse Basic auth credentials
    let credentials = match Credentials::from_header(auth_header) {
        Ok(c) => c,
        Err(_) => return (StatusCode::BAD_REQUEST, "invalid credentials format").into_response(),
    };

    // Validate credentials against database
    let user: Option<(i64, String)> = match sqlx::query_as(
        "SELECT id, password_hash FROM users WHERE username = ?"
    )
    .bind(&credentials.username)
    .fetch_optional(&state.db)
    .await
    {
        Ok(u) => u,
        Err(e) => {
            tracing::error!("Database error during auth: {}", e);
            return (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response();
        }
    };

    // Check user exists and password matches
    let (_user_id, password_hash) = match user {
        Some(u) => u,
        None => {
            tracing::warn!("Login attempt for unknown user: {}", credentials.username);
            return (
                StatusCode::UNAUTHORIZED,
                [("WWW-Authenticate", r#"Basic realm="registry""#)],
                "invalid credentials",
            )
                .into_response();
        }
    };

    if !verify_password(&credentials.password, &password_hash) {
        tracing::warn!("Invalid password for user: {}", credentials.username);
        return (
            StatusCode::UNAUTHORIZED,
            [("WWW-Authenticate", r#"Basic realm="registry""#)],
            "invalid credentials",
        )
            .into_response();
    }

    tracing::info!("User authenticated: {}", credentials.username);

    // Parse scope to determine access rights
    let access = parse_scope(&query.scope);

    // Generate JWT using secret from app state
    let claims = jwt::Claims::new(&credentials.username, access, jwt::TOKEN_EXPIRY_SECS);

    let token = match jwt::encode_token(&claims, &state.jwt_secret) {
        Ok(t) => t,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "token generation failed").into_response(),
    };

    // Build response
    let issued_at = chrono_now_iso8601();

    Json(TokenResponse {
        token,
        expires_in: jwt::TOKEN_EXPIRY_SECS,
        issued_at,
    })
    .into_response()
}

/// Parse scope string into Access structs.
///
/// # Format
///
/// `type:name:actions` where actions are comma-separated.
///
/// # Example
///
/// `repository:insanalamin/blog:pull,push`
/// → Access { type: "repository", name: "insanalamin/blog", actions: ["pull", "push"] }
fn parse_scope(scope: &str) -> Vec<jwt::Access> {
    if scope.is_empty() {
        return vec![];
    }

    let parts: Vec<&str> = scope.split(':').collect();
    if parts.len() != 3 {
        return vec![];
    }

    let resource_type = parts[0];
    let name = parts[1];
    let actions: Vec<&str> = parts[2].split(',').collect();

    if resource_type == "repository" {
        vec![jwt::Access::repository(name, actions)]
    } else {
        vec![]
    }
}

/// Get current time as ISO 8601 string.
///
/// Docker Registry V2 spec requires ISO8601 format: "2006-01-02T15:04:05Z07:00"
/// We use chrono (already a dependency) for proper formatting.
fn chrono_now_iso8601() -> String {
    chrono::Utc::now().to_rfc3339()
}
