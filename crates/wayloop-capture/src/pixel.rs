//! Wayland pixel format normalization to RGBA8 and lossless PNG encoding.

use crate::error::{CaptureError, CaptureResult};
use wayland_client::protocol::wl_output::Transform as WlTransform;
use wayland_client::protocol::wl_shm::Format as WlFormat;
use wayloop_core::CropRect;

/// Display output orientation transform advertised by `wl_output::Event::Geometry`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputTransform {
    /// No rotation or flip.
    #[default]
    Normal,
    /// Rotated 90 degrees counter-clockwise in scanout space.
    Rotate90,
    /// Rotated 180 degrees.
    Rotate180,
    /// Rotated 270 degrees counter-clockwise in scanout space.
    Rotate270,
    /// Flipped horizontally around vertical axis.
    Flipped,
    /// Flipped horizontally then rotated 90 degrees counter-clockwise.
    Flipped90,
    /// Flipped horizontally then rotated 180 degrees.
    Flipped180,
    /// Flipped horizontally then rotated 270 degrees counter-clockwise.
    Flipped270,
}

impl From<WlTransform> for OutputTransform {
    fn from(transform: WlTransform) -> Self {
        match transform {
            WlTransform::Normal => Self::Normal,
            WlTransform::_90 => Self::Rotate90,
            WlTransform::_180 => Self::Rotate180,
            WlTransform::_270 => Self::Rotate270,
            WlTransform::Flipped => Self::Flipped,
            WlTransform::Flipped90 => Self::Flipped90,
            WlTransform::Flipped180 => Self::Flipped180,
            WlTransform::Flipped270 => Self::Flipped270,
            _ => Self::Normal,
        }
    }
}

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

/// Restores an RGBA8 frame captured in hardware scanout orientation back to upright logical orientation.
pub fn apply_output_transform(
    rgba: &[u8],
    width: u32,
    height: u32,
    transform: OutputTransform,
) -> CaptureResult<(Vec<u8>, u32, u32)> {
    if width == 0 || height == 0 {
        return Err(CaptureError::WaylandProtocol(
            "Frame dimensions must be non-zero for output transform".to_string(),
        ));
    }

    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| {
            CaptureError::WaylandProtocol("Frame buffer size overflow during transform".to_string())
        })?;
    if rgba.len() < expected_len {
        return Err(CaptureError::BufferTooSmall {
            expected: expected_len,
            actual: rgba.len(),
        });
    }

    if transform == OutputTransform::Normal {
        return Ok((rgba[..expected_len].to_vec(), width, height));
    }

    let (dst_w, dst_h) = match transform {
        OutputTransform::Rotate90
        | OutputTransform::Rotate270
        | OutputTransform::Flipped90
        | OutputTransform::Flipped270 => (height, width),
        OutputTransform::Normal
        | OutputTransform::Rotate180
        | OutputTransform::Flipped
        | OutputTransform::Flipped180 => (width, height),
    };

    let mut out = vec![0u8; expected_len];
    let src_w = width as usize;
    let src_h = height as usize;
    let out_w = dst_w as usize;

    let (src_chunks, _) = rgba[..expected_len].as_chunks::<4>();
    let (dst_chunks, _) = out.as_chunks_mut::<4>();

    for sy in 0..src_h {
        for sx in 0..src_w {
            let (dx, dy) = match transform {
                OutputTransform::Normal => (sx, sy),
                OutputTransform::Rotate90 => (src_h - 1 - sy, sx),
                OutputTransform::Rotate180 => (src_w - 1 - sx, src_h - 1 - sy),
                OutputTransform::Rotate270 => (sy, src_w - 1 - sx),
                OutputTransform::Flipped => (src_w - 1 - sx, sy),
                OutputTransform::Flipped90 => (sy, sx),
                OutputTransform::Flipped180 => (sx, src_h - 1 - sy),
                OutputTransform::Flipped270 => (src_h - 1 - sy, src_w - 1 - sx),
            };
            dst_chunks[dy * out_w + dx] = src_chunks[sy * src_w + sx];
        }
    }

    Ok((out, dst_w, dst_h))
}

