//! RAM-only image preprocessing pipeline for visual search uploads.

use crate::error::{ProviderError, ProviderResult};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ImageFormat, ImageReader, Rgb, RgbImage, RgbaImage};
use std::io::Cursor;
use tracing::warn;
use wayloop_core::{GoogleLensConfig, is_valid_png_header};

/// Maximum decoded pixel count (64 MP) permitted before allocating pixel buffers.
pub const MAX_DECODED_PIXELS: u64 = 64 * 1024 * 1024;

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

    let (src_w, src_h) = ImageReader::with_format(Cursor::new(png_bytes), ImageFormat::Png)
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

    let decoded = image::load_from_memory_with_format(png_bytes, ImageFormat::Png)
        .map_err(|err| ProviderError::InvalidImage(format!("decoding PNG payload: {err}")))?
        .to_rgba8();

    let max_dim = cfg
        .max_dimension
        .clamp(MIN_MAX_DIMENSION, MAX_MAX_DIMENSION);
    let resized = resize_if_needed(decoded, max_dim);
    let width = resized.width();
    let height = resized.height();

    let normalized_fmt = cfg.upload_format.trim().to_ascii_lowercase();
    match normalized_fmt.as_str() {
        "png" => {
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
        "jpeg" | "jpg" => encode_jpeg_flattened(&resized, cfg.quality),
        other => {
            warn!(
                upload_format = %other,
                "Unrecognized visual search upload_format; falling back to jpeg"
            );
            encode_jpeg_flattened(&resized, cfg.quality)
        }
    }
}

fn resize_if_needed(img: RgbaImage, max_dim: u32) -> RgbaImage {
    let w = img.width();
    let h = img.height();
    let longest = w.max(h);
    if longest <= max_dim {
        return img;
    }

    let scale = f64::from(max_dim) / f64::from(longest);
    let target_w = ((f64::from(w) * scale).round() as u32).max(1).min(max_dim);
    let target_h = ((f64::from(h) * scale).round() as u32).max(1).min(max_dim);
    image::imageops::resize(&img, target_w, target_h, FilterType::Triangle)
}

fn encode_jpeg_flattened(img: &RgbaImage, quality: u8) -> ProviderResult<PreparedImage> {
    let width = img.width();
    let height = img.height();
    let mut rgb = RgbImage::new(width, height);

    for (src, dst) in img.pixels().zip(rgb.pixels_mut()) {
        let a = u16::from(src[3]);
        let inv_a = 255u16.saturating_sub(a);
        // SourceOver compositing onto solid opaque #FFFFFF so cutout/ellipse masks stay clean.
        let r = ((u16::from(src[0]) * a + 255 * inv_a + 127) / 255) as u8;
        let g = ((u16::from(src[1]) * a + 255 * inv_a + 127) / 255) as u8;
        let b = ((u16::from(src[2]) * a + 255 * inv_a + 127) / 255) as u8;
        *dst = Rgb([r, g, b]);
    }

    let mut bytes = Vec::new();
    let clamped_quality = quality.clamp(1, 100);
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, clamped_quality);
    encoder
        .encode_image(&rgb)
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
