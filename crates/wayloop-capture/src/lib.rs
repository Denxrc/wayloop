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
pub use pixel::{
    OutputTransform, ShmPixelFormat, apply_output_transform, crop_rgba8, encode_to_png,
    normalize_to_rgba8,
};
use wayloop_core::CropRect;
pub use wlr_screencopy::WlrScreencopyBackend;

/// Captured screen frame containing normalized RGBA8 pixels in upright logical orientation.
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

    /// Crops this frame to the specified physical pixel rectangle.
    pub fn crop(&self, rect: &CropRect) -> CaptureResult<Self> {
        let (rgba, width, height) = pixel::crop_rgba8(&self.rgba, self.width, self.height, rect)?;
        Ok(Self::new(rgba, width, height))
    }

    /// Encodes the captured frame into lossless PNG bytes.
    pub fn to_png(&self) -> CaptureResult<Vec<u8>> {
        pixel::encode_to_png(&self.rgba, self.width, self.height)
    }
}

/// Captured frame paired with metadata identifying its Wayland output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedOutput {
    /// Output connector name from `wl_output::Event::Name` (when supported).
    pub output_name: Option<String>,
    /// Wayland registry global name for this output.
    pub global_name: u32,
    /// Top-left logical desktop coordinates from `wl_output::Event::Geometry`.
    pub logical_position: (i32, i32),
    /// Logical output size computed from current mode, transform, and scale factor (when known).
    pub logical_size: Option<(i32, i32)>,
    /// Integer scale factor reported by `wl_output::Event::Scale`.
    pub scale_factor: i32,
    /// Output orientation transform reported by `wl_output::Event::Geometry`.
    pub transform: OutputTransform,
    /// Normalized upright RGBA8 frame bytes for this output.
    pub frame: CapturedFrame,
}

/// Screen capture backend trait.
pub trait CaptureBackend: Send + Sync {
    /// Returns the backend identifier name.
    fn name(&self) -> &'static str;

    /// Captures a full screen frame from the active output.
    fn capture_screen(&self) -> CaptureResult<CapturedFrame>;

    /// Captures upright frames for all currently active Wayland outputs.
    fn capture_all_outputs(&self) -> CaptureResult<Vec<CapturedOutput>>;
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

    #[test]
    fn test_captured_frame_crop() {
        let rgba = vec![
            10, 0, 0, 255, 20, 0, 0, 255, // row 0
            30, 0, 0, 255, 40, 0, 0, 255, // row 1
        ];
        let frame = CapturedFrame::new(rgba, 2, 2);
        let cropped = frame
            .crop(&CropRect::new(1, 1, 1, 1))
            .expect("Cropping bottom-right pixel must succeed");
        assert_eq!(cropped.width, 1);
        assert_eq!(cropped.height, 1);
        assert_eq!(cropped.rgba, vec![40, 0, 0, 255]);
    }
}
