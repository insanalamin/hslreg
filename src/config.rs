//! # Configuration Module
//!
//! Handles all runtime configuration via environment variables.
//!
//! ## For Rust Beginners
//!
//! This module demonstrates several Rust patterns:
//!
//! - **Environment variables**: Reading config from `std::env`
//! - **Default values**: Using `unwrap_or_else` for fallbacks
//! - **Builder pattern**: Constructing complex types step-by-step
//! - **Validation**: Ensuring config is valid before use
//!
//! ## Configuration Hierarchy
//!
//! ```text
//! 1. Environment variables (highest priority)
//! 2. .env file (via dotenvy)
//! 3. Default values (lowest priority)
//! ```
//!
//! ## Usage
//!
//! ```rust,ignore
//! let config = Config::from_env()?;
//! println!("Binding to {}", config.bind_addr);
//! ```

use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;
use thiserror::Error;

/// Configuration errors.
///
/// # For Rust Beginners
///
/// We define specific error types rather than using generic strings.
/// This allows callers to match on error variants and handle them differently.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// Required environment variable is missing.
    #[error("missing required env var: {0}")]
    MissingEnvVar(String),

    /// Environment variable has invalid format.
    #[error("invalid value for {name}: {reason}")]
    InvalidValue {
        /// Name of the environment variable.
        name: String,
        /// Why the value is invalid.
        reason: String,
    },
}

/// Application configuration.
///
/// # For Rust Beginners
///
/// `#[derive(Debug, Clone)]` auto-implements:
/// - `Debug`: Allows `println!("{:?}", config)` for debugging
/// - `Clone`: Allows `config.clone()` to create a copy
///
/// We derive `Clone` because config is often shared across async tasks.
#[derive(Debug, Clone)]
pub struct Config {
    /// Socket address to bind the HTTP server.
    ///
    /// Default: `0.0.0.0:5000`
    ///
    /// # Example
    /// ```bash
    /// export HSLREG_BIND=127.0.0.1:8080
    /// ```
    pub bind_addr: SocketAddr,

    /// Directory for SQLite database and blob storage.
    ///
    /// Default: `/data`
    ///
    /// Layout:
    /// ```text
    /// /data
    /// ├── hslreg.db        # SQLite database
    /// └── blobs/           # Blob storage
    /// ```
    pub data_dir: PathBuf,

    /// Secret key for signing JWT tokens.
    ///
    /// **REQUIRED** - No default for security reasons.
    ///
    /// # Security
    /// - Minimum 32 characters recommended
    /// - Use cryptographically random value
    /// - Never commit to version control
    pub jwt_secret: String,

    /// Cron expression for garbage collection schedule.
    ///
    /// Default: `0 0 * * * *` (every hour at minute 0)
    ///
    /// Format: `sec min hour day month weekday`
    pub gc_cron: String,

    /// Initial admin username.
    ///
    /// Default: `admin`
    pub admin_user: String,

    /// Initial admin password.
    ///
    /// **REQUIRED** - No default for security reasons.
    pub admin_pass: String,

    /// Maximum request body size in bytes.
    ///
    /// Default: `0` (unlimited - disabled)
    ///
    /// Docker layers can be multi-GB. Set to `0` to disable limit,
    /// or specify bytes (e.g., `10737418240` for 10GB).
    ///
    /// # Example
    /// ```bash
    /// export HSLREG_MAX_BODY_SIZE=10737418240  # 10GB
    /// export HSLREG_MAX_BODY_SIZE=0            # Unlimited (default)
    /// ```
    pub max_body_size: usize,

    /// Public domain/URL for the registry (used in WWW-Authenticate realm).
    ///
    /// Default: Uses `Host` header from request (fallback)
    ///
    /// This is used to build absolute URLs in `WWW-Authenticate` headers.
    /// Docker Registry V2 spec requires absolute URLs, not relative paths.
    ///
    /// # Example
    /// ```bash
    /// export HSLREG_PUBLIC_URL=https://registry.example.com
    /// export HSLREG_PUBLIC_URL=https://cr.example.com
    /// ```
    ///
    /// If not set, the registry will use the `Host` header from incoming requests.
    pub public_url: Option<String>,
}

