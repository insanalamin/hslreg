//! # Authentication Middleware
//!
//! Axum middleware for extracting and validating authentication.
//!
//! ## For Rust Beginners
//!
//! Middleware intercepts requests before they reach handlers:
//!
//! ```text
//! Request → Middleware 1 → Middleware 2 → Handler → Response
//!              ↑               ↑
//!              │               │
//!           Can reject      Can modify
//!           request         request
//! ```
//!
//! In Axum, middleware can:
//! - Extract data from requests (headers, body)
//! - Reject requests early (return error response)
//! - Add data to request extensions (for handlers to use)
//!
//! ## Authentication Flow
//!
//! ```text
//! 1. Extract "Authorization" header
//! 2. Parse "Bearer <token>" format
//! 3. Decode and validate JWT
//! 4. Store claims in request extensions
//! 5. Handler reads claims from extensions
//! ```
//!
//! ## Extractors
//!
//! Axum extractors are types that implement `FromRequestParts` or `FromRequest`.
//! They automatically extract data from incoming requests.
//!
//! ```rust,ignore
//! // Extractor in handler signature
//! async fn handler(claims: Claims) -> impl IntoResponse {
//!     // `claims` is automatically extracted from request
//! }
//! ```

use axum::{
    extract::FromRequestParts,
    http::{header::AUTHORIZATION, request::Parts, StatusCode},
    response::{IntoResponse, Response},
};
use std::sync::Arc;

use super::jwt::{decode_token, Claims};
use super::AuthError;

/// Application state shared across handlers.
///
/// # For Rust Beginners
///
/// `Arc` (Atomic Reference Count) allows multiple owners of the same data.
/// When all owners drop their `Arc`, the data is freed.
///
/// We use `Arc` because:
/// - Multiple async tasks need access to state
/// - Axum clones state for each request
/// - `Arc::clone` is cheap (just increments counter)
///
/// ```rust,ignore
/// let state = Arc::new(AppState { ... });
///
/// // Cheap clone (just counter++)
/// let state2 = Arc::clone(&state);
///
/// // Both point to same data in memory
/// assert!(Arc::ptr_eq(&state, &state2));
/// ```
#[derive(Clone)]
pub struct AppState {
    /// JWT secret for token validation.
    pub jwt_secret: Arc<String>,
    // Add more shared state here (db pool, etc.)
}

/// Authenticated user claims extractor.
///
/// # For Rust Beginners
///
/// This is a "newtype" pattern - a struct wrapping another type.
/// It lets us implement traits (`FromRequestParts`) for `Claims`.
///
/// ## Usage in Handlers
///
/// ```rust,ignore
/// async fn push_handler(
///     AuthenticatedUser(claims): AuthenticatedUser,  // Auto-extracted
/// ) -> impl IntoResponse {
///     println!("User: {}", claims.sub);
///     // ...
/// }
/// ```
///
/// If extraction fails (no token, invalid token, expired), the handler
/// never runs - Axum returns the error response automatically.
#[derive(Debug, Clone)]
pub struct AuthenticatedUser(pub Claims);

/// Error response for authentication failures.
///
/// # For Rust Beginners
///
/// Axum needs to convert our errors into HTTP responses.
/// `IntoResponse` trait defines this conversion.
///
/// We return:
/// - 401 Unauthorized for auth failures
/// - WWW-Authenticate header to tell client how to authenticate
impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let (status, message) = match &self {
            AuthError::MissingToken | AuthError::InvalidCredentials => {
                (StatusCode::UNAUTHORIZED, self.to_string())
            }
            AuthError::TokenExpired | AuthError::InvalidSignature => {
                (StatusCode::UNAUTHORIZED, self.to_string())
            }
            AuthError::InvalidTokenFormat => (StatusCode::BAD_REQUEST, self.to_string()),
            AuthError::InsufficientPermissions { .. } => (StatusCode::FORBIDDEN, self.to_string()),
            AuthError::Internal(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error".to_string(),
            ),
        };

        // Build response with WWW-Authenticate header for 401s
        let mut response = (status, message).into_response();

        if status == StatusCode::UNAUTHORIZED {
            response.headers_mut().insert(
                "WWW-Authenticate",
                r#"Bearer realm="/v2/token",service="registry""#
                    .parse()
                    .unwrap(),
            );
        }

        response
    }
}

/// Implement extractor for AuthenticatedUser.
///
/// # For Rust Beginners
///
/// `FromRequestParts` is an async trait for extracting data from requests.
///
/// - `Parts`: Contains headers, URI, method, extensions (not body)
/// - `S`: State type (our `AppState`)
/// - Returns `Result<Self, Self::Rejection>`
///
/// Axum calls this automatically when handler has `AuthenticatedUser` param.
///
/// ## How It Works
///
/// 1. Axum sees `AuthenticatedUser` in handler signature
/// 2. Axum calls `AuthenticatedUser::from_request_parts(parts, state)`
/// 3. We extract token, validate, return claims
/// 4. If we return `Err`, Axum converts it to response and skips handler
impl<S> FromRequestParts<S> for AuthenticatedUser
where
    S: Send + Sync,
{
    type Rejection = AuthError;

    /// Extract authenticated user from request.
    ///
    /// # For Rust Beginners
    ///
    /// `async fn` in traits requires special handling. We use the async trait pattern:
    /// ```rust,ignore
    /// fn from_request_parts<'life0, ...>(
    ///     ...
    /// ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send + 'async_trait
    /// ```
    ///
    /// The `#[allow(clippy::blocks_in_conditions)]` is often needed with async extractors.
    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        async move {
            // Get Authorization header
            let auth_header = parts
                .headers
                .get(AUTHORIZATION)
                .ok_or(AuthError::MissingToken)?
                .to_str()
                .map_err(|_| AuthError::InvalidTokenFormat)?;

            // Parse "Bearer <token>" format
            let token = auth_header
                .strip_prefix("Bearer ")
                .ok_or(AuthError::InvalidTokenFormat)?;

            // Get JWT secret from extensions (set by middleware layer)
            let jwt_secret = parts
                .extensions
                .get::<Arc<String>>()
                .ok_or(AuthError::Internal("missing jwt secret in state".into()))?;

            // Decode and validate token
            let claims = decode_token(token, jwt_secret)?;

            Ok(AuthenticatedUser(claims))
        }
    }
}

/// Optional authentication extractor.
///
/// # For Rust Beginners
///
/// Sometimes we want to allow both authenticated and anonymous access.
/// Use `MaybeAuthenticatedUser` to extract `Some(claims)` if authenticated,
/// `None` if not.
///
/// ## Usage
///
/// ```rust,ignore
/// async fn catalog_handler(
///     user: MaybeAuthenticatedUser,
/// ) -> impl IntoResponse {
///     match user.0 {
///         Some(claims) => {
///             // Show user's repos
///         }
///         None => {
///             // Show public repos only
///         }
///     }
/// }
/// ```
///
/// # Why a separate type?
///
/// Rust's orphan rules prevent implementing foreign traits (`FromRequestParts`)
/// for foreign types (`Option<T>`). So we create our own wrapper type.
#[derive(Debug, Clone)]
pub struct MaybeAuthenticatedUser(pub Option<Claims>);

impl<S> FromRequestParts<S> for MaybeAuthenticatedUser
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible; // Never fails

    fn from_request_parts(
        parts: &mut Parts,
        state: &S,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        async move {
            // Try to extract, but return None on failure instead of error
            let result = AuthenticatedUser::from_request_parts(parts, state)
                .await
                .ok()
                .map(|u| u.0);
            Ok(MaybeAuthenticatedUser(result))
        }
    }
}
