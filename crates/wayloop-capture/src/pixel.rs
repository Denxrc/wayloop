//! Wayland pixel format normalization to RGBA8 and lossless PNG encoding.

use crate::error::{CaptureError, CaptureResult};
use wayland_client::protocol::wl_shm::Format as WlFormat;

/// Supported `wl_shm` shared memory pixel formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShmPixelFormat {
    /// ARGB8888 (Little-Endian: BGRA).
    Argb8888,
    /// XRGB8888 (Little-Endian: BGRX).
    Xrgb8888,
    /// ABGR8888 (Little-Endian: RGBA).
    Abgr8888,
    /// XBGR8888 (Little-Endian: RGBX).
    Xbgr8888,
    /// RGBA8888 (Little-Endian: ABGR).
    Rgba8888,
    /// BGRA8888 (Little-Endian: ARGB).
    Bgra8888,
}

impl TryFrom<WlFormat> for ShmPixelFormat {
    type Error = CaptureError;

    fn try_from(fmt: WlFormat) -> Result<Self, Self::Error> {
        match fmt {
            WlFormat::Argb8888 => Ok(Self::Argb8888),
            WlFormat::Xrgb8888 => Ok(Self::Xrgb8888),
            WlFormat::Abgr8888 => Ok(Self::Abgr8888),
            WlFormat::Xbgr8888 => Ok(Self::Xbgr8888),
            WlFormat::Rgba8888 => Ok(Self::Rgba8888),
            WlFormat::Bgra8888 => Ok(Self::Bgra8888),
            other => Err(CaptureError::UnsupportedFormat(format!("{:?}", other))),
        }
    }
}

/// Converts raw `wl_shm` buffer bytes into normalized RGBA8 taking stride and `y_invert` into account.
pub fn normalize_to_rgba8(
    src: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    format: ShmPixelFormat,
    y_invert: bool,
) -> CaptureResult<Vec<u8>> {
    if width == 0 || height == 0 {
        return Err(CaptureError::WaylandProtocol(
            "Frame dimensions must be non-zero".to_string(),
        ));
    }

    let min_stride = width.checked_mul(4).ok_or_else(|| {
        CaptureError::WaylandProtocol(format!("Row byte width overflow for width {}", width))
    })?;

    if stride < min_stride {
        return Err(CaptureError::WaylandProtocol(format!(
            "Row stride ({}) is less than minimum pixel row size ({})",
            stride, min_stride
        )));
    }

    let required_len = (height as usize)
        .checked_mul(stride as usize)
        .ok_or_else(|| CaptureError::WaylandProtocol("Frame byte size overflow".to_string()))?;
    if src.len() < required_len {
        return Err(CaptureError::BufferTooSmall {
            expected: required_len,
            actual: src.len(),
        });
    }

    let out_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| {
            CaptureError::WaylandProtocol("Output RGBA buffer size overflow".to_string())
        })?;

    if format == ShmPixelFormat::Abgr8888 && !y_invert && stride == min_stride {
        return Ok(src[..out_len].to_vec());
    }

    let row_bytes = min_stride as usize;
    let stride_bytes = stride as usize;
    let mut rgba = vec![0u8; out_len];

    for y in 0..height {
        let src_y = if y_invert { height - 1 - y } else { y };
        let row_start = (src_y as usize) * stride_bytes;
        let dst_row_start = (y as usize) * row_bytes;

        let src_row = &src[row_start..row_start + row_bytes];
        let dst_row = &mut rgba[dst_row_start..dst_row_start + row_bytes];

        let (src_chunks, _) = src_row.as_chunks::<4>();
        let (dst_chunks, _) = dst_row.as_chunks_mut::<4>();

        for (src_px, dst_px) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
            let (r, g, b, a) = match format {
                // Little-Endian ARGB8888: bytes [B, G, R, A]
                ShmPixelFormat::Argb8888 => (src_px[2], src_px[1], src_px[0], src_px[3]),
                // Little-Endian XRGB8888: bytes [B, G, R, X] (opaque)
                ShmPixelFormat::Xrgb8888 => (src_px[2], src_px[1], src_px[0], 255),
                // Little-Endian ABGR8888: bytes [R, G, B, A]
                ShmPixelFormat::Abgr8888 => (src_px[0], src_px[1], src_px[2], src_px[3]),
                // Little-Endian XBGR8888: bytes [R, G, B, X] (opaque)
                ShmPixelFormat::Xbgr8888 => (src_px[0], src_px[1], src_px[2], 255),
                // Little-Endian RGBA8888: bytes [A, B, G, R]
                ShmPixelFormat::Rgba8888 => (src_px[3], src_px[2], src_px[1], src_px[0]),
                // Little-Endian BGRA8888: bytes [A, R, G, B]
                ShmPixelFormat::Bgra8888 => (src_px[1], src_px[2], src_px[3], src_px[0]),
            };

            *dst_px = [r, g, b, a];
        }
    }

    Ok(rgba)
}

