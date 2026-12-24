//! CPU rendering helpers, pixel conversion, output matching, and HiDPI buffer math.

use crate::error::{OverlayError, OverlayResult};
use crate::selection::{
    ActiveGesture, InputModifiers, build_curve_path, build_ellipse_path, build_rounded_rect_path,
    smooth_curve_points,
};
use tiny_skia::{
    Color, FillRule, IntSize, LineCap, LineJoin, Mask, Paint, PathBuilder, Pixmap, PixmapMut,
    PixmapRef, Rect, Stroke, Transform,
};
use wayland_client::protocol::wl_shm;
use wayloop_capture::CapturedOutput;
use wayloop_core::{CaptureMode, CropRect};

/// Visual styling applied to active selection borders and corner radii.
#[derive(Debug, Clone, Copy)]
pub struct SelectionStyle {
    /// Border stroke color `(r, g, b, a)`.
    pub accent_rgba: (u8, u8, u8, u8),
    /// Border stroke width in logical pixels.
    pub stroke_width: f32,
    /// Corner radius for `CaptureMode::Rounded` in logical pixels.
    pub corner_radius: f32,
}

/// Target `wl_shm` pixel format for presenting `tiny-skia` premultiplied buffers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShmTargetFormat {
    /// Little-endian bytes `[R, G, B, A]` — matches `tiny-skia` layout directly without swizzling.
    Abgr8888,
    /// Little-endian bytes `[B, G, R, A]` — universally required by the Wayland specification.
    Argb8888,
}

impl ShmTargetFormat {
    /// Returns the corresponding `wl_shm::Format` protocol enum value.
    pub fn wl_format(self) -> wl_shm::Format {
        match self {
            Self::Abgr8888 => wl_shm::Format::Abgr8888,
            Self::Argb8888 => wl_shm::Format::Argb8888,
        }
    }
}

/// Selects the optimal `wl_shm` format, preferring zero-swizzle `Abgr8888` when advertised.
pub fn select_shm_format(advertised: &[wl_shm::Format]) -> ShmTargetFormat {
    if advertised.contains(&wl_shm::Format::Abgr8888) {
        ShmTargetFormat::Abgr8888
    } else {
        ShmTargetFormat::Argb8888
    }
}

/// Parses `#RRGGBB` or `#RRGGBBAA` hex color strings into `(r, g, b, a)`.
pub fn parse_hex_rgba(hex: &str) -> Option<(u8, u8, u8, u8)> {
    let digits = hex.strip_prefix('#')?;
    match digits.len() {
        6 => {
            let r = u8::from_str_radix(&digits[0..2], 16).ok()?;
            let g = u8::from_str_radix(&digits[2..4], 16).ok()?;
            let b = u8::from_str_radix(&digits[4..6], 16).ok()?;
            Some((r, g, b, 255))
        }
        8 => {
            let r = u8::from_str_radix(&digits[0..2], 16).ok()?;
            let g = u8::from_str_radix(&digits[2..4], 16).ok()?;
            let b = u8::from_str_radix(&digits[4..6], 16).ok()?;
            let a = u8::from_str_radix(&digits[6..8], 16).ok()?;
            Some((r, g, b, a))
        }
        _ => None,
    }
}

