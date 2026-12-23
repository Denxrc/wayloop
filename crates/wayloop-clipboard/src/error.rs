//! Typed error definitions for wayloop-clipboard.

use thiserror::Error;

/// Error types for the Wayland clipboard subsystem.
#[derive(Debug, Error)]
pub enum ClipboardError {
    /// Attempted to copy an empty image or text payload.
    #[error("Clipboard payload is empty")]
    EmptyPayload,

    /// Compositor does not support ext-data-control-v1 or zwlr-data-control-v1.
    #[error("Wayland data-control protocol is unavailable on this compositor ({0})")]
    UnsupportedProtocol(String),

    /// Failed to connect to the Wayland display server.
    #[error("Failed to connect to Wayland display for clipboard: {0}")]
    WaylandConnection(String),

    /// Failed to spawn dedicated clipboard owner thread.
    #[error("Failed to spawn clipboard owner thread: {0}")]
    ThreadSpawn(#[from] std::io::Error),

    /// Clipboard background serving error.
    #[error("Clipboard service error: {0}")]
    ServeFailed(String),

    /// Requested clipboard history entry does not exist.
    #[error("Clipboard history entry {0} not found")]
    EntryNotFound(u64),

    /// Optional clipboard history persistence error.
    #[error("Clipboard history storage error: {0}")]
    Storage(String),
}

/// Type alias for Results within wayloop-clipboard.
pub type ClipboardResult<T> = Result<T, ClipboardError>;
