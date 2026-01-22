//! # Security Module - OWASP Top 10 Protection Layer
//!
//! This module implements security controls based on OWASP Top 10 vulnerabilities.
//! Each submodule addresses a specific vulnerability category.
//!
//! ## Architecture Philosophy
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────┐
//! │                    Incoming Request                          │
//! └─────────────────────────┬───────────────────────────────────┘
//!                           ▼
//! ┌─────────────────────────────────────────────────────────────┐
//! │  Security Middleware Stack (ordered by OWASP priority)      │
//! │  ┌─────────────┐ ┌─────────────┐ ┌─────────────┐           │
//! │  │ A01:Broken  │→│ A02:Crypto  │→│ A03:Inject  │→ ...      │
//! │  │ Access Ctrl │ │ Failures   │ │             │           │
//! │  └─────────────┘ └─────────────┘ └─────────────┘           │
//! └─────────────────────────┬───────────────────────────────────┘
//!                           ▼
//!                    Application Logic
//! ```
//!
//! ## OWASP Top 10 (2021) Mapping
//!
//! | ID  | Vulnerability | Module | Status |
//! |-----|---------------|--------|--------|
//! | A01 | Broken Access Control | [`access_control`] | 🔲 TODO |
//! | A02 | Cryptographic Failures | [`crypto`] | 🔲 TODO |
//! | A03 | Injection | [`injection`] | 🔲 TODO |
//! | A04 | Insecure Design | [`design`] | 🔲 TODO |
//! | A05 | Security Misconfiguration | [`config`] | 🔲 TODO |
//! | A06 | Vulnerable Components | [`components`] | 🔲 TODO |
//! | A07 | Auth Failures | [`authentication`] | 🔲 TODO |
//! | A08 | Data Integrity Failures | [`integrity`] | 🔲 TODO |
//! | A09 | Logging Failures | [`logging`] | 🔲 TODO |
//! | A10 | SSRF | [`ssrf`] | 🔲 TODO |
//!
//! ## Registry-Specific Threats
//!
//! Container registries face unique security challenges:
//!
//! ### Image Layer Poisoning
//! - **Threat**: Malicious actor uploads tampered layer with same digest
//! - **Mitigation**: SHA256 verification on upload, content-addressable storage
//! - **Module**: [`integrity`]
//!
//! ### Manifest Manipulation
//! - **Threat**: Attacker modifies manifest to point to malicious layers
//! - **Mitigation**: Manifest digest verification, signature validation
//! - **Module**: [`integrity`]
//!
//! ### Namespace Squatting
//! - **Threat**: User creates namespace mimicking trusted source (e.g., "g00gle")
//! - **Mitigation**: Reserved namespace list, homoglyph detection
//! - **Module**: [`access_control`]
//!
//! ### Token Leakage
//! - **Threat**: JWT token exposed in logs or error messages
//! - **Mitigation**: Token redaction in logs, short expiry times
//! - **Module**: [`logging`]
//!
//! ### Blob Enumeration
//! - **Threat**: Attacker probes for blob existence to discover private images
//! - **Mitigation**: Constant-time responses, rate limiting
//! - **Module**: [`access_control`]
//!
//! ## Implementation Guide for Each Module
//!
//! ### A01: Broken Access Control (`access_control`)
//!
//! ```rust,ignore
//! // Check namespace ownership before allowing push
//! pub async fn verify_push_permission(
//!     user: &User,
//!     namespace: &str,
//!     repo: &str,
//! ) -> Result<(), AccessDenied> {
//!     // 1. User must own namespace OR have explicit grant
//!     // 2. Check scope in JWT matches requested action
//!     // 3. Rate limit check
//! }
//! ```
//!
//! ### A02: Cryptographic Failures (`crypto`)
//!
//! ```rust,ignore
//! // Password hashing with bcrypt (cost factor 12)
//! pub fn hash_password(plain: &str) -> Result<String, CryptoError> {
//!     bcrypt::hash(plain, 12)
//! }
//!
//! // JWT with strong secret (min 256 bits)
//! pub fn create_token(claims: &Claims, secret: &[u8]) -> Result<String, CryptoError> {
//!     // Ensure secret.len() >= 32 bytes
//! }
//! ```
//!
//! ### A03: Injection (`injection`)
//!
//! ```rust,ignore
//! // Use parameterized queries ONLY (sqlx does this by default)
//! sqlx::query!("SELECT * FROM users WHERE username = ?", username)
//!
//! // Validate image names against regex
//! const VALID_NAME: &str = r"^[a-z0-9]+(?:[._-][a-z0-9]+)*$";
//! ```
//!
//! ### A05: Security Misconfiguration (`config`)
//!
//! ```rust,ignore
//! // Never expose internal errors to clients
//! pub fn sanitize_error(e: anyhow::Error) -> ApiError {
//!     tracing::error!("Internal: {:?}", e);  // Log full error
//!     ApiError::Internal  // Return generic to client
//! }
//! ```
//!
//! ### A09: Logging Failures (`logging`)
//!
//! ```rust,ignore
//! // Log security events with structured data
//! tracing::info!(
//!     event = "auth_success",
//!     user = %username,
//!     ip = %client_ip,
//!     "User authenticated"
//! );
//!
//! // NEVER log tokens or passwords
//! // BAD: tracing::info!("Token: {}", token);
//! // GOOD: tracing::info!("Token issued for user {}", user);
//! ```
//!
//! ## Middleware Chain Example
//!
//! ```rust,ignore
//! use axum::{Router, middleware};
//!
//! fn secure_router() -> Router {
//!     Router::new()
//!         .route("/v2/*path", get(handler))
//!         // Security middleware applied in order (outermost runs first)
//!         .layer(middleware::from_fn(rate_limit))      // A01
//!         .layer(middleware::from_fn(validate_input)) // A03
//!         .layer(middleware::from_fn(audit_log))      // A09
//! }
//! ```
//!
//! ## For Implementers (Lesser LLM Guide)
//!
//! When implementing a security submodule:
//!
//! 1. **Create submodule file**: `security/a01_access_control.rs`
//! 2. **Export from mod.rs**: Add `pub mod a01_access_control;`
//! 3. **Implement as middleware**: Return `axum::middleware::Next` or error
//! 4. **Add tests**: Security code MUST have tests
//! 5. **Document threats**: Each function should document what it prevents
//!
//! ```rust,ignore
//! /// Prevents namespace squatting by checking against reserved names.
//! ///
//! /// # Security
//! /// - Blocks: A01 (Broken Access Control)
//! /// - Threat: Impersonation via similar namespace names
//! pub fn validate_namespace(name: &str) -> Result<(), SecurityError> {
//!     // Implementation
//! }
//! ```