/// Clamps dimming opacity safely into `[0.0, 1.0]`, treating non-finite inputs as `0.0`.
fn sanitize_dim_opacity(dim_opacity: f32) -> f32 {
    if dim_opacity.is_finite() {
        dim_opacity.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Exact division-free equivalent of `((a as u16) * b + 127) / 255` for `a in 0..=255`, `b in 0..=255`.
#[inline]
const fn mul_div255(a: u8, b: u16) -> u8 {
    let t = (a as u16) * b + 128;
    ((t + (t >> 8)) >> 8) as u8
}

/// Converts straight RGBA8 pixels to premultiplied RGBA8 and applies a black dimming scrim once.
pub fn bake_dimmed_pixmap(
    rgba: &[u8],
    width: u32,
    height: u32,
    dim_opacity: f32,
) -> OverlayResult<Pixmap> {
    bake_dimmed_pixmap_with_opacity_info(rgba, width, height, dim_opacity).map(|(pm, _)| pm)
}

/// Converts straight RGBA8 pixels to premultiplied RGBA8 with a black dimming scrim and reports
/// whether every source pixel had alpha `255` (allowing zero-copy `PixmapRef` reuse for clean bg).
pub fn bake_dimmed_pixmap_with_opacity_info(
    rgba: &[u8],
    width: u32,
    height: u32,
    dim_opacity: f32,
) -> OverlayResult<(Pixmap, bool)> {
    if width == 0 || height == 0 {
        return Err(OverlayError::Render(
            "Pixmap dimensions must be non-zero".to_string(),
        ));
    }

    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| OverlayError::Render("Pixmap byte size overflow".to_string()))?;
    if rgba.len() < expected_len {
        return Err(OverlayError::Render(format!(
            "Source RGBA buffer too small: expected {} bytes, got {}",
            expected_len,
            rgba.len()
        )));
    }

    let mut premul = vec![0u8; expected_len];
    let (src_chunks, _) = rgba[..expected_len].as_chunks::<4>();
    let (dst_chunks, _) = premul.as_chunks_mut::<4>();
    let all_opaque = src_chunks.iter().fold(0xFFu8, |acc, px| acc & px[3]) == 255;

    let opacity = sanitize_dim_opacity(dim_opacity);
    let scrim_a = (opacity * 255.0).round() as u16;
    if all_opaque {
        if scrim_a == 0 {
            premul.copy_from_slice(&rgba[..expected_len]);
        } else {
            // Branchless division-free loop allows LLVM auto-vectorization (SSE2/AVX2/NEON).
            let inv_scrim = 255 - scrim_a;
            for (src_px, dst_px) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
                dst_px[0] = mul_div255(src_px[0], inv_scrim);
                dst_px[1] = mul_div255(src_px[1], inv_scrim);
                dst_px[2] = mul_div255(src_px[2], inv_scrim);
                dst_px[3] = 255;
            }
        }
    } else if scrim_a == 0 {
        for (src_px, dst_px) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
            let a = src_px[3];
            if a == 255 {
                *dst_px = *src_px;
            } else if a == 0 {
                *dst_px = [0, 0, 0, 0];
            } else {
                let alpha = u16::from(a);
                dst_px[0] = mul_div255(src_px[0], alpha);
                dst_px[1] = mul_div255(src_px[1], alpha);
                dst_px[2] = mul_div255(src_px[2], alpha);
                dst_px[3] = a;
            }
        }
    } else {
        // Fuse straight-to-premul conversion and black SourceOver dimming into one pass.
        let inv_scrim = 255 - scrim_a;
        for (src_px, dst_px) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
            let a = src_px[3];
            if a == 255 {
                dst_px[0] = mul_div255(src_px[0], inv_scrim);
                dst_px[1] = mul_div255(src_px[1], inv_scrim);
                dst_px[2] = mul_div255(src_px[2], inv_scrim);
                dst_px[3] = 255;
            } else if a == 0 {
                *dst_px = [0, 0, 0, scrim_a as u8];
            } else {
                let alpha = u16::from(a);
                let pr = mul_div255(src_px[0], alpha);
                let pg = mul_div255(src_px[1], alpha);
                let pb = mul_div255(src_px[2], alpha);
                dst_px[0] = mul_div255(pr, inv_scrim);
                dst_px[1] = mul_div255(pg, inv_scrim);
                dst_px[2] = mul_div255(pb, inv_scrim);
                dst_px[3] = (scrim_a + u16::from(mul_div255(a, inv_scrim))) as u8;
            }
        }
    }

    let size = IntSize::from_wh(width, height)
        .ok_or_else(|| OverlayError::Render("Invalid pixmap dimensions".to_string()))?;
    let pixmap = Pixmap::from_vec(premul, size)
        .ok_or_else(|| OverlayError::Render("Failed to construct tiny-skia Pixmap".to_string()))?;
    Ok((pixmap, all_opaque))
}

