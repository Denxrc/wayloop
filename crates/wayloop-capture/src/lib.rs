//! Screen capture subsystem for Wayloop.
//!
//! Provides the `CaptureBackend` abstraction for various Wayland protocols
//! (zwlr-screencopy-v1, ext-image-copy-capture-v1, xdg-desktop-portal)
//! and performs pixel buffer normalization.

#![forbid(unsafe_code)]

pub mod error;
pub mod pixel;
pub mod wlr_screencopy;

pub use error::{CaptureError, CaptureResult};
pub use pixel::{ShmPixelFormat, encode_to_png, normalize_to_rgba8};
pub use wlr_screencopy::WlrScreencopyBackend;

/// Captured screen frame containing normalized RGBA8 pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedFrame {
    /// Normalized pixel bytes in RGBA8 format.
    pub rgba: Vec<u8>,
    /// Physical frame width.
    pub width: u32,
    /// Physical frame height.
    pub height: u32,
}

impl CapturedFrame {
    /// Creates a new captured frame instance.
    pub fn new(rgba: Vec<u8>, width: u32, height: u32) -> Self {
        Self {
            rgba,
            width,
            height,
        }
    }

    /// Encodes the captured frame into lossless PNG bytes.
    pub fn to_png(&self) -> CaptureResult<Vec<u8>> {
        pixel::encode_to_png(&self.rgba, self.width, self.height)
    }
}

/// Screen capture backend trait.
pub trait CaptureBackend: Send + Sync {
    /// Returns the backend identifier name.
    fn name(&self) -> &'static str;

    /// Captures a full screen frame from the active output.
    fn capture_screen(&self) -> CaptureResult<CapturedFrame>;
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_captured_frame_to_png() {
        // Create 2x2 test frame
        let rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let frame = CapturedFrame::new(rgba, 2, 2);
        let png = frame.to_png().expect("Encoding to PNG must succeed");
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
    }
}
