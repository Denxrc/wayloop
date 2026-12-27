//! RAM-only image preprocessing pipeline for visual search uploads.

use crate::error::{ProviderError, ProviderResult};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader, Rgb, RgbImage, RgbaImage};
use std::io::Cursor;
use tracing::warn;
use wayloop_core::{GoogleLensConfig, is_valid_png_header};

/// Maximum decoded pixel count (64 MP) permitted before allocating pixel buffers.
pub const MAX_DECODED_PIXELS: u64 = 64 * 1024 * 1024;

/// Maximum memory allocation permitted inside `image` while decoding a PNG
/// (64 MP RGBA8 plus decoder working headroom).
pub const MAX_DECODE_ALLOC_BYTES: u64 = MAX_DECODED_PIXELS * 4 + 32 * 1024 * 1024;

const MIN_MAX_DIMENSION: u32 = 64;
const MAX_MAX_DIMENSION: u32 = 4096;

/// Encoded image payload ready to be served once by the loopback trampoline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedImage {
    /// Raw encoded image bytes (JPEG or PNG, EXIF stripped by re-encoding).
    pub bytes: Vec<u8>,
    /// Final image width in pixels.
    pub width: u32,
    /// Final image height in pixels.
    pub height: u32,
    /// HTTP MIME type matching `bytes`.
    pub mime: &'static str,
    /// Suggested filename for the multipart form file input.
    pub filename: &'static str,
}

/// Validates PNG header bounds, proportionally downscales, flattens alpha onto `#FFFFFF`
/// for JPEG output, and re-encodes strictly in RAM.
pub fn prepare_image_for_search(
    png_bytes: &[u8],
    cfg: &GoogleLensConfig,
) -> ProviderResult<PreparedImage> {
    if !is_valid_png_header(png_bytes) {
        return Err(ProviderError::InvalidImage(
            "input payload is missing valid PNG signature".to_string(),
        ));
    }

    let (src_w, src_h) = make_png_reader(png_bytes)
        .into_dimensions()
        .map_err(|err| ProviderError::InvalidImage(format!("reading PNG dimensions: {err}")))?;

    if src_w == 0 || src_h == 0 {
        return Err(ProviderError::InvalidImage(
            "image dimensions must be non-zero".to_string(),
        ));
    }

    let pixel_count = u64::from(src_w).saturating_mul(u64::from(src_h));
    if pixel_count > MAX_DECODED_PIXELS {
        return Err(ProviderError::InvalidImage(format!(
            "image dimensions {src_w}x{src_h} ({pixel_count} px) exceed {MAX_DECODED_PIXELS} px limit"
        )));
    }

    let decoded = make_png_reader(png_bytes)
        .decode()
        .map_err(|err| ProviderError::InvalidImage(format!("decoding PNG payload: {err}")))?;

    let max_dim = cfg
        .max_dimension
        .clamp(MIN_MAX_DIMENSION, MAX_MAX_DIMENSION);

    let normalized_fmt = cfg.upload_format.trim().to_ascii_lowercase();
    match normalized_fmt.as_str() {
        "png" => {
            let rgba = decoded.to_rgba8();
            let resized = resize_rgba_if_needed(rgba, max_dim);
            let width = resized.width();
            let height = resized.height();
            let mut bytes = Vec::new();
            resized
                .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
                .map_err(|err| ProviderError::ImageEncode(format!("encoding PNG: {err}")))?;
            Ok(PreparedImage {
                bytes,
                width,
                height,
                mime: "image/png",
                filename: "wayloop.png",
            })
        }
        other => {
            if !matches!(other, "jpeg" | "jpg") {
                warn!(
                    upload_format = %other,
                    "Unrecognized visual search upload_format; falling back to jpeg"
                );
            }
            // Fast-path opaque RGB8 PNGs without promoting to RGBA8 and flattening alpha.
            let rgb = match decoded {
                DynamicImage::ImageRgb8(rgb) => rgb,
                other_img => {
                    let rgba = other_img.to_rgba8();
                    flatten_rgba_onto_white(&rgba)
                }
            };
            let resized = resize_rgb_if_needed(rgb, max_dim);
            encode_jpeg(&resized, cfg.quality)
        }
    }
}

fn make_png_reader(png_bytes: &[u8]) -> ImageReader<Cursor<&[u8]>> {
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    let mut reader = ImageReader::with_format(Cursor::new(png_bytes), ImageFormat::Png);
    reader.limits(limits);
    reader
}

fn compute_resized_dims(w: u32, h: u32, max_dim: u32) -> Option<(u32, u32)> {
    let longest = w.max(h);
    if longest <= max_dim {
        return None;
    }

    let scale = f64::from(max_dim) / f64::from(longest);
    let target_w = ((f64::from(w) * scale).round() as u32).max(1).min(max_dim);
    let target_h = ((f64::from(h) * scale).round() as u32).max(1).min(max_dim);
    Some((target_w, target_h))
}

fn resize_rgba_if_needed(img: RgbaImage, max_dim: u32) -> RgbaImage {
    match compute_resized_dims(img.width(), img.height(), max_dim) {
        Some((target_w, target_h)) => {
            image::imageops::resize(&img, target_w, target_h, FilterType::Triangle)
        }
        None => img,
    }
}

fn resize_rgb_if_needed(img: RgbImage, max_dim: u32) -> RgbImage {
    match compute_resized_dims(img.width(), img.height(), max_dim) {
        Some((target_w, target_h)) => {
            image::imageops::resize(&img, target_w, target_h, FilterType::Triangle)
        }
        None => img,
    }
}

/// Division-free exact `(x + 127) / 255` for `x` in `0..=65_025`.
#[inline]
const fn mul_div255(c: u16, a: u16, inv_a: u16) -> u8 {
    let v = c * a + 255 * inv_a + 128;
    ((v + (v >> 8)) >> 8) as u8
}

fn flatten_rgba_onto_white(img: &RgbaImage) -> RgbImage {
    let mut rgb = RgbImage::new(img.width(), img.height());

    for (src, dst) in img.pixels().zip(rgb.pixels_mut()) {
        let a = u16::from(src[3]);
        if a == 255 {
            *dst = Rgb([src[0], src[1], src[2]]);
            continue;
        }
        let inv_a = 255u16.saturating_sub(a);
        // SourceOver compositing onto solid opaque #FFFFFF so cutout/ellipse masks stay clean.
        *dst = Rgb([
            mul_div255(u16::from(src[0]), a, inv_a),
            mul_div255(u16::from(src[1]), a, inv_a),
            mul_div255(u16::from(src[2]), a, inv_a),
        ]);
    }

    rgb
}

fn encode_jpeg(rgb: &RgbImage, quality: u8) -> ProviderResult<PreparedImage> {
    let width = rgb.width();
    let height = rgb.height();
    let mut bytes = Vec::new();
    let clamped_quality = quality.clamp(1, 100);
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, clamped_quality);
    encoder
        .encode_image(rgb)
        .map_err(|err| ProviderError::ImageEncode(format!("encoding JPEG: {err}")))?;

    Ok(PreparedImage {
        bytes,
        width,
        height,
        mime: "image/jpeg",
        filename: "wayloop.jpg",
    })
}

#[cfg(test)]
#[path = "preprocess_test.rs"]
mod tests;
