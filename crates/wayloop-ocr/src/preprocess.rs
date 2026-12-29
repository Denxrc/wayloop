//! Screenshot preprocessing for DBNet detection and CTC recognition.

use crate::error::{OcrError, OcrResult};
use image::imageops::FilterType;
use image::{ImageFormat, ImageReader, Limits, Rgb, RgbImage, Rgba, RgbaImage};
use rten_tensor::NdTensor;
use std::io::Cursor;

/// Border padding in pixels added around the flattened image before DBNet detection.
pub const DET_BORDER_PAD: u32 = 24;
/// Fixed input height in pixels expected by the PP-OCRv5 recognizer.
pub const REC_INPUT_HEIGHT: u32 = 48;
/// Minimum input width in pixels padded with normalized zeros for the recognizer.
pub const REC_MIN_INPUT_WIDTH: u32 = 320;
/// Maximum input width in pixels accepted by the recognizer.
pub const REC_MAX_INPUT_WIDTH: u32 = 3200;
/// Maximum decoded pixel count (`64 MP`) enforced to prevent decompression bombs.
pub const MAX_IMAGE_PIXELS: u64 = 64_000_000;

const DET_UPSCALE_MIN_THRESHOLD: u32 = 64;
const DET_UPSCALE_TARGET_MIN: f32 = 96.0;
const DET_MIN_SIDE_LIMIT: u32 = 32;
const DET_IMAGENET_MEAN_BGR: [f32; 3] = [0.485, 0.456, 0.406];
const DET_IMAGENET_STD_BGR: [f32; 3] = [0.229, 0.224, 0.225];
const FALLBACK_BORDER_RGB: [u8; 3] = [0x1E, 0x1E, 0x2E];

fn png_decode_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(65_536);
    limits.max_image_height = Some(65_536);
    limits.max_alloc = Some(MAX_IMAGE_PIXELS.saturating_mul(4));
    limits
}

/// Decodes PNG bytes into an RGBA image while enforcing strict pixel and allocation limits.
pub fn decode_png_bounded(png_bytes: &[u8]) -> OcrResult<RgbaImage> {
    if png_bytes.is_empty() {
        return Err(OcrError::InvalidImage("empty PNG payload".to_string()));
    }

    let limits = png_decode_limits();

    let mut header_reader = ImageReader::with_format(Cursor::new(png_bytes), ImageFormat::Png);
    header_reader.limits(limits.clone());
    let (width, height) = header_reader
        .into_dimensions()
        .map_err(|err| OcrError::InvalidImage(format!("failed to read PNG header: {err}")))?;

    if width == 0 || height == 0 {
        return Err(OcrError::InvalidImage(format!(
            "invalid zero PNG dimensions {width}x{height}"
        )));
    }

    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if pixels > MAX_IMAGE_PIXELS {
        return Err(OcrError::InvalidImage(format!(
            "PNG dimensions {width}x{height} ({pixels} pixels) exceed limit ({MAX_IMAGE_PIXELS} pixels)"
        )));
    }

    let mut decoder = ImageReader::with_format(Cursor::new(png_bytes), ImageFormat::Png);
    decoder.limits(limits);
    let dynamic = decoder
        .decode()
        .map_err(|err| OcrError::InvalidImage(format!("failed to decode PNG: {err}")))?;

    let rgba = dynamic.to_rgba8();
    if rgba.width() == 0 || rgba.height() == 0 {
        return Err(OcrError::InvalidImage(
            "decoded PNG image has zero dimensions".to_string(),
        ));
    }
    Ok(rgba)
}

struct RgbHistogram {
    r: [u32; 256],
    g: [u32; 256],
    b: [u32; 256],
    count: u32,
}

impl RgbHistogram {
    fn new() -> Self {
        Self {
            r: [0; 256],
            g: [0; 256],
            b: [0; 256],
            count: 0,
        }
    }

    fn push(&mut self, rgb: [u8; 3]) {
        if let Some(slot) = self.r.get_mut(usize::from(rgb[0])) {
            *slot = slot.saturating_add(1);
        }
        if let Some(slot) = self.g.get_mut(usize::from(rgb[1])) {
            *slot = slot.saturating_add(1);
        }
        if let Some(slot) = self.b.get_mut(usize::from(rgb[2])) {
            *slot = slot.saturating_add(1);
        }
        self.count = self.count.saturating_add(1);
    }

    fn median(&self) -> Option<[u8; 3]> {
        if self.count == 0 {
            return None;
        }
        let target = self.count / 2;
        Some([
            channel_median(&self.r, target),
            channel_median(&self.g, target),
            channel_median(&self.b, target),
        ])
    }
}

