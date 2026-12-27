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

/// Converts raw `wl_shm` buffer bytes into normalized RGBA8 taking stride and `y_invert` into account,
/// reusing the input allocation in place when `stride == width * 4` and `!y_invert`.
pub fn normalize_to_rgba8_owned(
    mut src: Vec<u8>,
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

    if stride == min_stride && !y_invert {
        src.truncate(out_len);
        if format != ShmPixelFormat::Abgr8888 {
            let (chunks, _) = src.as_chunks_mut::<4>();
            for px in chunks.iter_mut() {
                *px = match format {
                    ShmPixelFormat::Argb8888 => [px[2], px[1], px[0], px[3]],
                    ShmPixelFormat::Xrgb8888 => [px[2], px[1], px[0], 255],
                    ShmPixelFormat::Abgr8888 => *px,
                    ShmPixelFormat::Xbgr8888 => [px[0], px[1], px[2], 255],
                    ShmPixelFormat::Rgba8888 => [px[3], px[2], px[1], px[0]],
                    ShmPixelFormat::Bgra8888 => [px[1], px[2], px[3], px[0]],
                };
            }
        }
        src.shrink_to_fit();
        return Ok(src);
    }

    normalize_to_rgba8(&src, width, height, stride, format, y_invert)
}

fn pack_rgba_to_rgb(chunks: &[[u8; 4]]) -> Vec<u8> {
    let mut rgb = vec![0u8; chunks.len() * 3];
    let (dst_chunks, _) = rgb.as_chunks_mut::<3>();
    for (src_px, dst_px) in chunks.iter().zip(dst_chunks.iter_mut()) {
        *dst_px = [src_px[0], src_px[1], src_px[2]];
    }
    rgb
}

fn encode_png_with_settings(
    rgba: &[u8],
    width: u32,
    height: u32,
    compression: image::codecs::png::CompressionType,
    filter: image::codecs::png::FilterType,
) -> CaptureResult<Vec<u8>> {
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

    let (chunks, _) = rgba[..expected_len].as_chunks::<4>();
    let all_opaque = chunks.iter().fold(0xFFu8, |acc, px| acc & px[3]) == 255;

    let mut png_bytes = Vec::new();
    let encoder =
        image::codecs::png::PngEncoder::new_with_quality(&mut png_bytes, compression, filter);
    if all_opaque {
        let rgb = pack_rgba_to_rgb(chunks);
        image::ImageEncoder::write_image(
            encoder,
            &rgb,
            width,
            height,
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|err| CaptureError::Encoding(err.to_string()))?;
    } else {
        image::ImageEncoder::write_image(
            encoder,
            &rgba[..expected_len],
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|err| CaptureError::Encoding(err.to_string()))?;
    }

    Ok(png_bytes)
}

/// Encodes raw RGBA8 buffer into lossless PNG byte stream with default compression.
pub fn encode_to_png(rgba: &[u8], width: u32, height: u32) -> CaptureResult<Vec<u8>> {
    encode_png_with_settings(
        rgba,
        width,
        height,
        image::codecs::png::CompressionType::Default,
        image::codecs::png::FilterType::Adaptive,
    )
}

/// Encodes raw RGBA8 buffer into a lossless PNG stream optimized for low-latency IPC transfer.
pub fn encode_to_png_fast(rgba: &[u8], width: u32, height: u32) -> CaptureResult<Vec<u8>> {
    encode_png_with_settings(
        rgba,
        width,
        height,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Sub,
    )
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

    match transform {
        OutputTransform::Normal => {}
        OutputTransform::Rotate90
        | OutputTransform::Rotate270
        | OutputTransform::Flipped90
        | OutputTransform::Flipped270 => {
            // 16x16 cache tiling avoids stride-wide L1 cache misses on 90/270-degree transposes.
            const TILE: usize = 16;
            let mut map_tile = |map: fn(usize, usize, usize, usize) -> (usize, usize)| {
                let mut ty = 0usize;
                while ty < src_h {
                    let y_end = (ty + TILE).min(src_h);
                    let mut tx = 0usize;
                    while tx < src_w {
                        let x_end = (tx + TILE).min(src_w);
                        for sy in ty..y_end {
                            for sx in tx..x_end {
                                let (dx, dy) = map(sx, sy, src_w, src_h);
                                dst_chunks[dy * out_w + dx] = src_chunks[sy * src_w + sx];
                            }
                        }
                        tx += TILE;
                    }
                    ty += TILE;
                }
            };
            match transform {
                OutputTransform::Rotate90 => map_tile(|sx, sy, _, sh| (sh - 1 - sy, sx)),
                OutputTransform::Rotate270 => map_tile(|sx, sy, sw, _| (sy, sw - 1 - sx)),
                OutputTransform::Flipped90 => map_tile(|sx, sy, _, _| (sy, sx)),
                OutputTransform::Flipped270 => {
                    map_tile(|sx, sy, sw, sh| (sh - 1 - sy, sw - 1 - sx))
                }
                _ => {}
            }
        }
        OutputTransform::Rotate180 => {
            for sy in 0..src_h {
                for sx in 0..src_w {
                    dst_chunks[(src_h - 1 - sy) * out_w + (src_w - 1 - sx)] =
                        src_chunks[sy * src_w + sx];
                }
            }
        }
        OutputTransform::Flipped => {
            for sy in 0..src_h {
                for sx in 0..src_w {
                    dst_chunks[sy * out_w + (src_w - 1 - sx)] = src_chunks[sy * src_w + sx];
                }
            }
        }
        OutputTransform::Flipped180 => {
            for sy in 0..src_h {
                for sx in 0..src_w {
                    dst_chunks[(src_h - 1 - sy) * out_w + sx] = src_chunks[sy * src_w + sx];
                }
            }
        }
    }

    Ok((out, dst_w, dst_h))
}

/// Restores an owned RGBA8 frame to upright orientation without allocating on `OutputTransform::Normal`.
pub fn apply_output_transform_owned(
    mut rgba: Vec<u8>,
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
        rgba.truncate(expected_len);
        rgba.shrink_to_fit();
        return Ok((rgba, width, height));
    }

    apply_output_transform(&rgba, width, height, transform)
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
#[path = "pixel_test.rs"]
mod tests;