/// Creates a solid dimmed fallback pixmap (used when an output was hotplugged after capture).
pub fn bake_solid_dimmed_pixmap(
    width: u32,
    height: u32,
    dim_opacity: f32,
) -> OverlayResult<Pixmap> {
    let mut pixmap = Pixmap::new(width, height)
        .ok_or_else(|| OverlayError::Render("Failed to allocate fallback Pixmap".to_string()))?;
    let opacity = sanitize_dim_opacity(dim_opacity);
    if let Some(color) = Color::from_rgba(0.0, 0.0, 0.0, opacity) {
        pixmap.fill(color);
    }
    Ok(pixmap)
}

/// Converts straight RGBA8 pixels to premultiplied RGBA8 without applying dimming.
pub fn bake_clean_pixmap(rgba: &[u8], width: u32, height: u32) -> OverlayResult<Pixmap> {
    bake_dimmed_pixmap(rgba, width, height, 0.0)
}

/// Composes a live overlay frame revealing bright `clean_bg` inside the selection over `dimmed_bg`,
/// then draws an anti-aliased accent border matching the active `CaptureMode`.
///
/// For `CaptureMode::Smart`, pass `smart_rect` in `frame_out` physical pixel coordinates to preview
/// the dynamically snapped rounded region alongside the glowing freeform curve.
#[allow(clippy::too_many_arguments)]
pub fn compose_selection_frame(
    frame_out: &mut Pixmap,
    clean_bg: &Pixmap,
    dimmed_bg: &Pixmap,
    mode: CaptureMode,
    gesture: &ActiveGesture,
    modifiers: InputModifiers,
    logical_bounds: (u32, u32),
    style: SelectionStyle,
    smart_rect: Option<CropRect>,
) {
    compose_selection_frame_mut(
        &mut frame_out.as_mut(),
        clean_bg.as_ref(),
        dimmed_bg.as_ref(),
        mode,
        gesture,
        modifiers,
        logical_bounds,
        style,
        smart_rect,
    );
}