fn channel_median(hist: &[u32; 256], target: u32) -> u8 {
    let mut acc = 0_u32;
    for (val, &cnt) in hist.iter().enumerate() {
        acc = acc.saturating_add(cnt);
        if acc > target {
            return u8::try_from(val).unwrap_or(u8::MAX);
        }
    }
    u8::MAX
}

/// Computes a channel-wise median RGB background color from opaque border pixels.
///
/// If the outer border is fully transparent (e.g. cutout or ellipse selections),
/// falls back to opaque interior pixels, and finally to `[0x1E, 0x1E, 0x2E]`.
#[must_use]
pub fn median_border_rgb(img: &RgbaImage) -> [u8; 3] {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return FALLBACK_BORDER_RGB;
    }

    let mut border_hist = RgbHistogram::new();
    let mut consider_border = |px: &Rgba<u8>| {
        let [r, g, b, a] = px.0;
        if a >= 128 {
            border_hist.push([r, g, b]);
        }
    };

    for x in 0..w {
        consider_border(img.get_pixel(x, 0));
        if h > 1 {
            consider_border(img.get_pixel(x, h - 1));
        }
    }
    if h > 2 {
        for y in 1..(h - 1) {
            consider_border(img.get_pixel(0, y));
            if w > 1 {
                consider_border(img.get_pixel(w - 1, y));
            }
        }
    }

    if let Some(bg) = border_hist.median() {
        return bg;
    }

    let mut interior_hist = RgbHistogram::new();
    for px in img.pixels() {
        let [r, g, b, a] = px.0;
        if a >= 200 {
            interior_hist.push([r, g, b]);
        }
    }

    interior_hist.median().unwrap_or(FALLBACK_BORDER_RGB)
}

/// Alpha-composites an RGBA image onto a solid RGB background color.
#[must_use]
pub fn flatten_rgba_to_rgb(img: &RgbaImage, bg: [u8; 3]) -> RgbImage {
    let (w, h) = img.dimensions();
    let mut out = RgbImage::new(w, h);
    let [bg_r, bg_g, bg_b] = bg;

    for (&[r, g, b, a], [out_r, out_g, out_b]) in img
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(out.as_mut().as_chunks_mut::<3>().0.iter_mut())
    {
        match a {
            0 => {
                *out_r = bg_r;
                *out_g = bg_g;
                *out_b = bg_b;
            }
            255 => {
                *out_r = r;
                *out_g = g;
                *out_b = b;
            }
            alpha => {
                let alpha_u16 = u16::from(alpha);
                let inv = 255_u16.saturating_sub(alpha_u16);
                *out_r = blend_channel(r, bg_r, alpha_u16, inv);
                *out_g = blend_channel(g, bg_g, alpha_u16, inv);
                *out_b = blend_channel(b, bg_b, alpha_u16, inv);
            }
        }
    }

    out
}

fn blend_channel(fg: u8, bg: u8, alpha: u16, inv_alpha: u16) -> u8 {
    let blended = (u16::from(fg) * alpha + u16::from(bg) * inv_alpha + 127) / 255;
    u8::try_from(blended).unwrap_or(u8::MAX)
}

/// Pads an RGB image on all four sides by `pad` pixels filled with `bg`.
#[must_use]
pub fn pad_rgb(img: &RgbImage, pad: u32, bg: [u8; 3]) -> RgbImage {
    if pad == 0 {
        return img.clone();
    }
    let (src_w, src_h) = img.dimensions();
    let total_pad = pad.saturating_mul(2);
    let out_w = src_w.saturating_add(total_pad);
    let out_h = src_h.saturating_add(total_pad);

    let mut out = RgbImage::from_pixel(out_w, out_h, Rgb(bg));
    if src_w == 0 || src_h == 0 {
        return out;
    }

    let src_stride = (src_w as usize).saturating_mul(3);
    let dst_stride = (out_w as usize).saturating_mul(3);
    let dst_x_offset = (pad as usize).saturating_mul(3);

    for (y, src_row) in img.as_raw().chunks_exact(src_stride).enumerate() {
        let dst_y = (pad as usize).saturating_add(y);
        let dst_start = dst_y
            .saturating_mul(dst_stride)
            .saturating_add(dst_x_offset);
        let dst_end = dst_start.saturating_add(src_stride);
        if let Some(dst_slice) = out.as_mut().get_mut(dst_start..dst_end) {
            dst_slice.copy_from_slice(src_row);
        }
    }

    out
}

