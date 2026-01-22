//! # V2 Base Endpoint
//!
//! Implements `GET /v2/` - the base check endpoint.
//!
//! ## For Rust Beginners
//!
//! This is the simplest endpoint - it just returns `{}`.
//! But it's critical because:
//!
//! 1. Docker uses it to check if the registry is a V2 registry
//! 2. It triggers the auth flow (returns 401 with WWW-Authenticate)
//!
//! ## Auth Flow Trigger
//!
//! ```text
//! Client: GET /v2/
//! Server: 401 Unauthorized
//!         WWW-Authenticate: Bearer realm="/v2/token",service="registry"
//!
//! Client reads header, knows to get token from /v2/token
//! ```

use axum::{
    http::StatusCode,
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use serde_json::json;

use crate::{AppState, auth::jwt};

/// Create router for base endpoint.
pub fn router() -> Router<AppState> {
    Router::new().route("/", get(base_handler))
}

/// Handle GET /v2/
///
/// # Response
///
/// - 401 Unauthorized with `WWW-Authenticate` to trigger Docker auth flow
///
/// # For Rust Beginners
///
/// `impl IntoResponse` means "return anything that can become an HTTP response".
/// Axum has implementations for many types:
/// - `String` → 200 with text body
/// - `Json<T>` → 200 with JSON body
/// - `StatusCode` → That status with empty body
/// - `(StatusCode, String)` → That status with text body
/// - etc.
async fn base_handler(
    headers: axum::http::HeaderMap,
    axum::extract::State(state): axum::extract::State<AppState>,
) -> impl IntoResponse {
    // Per Docker Registry V2 spec: return 401 with WWW-Authenticate to trigger token auth flow.
    // If a valid Bearer token is provided, return 200 OK.
    
    // Build full realm URL using config or request headers
    let realm = if let Some(ref public_url) = state.config.public_url {
        // Use HSLREG_PUBLIC_URL if configured
        if public_url.ends_with("/v2/token") {
            public_url.clone()
        } else {
            let base = public_url.trim_end_matches('/');
            format!("{}/v2/token", base)
        }
    } else {
        // Fallback: derive from Host header
        let host = headers
            .get("host")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("localhost");
        let scheme = headers
            .get("x-forwarded-proto")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("https");
        format!("{}://{}/v2/token", scheme, host)
    };
    
    let www_auth = format!(r#"Bearer realm="{}",service="registry""#, realm);

    // If Bearer token is present and valid, return 200 OK
    if let Some(authz) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        if jwt::decode_token(authz, &state.jwt_secret).is_ok() {
            let mut res = (
                StatusCode::OK,
                Json(json!({})),
            )
                .into_response();
            res.headers_mut().insert(
                "Docker-Distribution-Api-Version",
                "registry/2.0".parse().unwrap(),
            );
            return res;
        }
    }
    
    // Otherwise challenge with 401
    let mut res = (
        StatusCode::UNAUTHORIZED,
        Json(json!({})),
    )
        .into_response();

    res.headers_mut().insert(
        "Docker-Distribution-Api-Version",
        "registry/2.0".parse().unwrap(),
    );
    res.headers_mut().insert(
        "WWW-Authenticate",
        www_auth.parse().unwrap(),
    );

    res
}