/// Composes a live overlay frame directly into a borrowed [`PixmapMut`] (zero-copy SHM path).
#[allow(clippy::too_many_arguments)]
pub fn compose_selection_frame_mut(
    frame_out: &mut PixmapMut<'_>,
    clean_bg: PixmapRef<'_>,
    dimmed_bg: PixmapRef<'_>,
    mode: CaptureMode,
    gesture: &ActiveGesture,
    modifiers: InputModifiers,
    logical_bounds: (u32, u32),
    style: SelectionStyle,
    smart_rect: Option<CropRect>,
) {
    let buf_w = frame_out.width();
    let buf_h = frame_out.height();
    let dst = frame_out.data_mut();
    let dim_src = dimmed_bg.data();
    let clean_src = clean_bg.data();
    if dst.len() != dim_src.len() || dst.len() != clean_src.len() {
        return;
    }

    dst.copy_from_slice(dim_src);

    let bounds_f = (f64::from(logical_bounds.0), f64::from(logical_bounds.1));
    let sx = f64::from(buf_w) / f64::from(logical_bounds.0.max(1));
    let sy = f64::from(buf_h) / f64::from(logical_bounds.1.max(1));
    let avg_scale = ((sx + sy) * 0.5).max(0.01) as f32;

    let Some(logical_rect) = gesture.logical_rect(modifiers, bounds_f) else {
        return;
    };
    let phys_rect = logical_rect.to_physical_crop(logical_bounds, (buf_w, buf_h));
    let smart_target = if mode == CaptureMode::Smart {
        smart_rect.unwrap_or(phys_rect)
    } else {
        phys_rect
    };

    // Reveal clean interior pixels inside the active selection region.
    if smart_target.width > 0 && smart_target.height > 0 {
        match mode {
            CaptureMode::Rect | CaptureMode::Lasso | CaptureMode::Full => {
                copy_rect_between_buffers(
                    clean_src,
                    dst,
                    buf_w,
                    phys_rect.x,
                    phys_rect.y,
                    phys_rect.width,
                    phys_rect.height,
                );
            }
            CaptureMode::Smart => {
                let r = (style.corner_radius * avg_scale)
                    .min(smart_target.width as f32 * 0.25)
                    .min(smart_target.height as f32 * 0.25);
                if let Some(mut mask) = Mask::new(smart_target.width, smart_target.height)
                    && let Some(path) = build_rounded_rect_path(
                        0.0,
                        0.0,
                        smart_target.width as f32,
                        smart_target.height as f32,
                        r,
                    )
                {
                    mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
                    blend_masked_rect(
                        clean_src,
                        dst,
                        buf_w,
                        smart_target.x,
                        smart_target.y,
                        smart_target.width,
                        smart_target.height,
                        &mask,
                    );
                }
            }
            CaptureMode::Rounded => {
                if let Some(mut mask) = Mask::new(phys_rect.width, phys_rect.height)
                    && let Some(path) = build_rounded_rect_path(
                        0.0,
                        0.0,
                        phys_rect.width as f32,
                        phys_rect.height as f32,
                        style.corner_radius * avg_scale,
                    )
                {
                    mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
                    blend_masked_rect(
                        clean_src,
                        dst,
                        buf_w,
                        phys_rect.x,
                        phys_rect.y,
                        phys_rect.width,
                        phys_rect.height,
                        &mask,
                    );
                }
            }
            CaptureMode::Ellipse => {
                if let Some(mut mask) = Mask::new(phys_rect.width, phys_rect.height)
                    && let Some(path) = build_ellipse_path(
                        0.0,
                        0.0,
                        phys_rect.width as f32,
                        phys_rect.height as f32,
                    )
                {
                    mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
                    blend_masked_rect(
                        clean_src,
                        dst,
                        buf_w,
                        phys_rect.x,
                        phys_rect.y,
                        phys_rect.width,
                        phys_rect.height,
                        &mask,
                    );
                }
            }
            CaptureMode::Cutout => {
                let smoothed = smooth_curve_points(&gesture.points, 2);
                let local_pts: Vec<(f32, f32)> = smoothed
                    .iter()
                    .map(|pt| {
                        (
                            (pt.x * sx - f64::from(phys_rect.x)) as f32,
                            (pt.y * sy - f64::from(phys_rect.y)) as f32,
                        )
                    })
                    .collect();
                if let Some(mut mask) = Mask::new(phys_rect.width, phys_rect.height)
                    && let Some(path) = build_curve_path(&local_pts, true)
                {
                    mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
                    blend_masked_rect(
                        clean_src,
                        dst,
                        buf_w,
                        phys_rect.x,
                        phys_rect.y,
                        phys_rect.width,
                        phys_rect.height,
                        &mask,
                    );
                }
            }
        }
    }

    // Draw crisp anti-aliased accent border.
    let (ar, ag, ab, aa) = style.accent_rgba;
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(ar, ag, ab, aa);

    let stroke = Stroke {
        width: (style.stroke_width * avg_scale).max(1.0),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };

    let rx = phys_rect.x as f32;
    let ry = phys_rect.y as f32;
    let rw = phys_rect.width as f32;
    let rh = phys_rect.height as f32;

    match mode {
        CaptureMode::Rect | CaptureMode::Full => {
            if let Some(rect) = Rect::from_xywh(rx, ry, rw, rh) {
                let path = PathBuilder::from_rect(rect);
                frame_out.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        CaptureMode::Rounded => {
            if let Some(path) =
                build_rounded_rect_path(rx, ry, rw, rh, style.corner_radius * avg_scale)
            {
                frame_out.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        CaptureMode::Ellipse => {
            if let Some(path) = build_ellipse_path(rx, ry, rw, rh) {
                frame_out.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        CaptureMode::Lasso => {
            // Subtle outer bounding box preview alongside the smooth freeform stroke.
            if let Some(rect) = Rect::from_xywh(rx, ry, rw, rh) {
                let mut box_paint = Paint {
                    anti_alias: true,
                    ..Paint::default()
                };
                box_paint.set_color_rgba8(ar, ag, ab, aa / 2);
                let box_stroke = Stroke {
                    width: (stroke.width * 0.5).max(1.0),
                    ..Stroke::default()
                };
                let box_path = PathBuilder::from_rect(rect);
                frame_out.stroke_path(
                    &box_path,
                    &box_paint,
                    &box_stroke,
                    Transform::identity(),
                    None,
                );
            }
            let smoothed = smooth_curve_points(&gesture.points, 2);
            let pts: Vec<(f32, f32)> = smoothed
                .into_iter()
                .map(|pt| ((pt.x * sx) as f32, (pt.y * sy) as f32))
                .collect();
            if let Some(path) = build_curve_path(&pts, false) {
                frame_out.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        CaptureMode::Smart => {
            // Rounded snapped region border plus a soft two-pass glowing freeform stroke.
            let tx = smart_target.x as f32;
            let ty = smart_target.y as f32;
            let tw = smart_target.width as f32;
            let th = smart_target.height as f32;
            let r = (style.corner_radius * avg_scale)
                .min(tw * 0.25)
                .min(th * 0.25);
            if let Some(path) = build_rounded_rect_path(tx, ty, tw, th, r) {
                frame_out.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }

            let smoothed = smooth_curve_points(&gesture.points, 2);
            let pts: Vec<(f32, f32)> = smoothed
                .into_iter()
                .map(|pt| ((pt.x * sx) as f32, (pt.y * sy) as f32))
                .collect();
            if let Some(path) = build_curve_path(&pts, false) {
                let mut glow_paint = Paint {
                    anti_alias: true,
                    ..Paint::default()
                };
                glow_paint.set_color_rgba8(ar, ag, ab, 75);
                let glow_stroke = Stroke {
                    width: (stroke.width * 2.4).max(3.0),
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                frame_out.stroke_path(
                    &path,
                    &glow_paint,
                    &glow_stroke,
                    Transform::identity(),
                    None,
                );
                frame_out.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        CaptureMode::Cutout => {
            let smoothed = smooth_curve_points(&gesture.points, 2);
            let pts: Vec<(f32, f32)> = smoothed
                .into_iter()
                .map(|pt| ((pt.x * sx) as f32, (pt.y * sy) as f32))
                .collect();
            if let Some(path) = build_curve_path(&pts, true) {
                frame_out.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
    }
}

fn copy_rect_between_buffers(
    clean_src: &[u8],
    dst: &mut [u8],
    stride_px: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) {
    let row_bytes = (width as usize) * 4;
    let stride_bytes = (stride_px as usize) * 4;
    let x_offset = (x as usize) * 4;
    for row in 0..(height as usize) {
        let start = ((y as usize) + row) * stride_bytes + x_offset;
        let end = start + row_bytes;
        if end <= clean_src.len() && end <= dst.len() {
            dst[start..end].copy_from_slice(&clean_src[start..end]);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blend_masked_rect(
    clean_src: &[u8],
    dst: &mut [u8],
    stride_px: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    mask: &Mask,
) {
    let mask_data = mask.data();
    let stride_bytes = (stride_px as usize) * 4;
    let x_offset = (x as usize) * 4;
    let w = width as usize;

    for row in 0..(height as usize) {
        let row_start = ((y as usize) + row) * stride_bytes + x_offset;
        let row_end = row_start + w * 4;
        if row_end > clean_src.len() || row_end > dst.len() {
            break;
        }
        let mask_row = &mask_data[row * w..(row + 1) * w];
        let (src_px, _) = clean_src[row_start..row_end].as_chunks::<4>();
        let (dst_px, _) = dst[row_start..row_end].as_chunks_mut::<4>();

        for ((s, d), &ma) in src_px.iter().zip(dst_px.iter_mut()).zip(mask_row.iter()) {
            if ma == 0 {
                continue;
            }
            if ma == 255 {
                *d = *s;
            } else {
                let a = u16::from(ma);
                let inv = 255 - a;
                d[0] = ((u16::from(s[0]) * a + u16::from(d[0]) * inv + 127) / 255) as u8;
                d[1] = ((u16::from(s[1]) * a + u16::from(d[1]) * inv + 127) / 255) as u8;
                d[2] = ((u16::from(s[2]) * a + u16::from(d[2]) * inv + 127) / 255) as u8;
                d[3] = ((u16::from(s[3]) * a + u16::from(d[3]) * inv + 127) / 255) as u8;
            }
        }
    }
}

/// Copies only the clamped physical rectangle `(rx, ry, rw, rh)` from `src` into `dst`.
pub fn copy_pixmap_rect(src: &Pixmap, dst: &mut Pixmap, rx: u32, ry: u32, rw: u32, rh: u32) {
    copy_pixmap_rect_mut(src.as_ref(), &mut dst.as_mut(), rx, ry, rw, rh);
}

/// Copies only the clamped physical rectangle `(rx, ry, rw, rh)` from `src` into a borrowed [`PixmapMut`].
pub fn copy_pixmap_rect_mut(
    src: PixmapRef<'_>,
    dst: &mut PixmapMut<'_>,
    rx: u32,
    ry: u32,
    rw: u32,
    rh: u32,
) {
    let w = src.width().min(dst.width());
    let h = src.height().min(dst.height());
    let x0 = rx.min(w);
    let y0 = ry.min(h);
    let x1 = rx.saturating_add(rw).min(w);
    let y1 = ry.saturating_add(rh).min(h);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let src_stride = (src.width() as usize) * 4;
    let dst_stride = (dst.width() as usize) * 4;
    let src_data = src.data();
    let dst_data = dst.data_mut();
    let x_off = (x0 as usize) * 4;
    let row_bytes = ((x1 - x0) as usize) * 4;
    for row in (y0 as usize)..(y1 as usize) {
        let s_start = row * src_stride + x_off;
        let d_start = row * dst_stride + x_off;
        dst_data[d_start..d_start + row_bytes]
            .copy_from_slice(&src_data[s_start..s_start + row_bytes]);
    }
}

/// Blits only the clamped physical rectangle `(rx, ry, rw, rh)` into a `wl_shm` buffer slice.
#[allow(clippy::too_many_arguments)]
pub fn blit_pixmap_rect_to_shm(
    pixmap: &Pixmap,
    dst: &mut [u8],
    format: ShmTargetFormat,
    rx: u32,
    ry: u32,
    rw: u32,
    rh: u32,
) -> OverlayResult<()> {
    let src = pixmap.data();
    if dst.len() < src.len() {
        return Err(OverlayError::Render(format!(
            "SHM destination buffer too small: expected {} bytes, got {}",
            src.len(),
            dst.len()
        )));
    }
    let w = pixmap.width();
    let h = pixmap.height();
    let x0 = rx.min(w);
    let y0 = ry.min(h);
    let x1 = rx.saturating_add(rw).min(w);
    let y1 = ry.saturating_add(rh).min(h);
    if x1 <= x0 || y1 <= y0 {
        return Ok(());
    }

    let stride_bytes = (w as usize) * 4;
    let row_bytes = ((x1 - x0) as usize) * 4;
    let x_off = (x0 as usize) * 4;
    match format {
        ShmTargetFormat::Abgr8888 => {
            for row in (y0 as usize)..(y1 as usize) {
                let start = row * stride_bytes + x_off;
                let end = start + row_bytes;
                dst[start..end].copy_from_slice(&src[start..end]);
            }
        }
        ShmTargetFormat::Argb8888 => {
            for row in (y0 as usize)..(y1 as usize) {
                let start = row * stride_bytes + x_off;
                let end = start + row_bytes;
                let (src_chunks, _) = src[start..end].as_chunks::<4>();
                let (dst_chunks, _) = dst[start..end].as_chunks_mut::<4>();
                for (src_px, dst_px) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
                    *dst_px = [src_px[2], src_px[1], src_px[0], src_px[3]];
                }
            }
        }
    }
    Ok(())
}

/// Copies a `tiny-skia` premultiplied RGBA8 pixmap into a `wl_shm` buffer slice.
pub fn blit_pixmap_to_shm(
    pixmap: &Pixmap,
    dst: &mut [u8],
    format: ShmTargetFormat,
) -> OverlayResult<()> {
    let src = pixmap.data();
    if dst.len() < src.len() {
        return Err(OverlayError::Render(format!(
            "SHM destination buffer too small: expected {} bytes, got {}",
            src.len(),
            dst.len()
        )));
    }

    match format {
        ShmTargetFormat::Abgr8888 => {
            dst[..src.len()].copy_from_slice(src);
        }
        ShmTargetFormat::Argb8888 => {
            let (src_chunks, _) = src.as_chunks::<4>();
            let (dst_chunks, _) = dst[..src.len()].as_chunks_mut::<4>();
            for (src_px, dst_px) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
                // RGBA -> BGRA (little-endian Argb8888).
                *dst_px = [src_px[2], src_px[1], src_px[0], src_px[3]];
            }
        }
    }

    Ok(())
}

/// Finds the index of the pre-captured frame matching a Wayland layer-shell output.
/// Priority: connector name -> logical desktop position -> discovery index.
pub fn match_captured_output_index(
    outputs: &[CapturedOutput],
    output_name: Option<&str>,
    logical_pos: Option<(i32, i32)>,
    index: usize,
) -> Option<usize> {
    if let Some(name) = output_name
        && let Some(pos) = outputs
            .iter()
            .position(|o| o.output_name.as_deref() == Some(name))
    {
        return Some(pos);
    }

    if let Some(pos) = logical_pos
        && let Some(found) = outputs.iter().position(|o| o.logical_position == pos)
    {
        return Some(found);
    }

    (index < outputs.len()).then_some(index)
}

/// Matches a Wayland layer-shell output to its pre-captured frame.
/// Priority: connector name -> logical desktop position -> discovery index.
pub fn match_captured_output<'a>(
    outputs: &'a [CapturedOutput],
    output_name: Option<&str>,
    logical_pos: Option<(i32, i32)>,
    index: usize,
) -> Option<&'a CapturedOutput> {
    let idx = match_captured_output_index(outputs, output_name, logical_pos, index)?;
    outputs.get(idx)
}

/// Computes target physical buffer dimensions for a surface respecting `wp_viewporter`.
pub fn compute_buffer_dimensions(
    logical_w: u32,
    logical_h: u32,
    scale_120: Option<u32>,
    integer_scale: i32,
    captured_dims: Option<(u32, u32)>,
    has_viewporter: bool,
) -> (u32, u32) {
    let safe_int_scale = u32::try_from(integer_scale.max(1)).unwrap_or(1);

    if has_viewporter {
        if let Some((cw, ch)) = captured_dims
            && cw > 0
            && ch > 0
        {
            return (cw, ch);
        }

        if let Some(s120) = scale_120
            && s120 > 0
        {
            let bw = ((u64::from(logical_w) * u64::from(s120) + 60) / 120).max(1);
            let bh = ((u64::from(logical_h) * u64::from(s120) + 60) / 120).max(1);
            return (
                u32::try_from(bw).unwrap_or(logical_w.max(1)),
                u32::try_from(bh).unwrap_or(logical_h.max(1)),
            );
        }
    }

    (
        logical_w.saturating_mul(safe_int_scale).max(1),
        logical_h.saturating_mul(safe_int_scale).max(1),
    )
}

#[cfg(test)]
#[path = "render_test.rs"]
mod tests;