/// Encodes raw RGBA8 buffer into lossless PNG byte stream.
pub fn encode_to_png(rgba: &[u8], width: u32, height: u32) -> CaptureResult<Vec<u8>> {
    if width == 0 || height == 0 {
        return Err(CaptureError::Encoding(
            "Image dimensions must be non-zero".to_string(),
        ));
    }

    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| {
            CaptureError::Encoding("Image dimensions overflow buffer size".to_string())
        })?;
    if rgba.len() < expected_len {
        return Err(CaptureError::BufferTooSmall {
            expected: expected_len,
            actual: rgba.len(),
        });
    }

    let mut png_bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
    image::ImageEncoder::write_image(
        encoder,
        &rgba[..expected_len],
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|err| CaptureError::Encoding(err.to_string()))?;

    Ok(png_bytes)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_xrgb_to_rgba() {
        // 1 pixel XRGB8888 (Little-Endian: B=10, G=20, R=30, X=0)
        let src = [10, 20, 30, 0];
        let normalized = normalize_to_rgba8(&src, 1, 1, 4, ShmPixelFormat::Xrgb8888, false)
            .expect("Normalizing XRGB");

        assert_eq!(normalized, [30, 20, 10, 255]);
    }

    #[test]
    fn test_normalize_abgr_to_rgba() {
        // 1 pixel ABGR8888 (Little-Endian: R=100, G=150, B=200, A=128)
        let src = [100, 150, 200, 128];
        let normalized = normalize_to_rgba8(&src, 1, 1, 4, ShmPixelFormat::Abgr8888, false)
            .expect("Normalizing ABGR");

        assert_eq!(normalized, [100, 150, 200, 128]);
    }

    #[test]
    fn test_normalize_y_invert() {
        // 1x2 image (top pixel black, bottom pixel white)
        // Row 0: [0, 0, 0, 255]
        // Row 1: [255, 255, 255, 255]
        let src = [0, 0, 0, 255, 255, 255, 255, 255];

        let normalized = normalize_to_rgba8(&src, 1, 2, 4, ShmPixelFormat::Abgr8888, true)
            .expect("Normalizing y_invert");

        // With y_invert, top row becomes white, bottom row becomes black
        assert_eq!(&normalized[0..4], &[255, 255, 255, 255]);
        assert_eq!(&normalized[4..8], &[0, 0, 0, 255]);
    }

    #[test]
    fn test_normalize_with_stride_padding() {
        // 1x1 image with stride = 8 (4 bytes pixel + 4 bytes padding)
        let src = [1, 2, 3, 4, 99, 99, 99, 99];
        let normalized = normalize_to_rgba8(&src, 1, 1, 8, ShmPixelFormat::Abgr8888, false)
            .expect("Normalizing with stride");

        assert_eq!(normalized, [1, 2, 3, 4]);
    }

    #[test]
    fn test_encode_to_png() {
        // 1x1 red pixel
        let rgba = [255, 0, 0, 255];
        let png = encode_to_png(&rgba, 1, 1).expect("PNG encoding");

        // Verify PNG magic header: 0x89 'P' 'N' 'G' '\r' '\n' 0x1A '\n'
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
    }

    #[test]
    fn test_normalize_all_six_pixel_formats() {
        // Expected RGBA8 output: R=10, G=20, B=30, A=40 (or 255 for X-variants)
        let argb = [30, 20, 10, 40];
        assert_eq!(
            normalize_to_rgba8(&argb, 1, 1, 4, ShmPixelFormat::Argb8888, false).expect("Argb8888"),
            [10, 20, 30, 40]
        );
        assert_eq!(
            normalize_to_rgba8(&argb, 1, 1, 4, ShmPixelFormat::Xrgb8888, false).expect("Xrgb8888"),
            [10, 20, 30, 255]
        );

        let abgr = [10, 20, 30, 40];
        assert_eq!(
            normalize_to_rgba8(&abgr, 1, 1, 4, ShmPixelFormat::Abgr8888, false).expect("Abgr8888"),
            [10, 20, 30, 40]
        );
        assert_eq!(
            normalize_to_rgba8(&abgr, 1, 1, 4, ShmPixelFormat::Xbgr8888, false).expect("Xbgr8888"),
            [10, 20, 30, 255]
        );

        // Little-Endian RGBA8888: bytes [A, B, G, R]
        let rgba_le = [40, 30, 20, 10];
        assert_eq!(
            normalize_to_rgba8(&rgba_le, 1, 1, 4, ShmPixelFormat::Rgba8888, false)
                .expect("Rgba8888"),
            [10, 20, 30, 40]
        );

        // Little-Endian BGRA8888: bytes [A, R, G, B]
        let bgra_le = [40, 10, 20, 30];
        assert_eq!(
            normalize_to_rgba8(&bgra_le, 1, 1, 4, ShmPixelFormat::Bgra8888, false)
                .expect("Bgra8888"),
            [10, 20, 30, 40]
        );
    }

    #[test]
    fn test_normalize_and_encode_reject_zero_and_overflow() {
        assert!(matches!(
            normalize_to_rgba8(&[0; 16], 0, 1, 4, ShmPixelFormat::Abgr8888, false),
            Err(CaptureError::WaylandProtocol(_))
        ));
        assert!(matches!(
            normalize_to_rgba8(&[0; 16], 1, 0, 4, ShmPixelFormat::Abgr8888, false),
            Err(CaptureError::WaylandProtocol(_))
        ));
        assert!(matches!(
            normalize_to_rgba8(
                &[0; 16],
                u32::MAX,
                u32::MAX,
                u32::MAX,
                ShmPixelFormat::Abgr8888,
                false
            ),
            Err(CaptureError::WaylandProtocol(_))
        ));

        assert!(matches!(
            encode_to_png(&[0; 16], 0, 1),
            Err(CaptureError::Encoding(_))
        ));
        assert!(matches!(
            encode_to_png(&[0; 16], u32::MAX, u32::MAX),
            Err(CaptureError::Encoding(_))
        ));
    }
}