impl Config {
    /// Load configuration from environment variables.
    ///
    /// # For Rust Beginners
    ///
    /// This function demonstrates:
    ///
    /// 1. **`dotenvy::dotenv()`**: Loads `.env` file into environment.
    ///    The `ok()` ignores errors (file may not exist in production).
    ///
    /// 2. **`env::var("NAME")`**: Returns `Result<String, VarError>`.
    ///    - `Ok(value)` if variable exists
    ///    - `Err(_)` if missing
    ///
    /// 3. **`unwrap_or_else(|| default)`**: If `Err`, call closure for default.
    ///    The closure is only called if needed (lazy evaluation).
    ///
    /// 4. **`parse::<Type>()`**: Converts string to typed value.
    ///    Returns `Result` because parsing can fail.
    ///
    /// # Errors
    ///
    /// Returns error if:
    /// - Required variables (`HSLREG_JWT_SECRET`, `HSLREG_ADMIN_PASS`) are missing
    /// - Values have invalid format (e.g., invalid socket address)
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// // Set required variables
    /// std::env::set_var("HSLREG_JWT_SECRET", "my-secret-key-at-least-32-chars!");
    /// std::env::set_var("HSLREG_ADMIN_PASS", "admin123");
    ///
    /// let config = Config::from_env()?;
    /// ```
    pub fn from_env() -> Result<Self, ConfigError> {
        // Load .env file if present (ignore errors if missing)
        dotenvy::dotenv().ok();

        // Parse bind address with default
        let bind_addr = env::var("HSLREG_BIND")
            .unwrap_or_else(|_| "0.0.0.0:5000".to_string())
            .parse::<SocketAddr>()
            .map_err(|e| ConfigError::InvalidValue {
                name: "HSLREG_BIND".to_string(),
                reason: e.to_string(),
            })?;

        // Data directory with default
        let data_dir = PathBuf::from(
            env::var("HSLREG_DATA_DIR").unwrap_or_else(|_| "/data".to_string()),
        );

        // JWT secret is REQUIRED (no default for security)
        let jwt_secret = env::var("HSLREG_JWT_SECRET")
            .map_err(|_| ConfigError::MissingEnvVar("HSLREG_JWT_SECRET".to_string()))?;

        // GC cron with default (every hour)
        let gc_cron = env::var("HSLREG_GC_CRON")
            .unwrap_or_else(|_| "0 0 * * * *".to_string());

        // Admin credentials
        let admin_user =
            env::var("HSLREG_ADMIN_USER").unwrap_or_else(|_| "admin".to_string());

        let admin_pass = env::var("HSLREG_ADMIN_PASS")
            .map_err(|_| ConfigError::MissingEnvVar("HSLREG_ADMIN_PASS".to_string()))?;

        // Max body size (default: 0 = unlimited)
        let max_body_size = env::var("HSLREG_MAX_BODY_SIZE")
            .unwrap_or_else(|_| "0".to_string())
            .parse::<usize>()
            .map_err(|e| ConfigError::InvalidValue {
                name: "HSLREG_MAX_BODY_SIZE".to_string(),
                reason: format!("must be a number: {}", e),
            })?;

        // Public URL (optional - used for WWW-Authenticate realm)
        let public_url = env::var("HSLREG_PUBLIC_URL").ok();

        Ok(Self {
            bind_addr,
            data_dir,
            jwt_secret,
            gc_cron,
            admin_user,
            admin_pass,
            max_body_size,
            public_url,
        })
    }

    /// Get path to SQLite database file.
    ///
    /// # For Rust Beginners
    ///
    /// `&self` means this method borrows `self` immutably.
    /// We return `PathBuf` (owned) not `&Path` (borrowed) because
    /// we're creating a new path by joining components.
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("hslreg.db")
    }

    /// Get path to blob storage directory.
    pub fn blob_dir(&self) -> PathBuf {
        self.data_dir.join("blobs")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// # For Rust Beginners
    ///
    /// `#[test]` marks a function as a unit test.
    /// Run with `cargo test`.
    ///
    /// Tests are compiled only in test mode, not in release builds.
    #[test]
    fn test_db_path() {
        // Create config manually for testing
        let config = Config {
            bind_addr: "0.0.0.0:8080".parse().unwrap(),
            data_dir: PathBuf::from("/tmp/test"),
            jwt_secret: "test-secret".to_string(),
            gc_cron: "0 0 * * * *".to_string(),
            admin_user: "admin".to_string(),
            admin_pass: "password".to_string(),
            max_body_size: 0,
            public_url: None,
        };

        assert_eq!(config.db_path(), PathBuf::from("/tmp/test/hslreg.db"));
        assert_eq!(config.blob_dir(), PathBuf::from("/tmp/test/blobs"));
    }
}
