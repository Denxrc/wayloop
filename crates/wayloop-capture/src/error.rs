//! Error definitions for the screen capture subsystem.

use thiserror::Error;

/// Errors occurring during interaction with Wayland capture protocols.
#[derive(Debug, Error)]
pub enum CaptureError {
    /// Capture protocol is unsupported by the current compositor.
    #[error("Screen capture protocol is not supported by compositor")]
    UnsupportedProtocol,

    /// Connection to Wayland display failed.
    #[error("Failed to connect to Wayland display: {0}")]
    Connection(String),

    /// No active display outputs (wl_output) found in Wayland session.
    #[error("No active display outputs found for screen capture")]
    NoOutputsFound,

    /// Wayland protocol error during buffer negotiation or dispatch.
    #[error("Wayland protocol error: {0}")]
    WaylandProtocol(String),

    /// Unsupported pixel color format.
    #[error("Unsupported pixel format: {0}")]
    UnsupportedFormat(String),

    /// Buffer size provided is smaller than required for frame dimensions.
    #[error("Buffer size too small: expected {expected} bytes, got {actual} bytes")]
    BufferTooSmall {
        /// Expected size in bytes.
        expected: usize,
        /// Actual size in bytes.
        actual: usize,
    },

    /// Image encoding (PNG) error.
    #[error("Image encoding error: {0}")]
    Encoding(String),

    /// Frame capture failure for an output.
    #[error("Failed to capture frame for output '{output}': {reason}")]
    CaptureFailed {
        /// Output name or identifier.
        output: String,
        /// Reason for failure.
        reason: String,
    },

    /// System I/O error with context.
    #[error("I/O error ({context}): {source}")]
    Io {
        /// Operation context.
        context: String,
        /// Underlying system I/O error.
        #[source]
        source: std::io::Error,
    },
}

/// Type alias for Results within wayloop-capture.
pub type CaptureResult<T> = Result<T, CaptureError>;

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_capture_error_display() {
        let err = CaptureError::UnsupportedProtocol;
        assert_eq!(
            err.to_string(),
            "Screen capture protocol is not supported by compositor"
        );

        let buf_err = CaptureError::BufferTooSmall {
            expected: 1000,
            actual: 500,
        };
        assert_eq!(
            buf_err.to_string(),
            "Buffer size too small: expected 1000 bytes, got 500 bytes"
        );
    }
}
