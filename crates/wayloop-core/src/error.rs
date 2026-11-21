//! Typed error definitions for wayloop-core.

use thiserror::Error;

/// Error types for wayloop-core subsystems.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Data serialization or deserialization error.
    #[error("Data serialization error: {0}")]
    Serialization(String),

    /// Input/output operation error with context.
    #[error("I/O error ({context}): {source}")]
    Io {
        /// Operation context.
        context: String,
        /// Underlying system I/O error.
        #[source]
        source: std::io::Error,
    },

    /// Configuration parsing or validation error.
    #[error("Configuration error: {0}")]
    Config(String),

    /// IPC communication or framing error.
    #[error("IPC protocol error: {0}")]
    Ipc(String),

    /// IPC payload size exceeds allowed limit.
    #[error("IPC payload size ({size} bytes) exceeds limit ({limit} bytes)")]
    PayloadTooLarge {
        /// Actual payload size.
        size: usize,
        /// Configured size limit.
        limit: usize,
    },

    /// Path security violation (e.g. path traversal attempt).
    #[error("Path security violation: {0}")]
    PathSecurity(String),

    /// File storage operation error.
    #[error("File storage error: {0}")]
    Storage(String),
}

/// Type alias for Results within wayloop-core.
pub type CoreResult<T> = Result<T, CoreError>;

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_error_display() {
        let err = CoreError::Config("Invalid syntax".to_string());
        assert_eq!(err.to_string(), "Configuration error: Invalid syntax");

        let payload_err = CoreError::PayloadTooLarge {
            size: 60_000_000,
            limit: 50_000_000,
        };
        assert_eq!(
            payload_err.to_string(),
            "IPC payload size (60000000 bytes) exceeds limit (50000000 bytes)"
        );
    }
}