// ============================================================================
// SUBMODULES - Uncomment as implemented
// ============================================================================

// pub mod a01_access_control;
// pub mod a02_crypto;
// pub mod a03_injection;
// pub mod a04_design;
// pub mod a05_config;
// pub mod a06_components;
// pub mod a07_authentication;
// pub mod a08_integrity;
// pub mod a09_logging;
// pub mod a10_ssrf;

// ============================================================================
// SHARED TYPES
// ============================================================================

use thiserror::Error;

/// Security-related errors.
///
/// # For Rust Beginners
///
/// `thiserror::Error` is a derive macro that implements `std::error::Error`
/// for us. Each variant becomes a distinct error type with a formatted message.
///
/// The `#[error("...")]` attribute defines how the error displays when printed.
#[derive(Debug, Error)]
pub enum SecurityError {
    /// Access denied - user lacks permission for requested action.
    #[error("access denied: {0}")]
    AccessDenied(String),

    /// Invalid input that could be an injection attempt.
    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// Rate limit exceeded.
    #[error("rate limit exceeded, retry after {retry_after_secs}s")]
    RateLimited {
        /// Seconds until client can retry.
        retry_after_secs: u64,
    },

    /// Cryptographic operation failed.
    #[error("crypto error: {0}")]
    CryptoFailure(String),
}

/// Result type alias for security operations.
///
/// # For Rust Beginners
///
/// Type aliases reduce repetition. Instead of writing
/// `Result<T, SecurityError>` everywhere, we write `SecurityResult<T>`.
pub type SecurityResult<T> = Result<T, SecurityError>;
