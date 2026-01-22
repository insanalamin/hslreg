//! # Authentication Module
//!
//! Handles user authentication, JWT token generation, and request authorization.
//!
//! ## For Rust Beginners
//!
//! This module demonstrates:
//!
//! - **Password hashing**: Never store plain passwords
//! - **JWT tokens**: Stateless authentication
//! - **Middleware**: Intercepting requests before handlers
//! - **Extractors**: Pulling data from requests
//!
//! ## Authentication Flow
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────┐
//! │                    docker login                              │
//! └─────────────────────────┬───────────────────────────────────┘
//!                           │
//!                           ▼
//! ┌─────────────────────────────────────────────────────────────┐
//! │  GET /v2/                                                    │
//! │  (no Authorization header)                                   │
//! └─────────────────────────┬───────────────────────────────────┘
//!                           │
//!                           ▼
//! ┌─────────────────────────────────────────────────────────────┐
//! │  401 Unauthorized                                            │
//! │  WWW-Authenticate: Bearer realm="/v2/token",service="..."   │
//! └─────────────────────────┬───────────────────────────────────┘
//!                           │
//!                           ▼
//! ┌─────────────────────────────────────────────────────────────┐
//! │  GET /v2/token                                               │
//! │  Authorization: Basic base64(user:pass)                      │
//! └─────────────────────────┬───────────────────────────────────┘
//!                           │
//!                           ▼
//! ┌─────────────────────────────────────────────────────────────┐
//! │  Validate credentials                                        │
//! │  Generate JWT with scopes                                    │
//! └─────────────────────────┬───────────────────────────────────┘
//!                           │
//!                           ▼
//! ┌─────────────────────────────────────────────────────────────┐
//! │  200 OK                                                      │
//! │  {"token": "eyJhbG..."}                                     │
//! └─────────────────────────┬───────────────────────────────────┘
//!                           │
//!                           ▼
//! ┌─────────────────────────────────────────────────────────────┐
//! │  Subsequent requests                                         │
//! │  Authorization: Bearer eyJhbG...                             │
//! └─────────────────────────────────────────────────────────────┘
//! ```
//!
//! ## JWT Token Structure
//!
//! ```json
//! {
//!   "sub": "username",           // Subject (who)
//!   "iat": 1234567890,           // Issued at (when)
//!   "exp": 1234654290,           // Expires at (until)
//!   "access": [                  // What can they do
//!     {
//!       "type": "repository",
//!       "name": "ns/repo",
//!       "actions": ["pull", "push"]
//!     }
//!   ]
//! }
//! ```

pub mod jwt;
pub mod middleware;

use thiserror::Error;

/// Authentication errors.
///
/// # For Rust Beginners
///
/// Each variant represents a different failure mode.
/// The `#[error(...)]` attribute defines the Display message.
#[derive(Debug, Error)]
pub enum AuthError {
    /// Credentials are invalid (wrong username or password).
    #[error("invalid credentials")]
    InvalidCredentials,

    /// Token is missing from request.
    #[error("missing authorization header")]
    MissingToken,

    /// Token format is invalid.
    #[error("invalid token format")]
    InvalidTokenFormat,

    /// Token has expired.
    #[error("token expired")]
    TokenExpired,

    /// Token signature is invalid.
    #[error("invalid token signature")]
    InvalidSignature,

    /// User lacks permission for requested action.
    #[error("insufficient permissions for {action} on {resource}")]
    InsufficientPermissions {
        /// The action attempted (e.g., "push", "pull")
        action: String,
        /// The resource accessed (e.g., "ns/repo")
        resource: String,
    },

    /// Internal error during auth processing.
    #[error("internal auth error: {0}")]
    Internal(String),
}

/// Result type alias for auth operations.
pub type AuthResult<T> = Result<T, AuthError>;

/// Hash a password using bcrypt.
///
/// # For Rust Beginners
///
/// **Never store plain-text passwords.**
///
/// bcrypt is a one-way hash function designed for passwords:
/// - Slow by design (prevents brute force)
/// - Includes random salt (same password = different hash)
/// - Cost factor controls slowness (higher = slower = safer)
///
/// # Arguments
///
/// * `password` - Plain-text password from user
///
/// # Returns
///
/// Hashed password string (includes salt and cost)
///
/// # Example
///
/// ```rust,ignore
/// let hash = hash_password("secret123")?;
/// // hash looks like: "$2b$12$LQv3c1yqBWV..."
/// ```
pub fn hash_password(password: &str) -> AuthResult<String> {
    // Cost 12 = ~250ms on modern hardware
    // Good balance between security and UX
    bcrypt::hash(password, 12).map_err(|e| AuthError::Internal(e.to_string()))
}

/// Verify a password against its hash.
///
/// # For Rust Beginners
///
/// We can't "decrypt" a hash (it's one-way). Instead, we:
/// 1. Hash the provided password with the same salt
/// 2. Compare the resulting hash with the stored hash
///
/// bcrypt extracts the salt from the stored hash automatically.
///
/// # Arguments
///
/// * `password` - Plain-text password to verify
/// * `hash` - Previously hashed password from database
///
/// # Returns
///
/// `true` if password matches, `false` otherwise
pub fn verify_password(password: &str, hash: &str) -> bool {
    bcrypt::verify(password, hash).unwrap_or(false)
}

/// Parsed credentials from HTTP Basic auth header.
///
/// # For Rust Beginners
///
/// HTTP Basic auth sends credentials as:
/// ```text
/// Authorization: Basic base64(username:password)
/// ```
///
/// We decode this into a struct for type safety.
#[derive(Debug, Clone)]
pub struct Credentials {
    /// Username from the Authorization header.
    pub username: String,
    /// Password from the Authorization header (plain-text).
    pub password: String,
}

impl Credentials {
    /// Parse credentials from HTTP Authorization header value.
    ///
    /// # Arguments
    ///
    /// * `header` - The full header value (e.g., "Basic dXNlcjpwYXNz")
    ///
    /// # Returns
    ///
    /// Parsed credentials or error
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let creds = Credentials::from_header("Basic dXNlcjpwYXNz")?;
    /// assert_eq!(creds.username, "user");
    /// assert_eq!(creds.password, "pass");
    /// ```
    pub fn from_header(header: &str) -> AuthResult<Self> {
        // Check for "Basic " prefix
        let encoded = header
            .strip_prefix("Basic ")
            .ok_or(AuthError::InvalidTokenFormat)?;

        // Decode base64
        use base64::Engine;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| AuthError::InvalidTokenFormat)?;

        // Convert to string
        let decoded_str =
            String::from_utf8(decoded).map_err(|_| AuthError::InvalidTokenFormat)?;

        // Split on first colon (password may contain colons)
        let (username, password) = decoded_str
            .split_once(':')
            .ok_or(AuthError::InvalidTokenFormat)?;

        Ok(Self {
            username: username.to_string(),
            password: password.to_string(),
        })
    }
}
