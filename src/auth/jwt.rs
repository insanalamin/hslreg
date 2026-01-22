//! # JWT Token Module
//!
//! JSON Web Token generation and validation.
//!
//! ## For Rust Beginners
//!
//! JWT (JSON Web Token) is a compact, URL-safe token format:
//!
//! ```text
//! eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1c2VyIn0.signature
//! |___________________| |____________________| |________|
//!       Header               Payload           Signature
//!      (base64)              (base64)          (base64)
//! ```
//!
//! - **Header**: Algorithm used (HS256)
//! - **Payload**: Claims (user data, expiry, etc.)
//! - **Signature**: HMAC of header+payload using secret key
//!
//! The signature ensures the token hasn't been tampered with.
//! Anyone can decode the payload, but only the server can create valid tokens.
//!
//! ## Security Properties
//!
//! - **Stateless**: Server doesn't store tokens (scales well)
//! - **Self-contained**: All user info is in the token
//! - **Verifiable**: Signature proves authenticity
//! - **Expirable**: Built-in expiry time
//!
//! ## Docker Registry Token Format
//!
//! Docker uses a specific JWT format for registry auth:
//!
//! ```json
//! {
//!   "sub": "username",
//!   "aud": "registry.example.com",
//!   "iat": 1234567890,
//!   "exp": 1234654290,
//!   "access": [
//!     {"type": "repository", "name": "ns/repo", "actions": ["pull", "push"]}
//!   ]
//! }
//! ```

use jsonwebtoken::{
    decode, encode, DecodingKey, EncodingKey, Header, TokenData, Validation,
};
use serde::{Deserialize, Serialize};

use super::{AuthError, AuthResult};

/// Default token expiry time in seconds (24 hours).
pub const TOKEN_EXPIRY_SECS: u64 = 86400;

/// Access scope for a resource.
///
/// # For Rust Beginners
///
/// `#[derive(Serialize, Deserialize)]` enables:
/// - `serde_json::to_string(&access)` - Convert to JSON
/// - `serde_json::from_str::<Access>(json)` - Parse from JSON
///
/// This is how JWT payloads are encoded/decoded.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Access {
    /// Resource type (always "repository" for us).
    #[serde(rename = "type")]
    pub resource_type: String,

    /// Resource name (e.g., "namespace/repo").
    pub name: String,

    /// Allowed actions (e.g., ["pull"], ["push"], ["pull", "push"]).
    pub actions: Vec<String>,
}

impl Access {
    /// Create access scope for a repository.
    ///
    /// # Arguments
    ///
    /// * `name` - Repository name (e.g., "insanalamin/blog")
    /// * `actions` - Allowed actions
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let access = Access::repository("insanalamin/blog", vec!["pull", "push"]);
    /// ```
    pub fn repository(name: &str, actions: Vec<&str>) -> Self {
        Self {
            resource_type: "repository".to_string(),
            name: name.to_string(),
            actions: actions.into_iter().map(String::from).collect(),
        }
    }

    /// Check if this access scope allows a specific action.
    pub fn allows(&self, action: &str) -> bool {
        // "*" means all actions (for admin)
        self.actions.contains(&"*".to_string())
            || self.actions.iter().any(|a| a == action)
    }
}

/// JWT claims (payload).
///
/// # For Rust Beginners
///
/// Claims are the data stored in the JWT. Standard claims have specific meanings:
///
/// - `sub` (subject): Who the token is for
/// - `iat` (issued at): When token was created (Unix timestamp)
/// - `exp` (expires): When token expires (Unix timestamp)
///
/// Custom claims (like `access`) are application-specific.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    /// Subject (username).
    pub sub: String,

    /// Issued at (Unix timestamp).
    pub iat: u64,

    /// Expires at (Unix timestamp).
    pub exp: u64,

    /// Access scopes.
    pub access: Vec<Access>,
}