/// Extracts a validated rectangular sub-region from an RGBA8 frame buffer.
pub fn crop_rgba8(
    rgba: &[u8],
    width: u32,
    height: u32,
    rect: &CropRect,
) -> CaptureResult<(Vec<u8>, u32, u32)> {
    if width == 0 || height == 0 {
        return Err(CaptureError::WaylandProtocol(
            "Source frame dimensions must be non-zero for crop".to_string(),
        ));
    }
    if rect.width == 0 || rect.height == 0 {
        return Err(CaptureError::WaylandProtocol(
            "Crop rectangle dimensions must be non-zero".to_string(),
        ));
    }

    let max_x = rect.x.checked_add(rect.width).ok_or_else(|| {
        CaptureError::WaylandProtocol("Crop rectangle X extent overflows u32".to_string())
    })?;
    let max_y = rect.y.checked_add(rect.height).ok_or_else(|| {
        CaptureError::WaylandProtocol("Crop rectangle Y extent overflows u32".to_string())
    })?;

    if max_x > width || max_y > height {
        return Err(CaptureError::WaylandProtocol(format!(
            "Crop rectangle ({}, {}, {}x{}) exceeds frame bounds ({}x{})",
            rect.x, rect.y, rect.width, rect.height, width, height
        )));
    }

    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| {
            CaptureError::WaylandProtocol("Source frame byte size overflow during crop".to_string())
        })?;
    if rgba.len() < expected_len {
        return Err(CaptureError::BufferTooSmall {
            expected: expected_len,
            actual: rgba.len(),
        });
    }

    let out_len = (rect.width as usize)
        .checked_mul(rect.height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| {
            CaptureError::WaylandProtocol("Crop output buffer size overflow".to_string())
        })?;

    let src_stride = (width as usize) * 4;
    let dst_row_bytes = (rect.width as usize) * 4;
    let src_x_offset = (rect.x as usize) * 4;
    let mut out = vec![0u8; out_len];

    for row in 0..(rect.height as usize) {
        let src_start = ((rect.y as usize) + row) * src_stride + src_x_offset;
        let dst_start = row * dst_row_bytes;
        out[dst_start..dst_start + dst_row_bytes]
            .copy_from_slice(&rgba[src_start..src_start + dst_row_bytes]);
    }

    Ok((out, rect.width, rect.height))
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

    #[test]
    fn test_apply_output_transform_all_eight_variants() {
        // 3x2 non-square RGBA8 image with 6 distinct pixels labeled p0..p5:
        // Row 0: p0 p1 p2
        // Row 1: p3 p4 p5
        let p = |id: u8| [id, id + 10, id + 20, 255];
        let src: Vec<u8> = [p(0), p(1), p(2), p(3), p(4), p(5)]
            .into_iter()
            .flatten()
            .collect();

        let pack = |pixels: &[[u8; 4]]| -> Vec<u8> { pixels.iter().copied().flatten().collect() };

        // Normal: 3x2
        let (out, w, h) =
            apply_output_transform(&src, 3, 2, OutputTransform::Normal).expect("Normal");
        assert_eq!((w, h), (3, 2));
        assert_eq!(out, pack(&[p(0), p(1), p(2), p(3), p(4), p(5)]));

        // Rotate90: (dx, dy) = (1 - sy, sx) -> 2x3
        // Row 0: p3 p0 | Row 1: p4 p1 | Row 2: p5 p2
        let (out, w, h) =
            apply_output_transform(&src, 3, 2, OutputTransform::Rotate90).expect("Rotate90");
        assert_eq!((w, h), (2, 3));
        assert_eq!(out, pack(&[p(3), p(0), p(4), p(1), p(5), p(2)]));

        // Rotate180: (dx, dy) = (2 - sx, 1 - sy) -> 3x2
        // Row 0: p5 p4 p3 | Row 1: p2 p1 p0
        let (out, w, h) =
            apply_output_transform(&src, 3, 2, OutputTransform::Rotate180).expect("Rotate180");
        assert_eq!((w, h), (3, 2));
        assert_eq!(out, pack(&[p(5), p(4), p(3), p(2), p(1), p(0)]));

        // Rotate270: (dx, dy) = (sy, 2 - sx) -> 2x3
        // Row 0: p2 p5 | Row 1: p1 p4 | Row 2: p0 p3
        let (out, w, h) =
            apply_output_transform(&src, 3, 2, OutputTransform::Rotate270).expect("Rotate270");
        assert_eq!((w, h), (2, 3));
        assert_eq!(out, pack(&[p(2), p(5), p(1), p(4), p(0), p(3)]));

        // Flipped: (dx, dy) = (2 - sx, sy) -> 3x2
        // Row 0: p2 p1 p0 | Row 1: p5 p4 p3
        let (out, w, h) =
            apply_output_transform(&src, 3, 2, OutputTransform::Flipped).expect("Flipped");
        assert_eq!((w, h), (3, 2));
        assert_eq!(out, pack(&[p(2), p(1), p(0), p(5), p(4), p(3)]));

        // Flipped90: (dx, dy) = (sy, sx) -> 2x3
        // Row 0: p0 p3 | Row 1: p1 p4 | Row 2: p2 p5
        let (out, w, h) =
            apply_output_transform(&src, 3, 2, OutputTransform::Flipped90).expect("Flipped90");
        assert_eq!((w, h), (2, 3));
        assert_eq!(out, pack(&[p(0), p(3), p(1), p(4), p(2), p(5)]));

        // Flipped180: (dx, dy) = (sx, 1 - sy) -> 3x2
        // Row 0: p3 p4 p5 | Row 1: p0 p1 p2
        let (out, w, h) =
            apply_output_transform(&src, 3, 2, OutputTransform::Flipped180).expect("Flipped180");
        assert_eq!((w, h), (3, 2));
        assert_eq!(out, pack(&[p(3), p(4), p(5), p(0), p(1), p(2)]));

        // Flipped270: (dx, dy) = (1 - sy, 2 - sx) -> 2x3
        // Row 0: p5 p2 | Row 1: p4 p1 | Row 2: p3 p0
        let (out, w, h) =
            apply_output_transform(&src, 3, 2, OutputTransform::Flipped270).expect("Flipped270");
        assert_eq!((w, h), (2, 3));
        assert_eq!(out, pack(&[p(5), p(2), p(4), p(1), p(3), p(0)]));
    }

    #[test]
    fn test_apply_output_transform_rejects_invalid_inputs() {
        assert!(matches!(
            apply_output_transform(&[0; 16], 0, 2, OutputTransform::Normal),
            Err(CaptureError::WaylandProtocol(_))
        ));
        assert!(matches!(
            apply_output_transform(&[0; 16], 2, 0, OutputTransform::Rotate90),
            Err(CaptureError::WaylandProtocol(_))
        ));
        assert!(matches!(
            apply_output_transform(&[0; 8], 2, 2, OutputTransform::Normal),
            Err(CaptureError::BufferTooSmall {
                expected: 16,
                actual: 8
            })
        ));
    }

    #[test]
    fn test_crop_rgba8_valid_and_bounds() {
        // 3x2 image with pixels 0..6
        let p = |id: u8| [id, id * 2, id * 3, 255];
        let src: Vec<u8> = [p(0), p(1), p(2), p(3), p(4), p(5)]
            .into_iter()
            .flatten()
            .collect();

        // Valid sub-rect at (1, 0), size 2x2 -> [p1, p2, p4, p5]
        let (cropped, w, h) =
            crop_rgba8(&src, 3, 2, &CropRect::new(1, 0, 2, 2)).expect("valid sub-rect crop");
        assert_eq!((w, h), (2, 2));
        let expected: Vec<u8> = [p(1), p(2), p(4), p(5)].into_iter().flatten().collect();
        assert_eq!(cropped, expected);

        // Full-frame crop
        let (full, fw, fh) =
            crop_rgba8(&src, 3, 2, &CropRect::new(0, 0, 3, 2)).expect("full frame crop");
        assert_eq!((fw, fh), (3, 2));
        assert_eq!(full, src);

        // Zero crop dimensions
        assert!(matches!(
            crop_rgba8(&src, 3, 2, &CropRect::new(0, 0, 0, 1)),
            Err(CaptureError::WaylandProtocol(_))
        ));
        assert!(matches!(
            crop_rgba8(&src, 3, 2, &CropRect::new(0, 0, 1, 0)),
            Err(CaptureError::WaylandProtocol(_))
        ));

        // Out-of-bounds rect
        assert!(matches!(
            crop_rgba8(&src, 3, 2, &CropRect::new(2, 0, 2, 1)),
            Err(CaptureError::WaylandProtocol(_))
        ));
        assert!(matches!(
            crop_rgba8(&src, 3, 2, &CropRect::new(0, 1, 1, 2)),
            Err(CaptureError::WaylandProtocol(_))
        ));

        // u32 overflow
        assert!(matches!(
            crop_rgba8(&src, 3, 2, &CropRect::new(u32::MAX, 0, 1, 1)),
            Err(CaptureError::WaylandProtocol(_))
        ));
        assert!(matches!(
            crop_rgba8(&src, 3, 2, &CropRect::new(0, u32::MAX, 1, 1)),
            Err(CaptureError::WaylandProtocol(_))
        ));

        // Zero frame dims and undersized buffer
        assert!(matches!(
            crop_rgba8(&src, 0, 2, &CropRect::new(0, 0, 1, 1)),
            Err(CaptureError::WaylandProtocol(_))
        ));
        assert!(matches!(
            crop_rgba8(&[0; 4], 3, 2, &CropRect::new(0, 0, 1, 1)),
            Err(CaptureError::BufferTooSmall {
                expected: 24,
                actual: 4
            })
        ));
    }
}