fn round_to_multiple_of_32(dim: f32, max_bound: u32) -> u32 {
    let rounded = ((dim / 32.0).round() as u32).saturating_mul(32).max(32);
    if max_bound >= 32 {
        let max_mult = (max_bound / 32).saturating_mul(32).max(32);
        rounded.min(max_mult)
    } else {
        rounded
    }
}

fn fill_bgr_nchw_tensor(
    src: &RgbImage,
    padded_w: u32,
    mean_bgr: [f32; 3],
    std_bgr: [f32; 3],
) -> NdTensor<f32, 4> {
    let (src_w, src_h) = src.dimensions();
    let h = src_h as usize;
    let rw = src_w as usize;
    let pw = padded_w.max(src_w) as usize;

    let mut tensor = NdTensor::zeros([1, 3, h, pw]);
    if let Some(data) = tensor.data_mut() {
        let plane_len = h.saturating_mul(pw);
        let row_stride_src = rw.saturating_mul(3);
        let mut planes = data.chunks_exact_mut(plane_len);
        if let (Some(ch_b), Some(ch_g), Some(ch_r)) = (planes.next(), planes.next(), planes.next())
        {
            for (((src_row, dst_b), dst_g), dst_r) in src
                .as_raw()
                .chunks_exact(row_stride_src)
                .zip(ch_b.chunks_exact_mut(pw))
                .zip(ch_g.chunks_exact_mut(pw))
                .zip(ch_r.chunks_exact_mut(pw))
            {
                for ((&[r, g, b], out_b), (out_g, out_r)) in src_row
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .zip(dst_b.iter_mut())
                    .zip(dst_g.iter_mut().zip(dst_r.iter_mut()))
                {
                    *out_b = (f32::from(b) / 255.0 - mean_bgr[0]) / std_bgr[0];
                    *out_g = (f32::from(g) / 255.0 - mean_bgr[1]) / std_bgr[1];
                    *out_r = (f32::from(r) / 255.0 - mean_bgr[2]) / std_bgr[2];
                }
            }
        }
    }

    tensor
}

/// Resizes and normalizes an RGB image into a `[1, 3, H, W]` BGR ImageNet tensor for DBNet.
#[must_use]
pub fn prepare_det_tensor(padded: &RgbImage, max_side_len: u32) -> NdTensor<f32, 4> {
    let src_w = padded.width().max(1);
    let src_h = padded.height().max(1);
    let max_limit = max_side_len.max(DET_MIN_SIDE_LIMIT);

    let min_side = src_w.min(src_h);
    let max_side = src_w.max(src_h);

    let mut scale = if max_side > max_limit {
        max_limit as f32 / max_side as f32
    } else {
        1.0_f32
    };

    if min_side < DET_UPSCALE_MIN_THRESHOLD {
        let upscale = DET_UPSCALE_TARGET_MIN / min_side as f32;
        let max_allowed_scale = max_limit as f32 / max_side as f32;
        scale = upscale.min(max_allowed_scale);
    }

    let dst_w = round_to_multiple_of_32(src_w as f32 * scale, max_limit);
    let dst_h = round_to_multiple_of_32(src_h as f32 * scale, max_limit);

    let resized = image::imageops::resize(padded, dst_w, dst_h, FilterType::Triangle);
    fill_bgr_nchw_tensor(&resized, dst_w, DET_IMAGENET_MEAN_BGR, DET_IMAGENET_STD_BGR)
}

/// Resizes an RGB text-line crop to height `48` and builds a `[1, 3, 48, W]` BGR tensor.
///
/// Right-padding up to `REC_MIN_INPUT_WIDTH` (`320`) is kept at `0.0_f32` directly on the
/// normalized tensor, never as `0_u8` pre-normalization pixels. Returns the tensor and
/// `resized_width` (before right-padding).
#[must_use]
pub fn prepare_rec_tensor(crop: &RgbImage) -> (NdTensor<f32, 4>, u32) {
    let src_w = crop.width().max(1);
    let src_h = crop.height().max(1);

    let ratio = src_w as f32 / src_h as f32;
    let resized_w = ((REC_INPUT_HEIGHT as f32 * ratio).ceil() as u32).clamp(1, REC_MAX_INPUT_WIDTH);
    let padded_w = resized_w.max(REC_MIN_INPUT_WIDTH);

    let resized = image::imageops::resize(crop, resized_w, REC_INPUT_HEIGHT, FilterType::Triangle);
    let tensor = fill_bgr_nchw_tensor(&resized, padded_w, [0.5, 0.5, 0.5], [0.5, 0.5, 0.5]);

    (tensor, resized_w)
}

#[cfg(test)]
#[path = "preprocess_test.rs"]
mod tests;
