//! Error definitions for the multi-monitor overlay subsystem.

use thiserror::Error;

/// Errors occurring during overlay initialization, rendering, or Wayland dispatch.
#[derive(Debug, Error)]
pub enum OverlayError {
    /// Underlying screen capture error.
    #[error(transparent)]
    Capture(#[from] wayloop_capture::CaptureError),

    /// Connection to Wayland display failed.
    #[error("Failed to connect to Wayland display for overlay: {0}")]
    WaylandConnection(String),

    /// Required Wayland protocol global is not advertised by the compositor.
    #[error("Required Wayland protocol '{0}' is not supported by compositor")]
    UnsupportedProtocol(&'static str),

    /// Event loop initialization or dispatch error.
    #[error("Overlay event loop error: {0}")]
    EventLoop(String),

    /// CPU rendering or shared-memory buffer error.
    #[error("Overlay render error: {0}")]
    Render(String),

    /// No active Wayland outputs were discovered for presenting the overlay.
    #[error("No active Wayland outputs found for overlay presentation")]
    NoOutputs,
}

/// Type alias for Results within `wayloop-overlay`.
pub type OverlayResult<T> = Result<T, OverlayError>;