impl Claims {
    /// Create new claims for a user.
    ///
    /// # Arguments
    ///
    /// * `username` - User the token is for
    /// * `access` - What the user can access
    /// * `expiry_secs` - Token lifetime in seconds
    ///
    /// # For Rust Beginners
    ///
    /// `std::time::SystemTime::now()` gets current time.
    /// `.duration_since(UNIX_EPOCH)` converts to Unix timestamp.
    /// `.as_secs()` extracts seconds (drops nanoseconds).
    pub fn new(username: &str, access: Vec<Access>, expiry_secs: u64) -> Self {
        use std::time::{SystemTime, UNIX_EPOCH};

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("Time went backwards")
            .as_secs();

        Self {
            sub: username.to_string(),
            iat: now,
            exp: now + expiry_secs,
            access,
        }
    }

    /// Check if claims allow an action on a resource.
    ///
    /// # Arguments
    ///
    /// * `resource` - Resource name (e.g., "insanalamin/blog")
    /// * `action` - Action to check (e.g., "push")
    pub fn allows(&self, resource: &str, action: &str) -> bool {
        self.access
            .iter()
            .any(|a| a.name == resource && a.allows(action))
    }
}

/// Encode claims into a JWT token string.
///
/// # For Rust Beginners
///
/// This function:
/// 1. Serializes claims to JSON
/// 2. Base64-encodes header and claims
/// 3. Signs with HMAC-SHA256 using secret
/// 4. Concatenates all parts with dots
///
/// # Arguments
///
/// * `claims` - Token payload
/// * `secret` - Secret key for signing
///
/// # Returns
///
/// JWT token string (e.g., "eyJhbG...")
///
/// # Security
///
/// The secret MUST be:
/// - At least 32 bytes (256 bits)
/// - Cryptographically random
/// - Never exposed to clients
pub fn encode_token(claims: &Claims, secret: &str) -> AuthResult<String> {
    let key = EncodingKey::from_secret(secret.as_bytes());

    encode(&Header::default(), claims, &key).map_err(|e| AuthError::Internal(e.to_string()))
}

/// Decode and validate a JWT token string.
///
/// # For Rust Beginners
///
/// This function:
/// 1. Splits token into header.payload.signature
/// 2. Verifies signature using secret
/// 3. Checks expiry time
/// 4. Deserializes claims from JSON
///
/// If ANY step fails, the token is rejected.
///
/// # Arguments
///
/// * `token` - JWT token string
/// * `secret` - Secret key for verification
///
/// # Returns
///
/// Decoded claims if valid
///
/// # Errors
///
/// - `TokenExpired`: Token past expiry time
/// - `InvalidSignature`: Signature doesn't match
/// - `InvalidTokenFormat`: Malformed token
pub fn decode_token(token: &str, secret: &str) -> AuthResult<Claims> {
    let key = DecodingKey::from_secret(secret.as_bytes());
    let validation = Validation::default();

    let token_data: TokenData<Claims> =
        decode(token, &key, &validation).map_err(|e| match e.kind() {
            jsonwebtoken::errors::ErrorKind::ExpiredSignature => AuthError::TokenExpired,
            jsonwebtoken::errors::ErrorKind::InvalidSignature => AuthError::InvalidSignature,
            _ => AuthError::InvalidTokenFormat,
        })?;

    Ok(token_data.claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encode_decode_roundtrip() {
        let claims = Claims::new("testuser", vec![Access::repository("ns/repo", vec!["pull"])], 3600);

        let secret = "test-secret-key-at-least-32-chars";
        let token = encode_token(&claims, secret).unwrap();
        let decoded = decode_token(&token, secret).unwrap();

        assert_eq!(decoded.sub, "testuser");
        assert!(decoded.allows("ns/repo", "pull"));
        assert!(!decoded.allows("ns/repo", "push"));
    }

    #[test]
    fn test_invalid_signature() {
        let claims = Claims::new("testuser", vec![], 3600);
        let token = encode_token(&claims, "secret1").unwrap();

        let result = decode_token(&token, "secret2");
        assert!(matches!(result, Err(AuthError::InvalidSignature)));
    }
}
