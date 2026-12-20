//! CPU rendering helpers, pixel conversion, output matching, and HiDPI buffer math.

use crate::error::{OverlayError, OverlayResult};
use crate::selection::{
    ActiveGesture, InputModifiers, build_curve_path, build_ellipse_path, build_rounded_rect_path,
    smooth_curve_points,
};
use tiny_skia::{
    BlendMode, Color, FillRule, IntSize, LineCap, LineJoin, Mask, Paint, PathBuilder, Pixmap, Rect,
    Stroke, Transform,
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

/// Converts straight RGBA8 pixels to premultiplied RGBA8 and applies a black dimming scrim once.
pub fn bake_dimmed_pixmap(
    rgba: &[u8],
    width: u32,
    height: u32,
    dim_opacity: f32,
) -> OverlayResult<Pixmap> {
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

    for (src_px, dst_px) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
        let a = src_px[3];
        if a == 255 {
            *dst_px = *src_px;
        } else if a == 0 {
            *dst_px = [0, 0, 0, 0];
        } else {
            let alpha = u16::from(a);
            dst_px[0] = ((u16::from(src_px[0]) * alpha + 127) / 255) as u8;
            dst_px[1] = ((u16::from(src_px[1]) * alpha + 127) / 255) as u8;
            dst_px[2] = ((u16::from(src_px[2]) * alpha + 127) / 255) as u8;
            dst_px[3] = a;
        }
    }

    let size = IntSize::from_wh(width, height)
        .ok_or_else(|| OverlayError::Render("Invalid pixmap dimensions".to_string()))?;
    let mut pixmap = Pixmap::from_vec(premul, size)
        .ok_or_else(|| OverlayError::Render("Failed to construct tiny-skia Pixmap".to_string()))?;

    let opacity = sanitize_dim_opacity(dim_opacity);
    if opacity > 0.0
        && let Some(rect) = Rect::from_xywh(0.0, 0.0, width as f32, height as f32)
    {
        let mut paint = Paint {
            blend_mode: BlendMode::SourceOver,
            anti_alias: false,
            ..Paint::default()
        };
        paint.set_color(Color::from_rgba(0.0, 0.0, 0.0, opacity).unwrap_or(Color::BLACK));
        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    }

    Ok(pixmap)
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
    let w = src.width().min(dst.width());
    let h = src.height().min(dst.height());
    let x0 = rx.min(w);
    let y0 = ry.min(h);
    let x1 = rx.saturating_add(rw).min(w);
    let y1 = ry.saturating_add(rh).min(h);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    copy_rect_between_buffers(src.data(), dst.data_mut(), w, x0, y0, x1 - x0, y1 - y0);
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

/// Matches a Wayland layer-shell output to its pre-captured frame.
/// Priority: connector name -> logical desktop position -> discovery index.
pub fn match_captured_output<'a>(
    outputs: &'a [CapturedOutput],
    output_name: Option<&str>,
    logical_pos: Option<(i32, i32)>,
    index: usize,
) -> Option<&'a CapturedOutput> {
    if let Some(name) = output_name
        && let Some(found) = outputs
            .iter()
            .find(|o| o.output_name.as_deref() == Some(name))
    {
        return Some(found);
    }

    if let Some(pos) = logical_pos
        && let Some(found) = outputs.iter().find(|o| o.logical_position == pos)
    {
        return Some(found);
    }

    outputs.get(index)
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
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use wayloop_capture::{CapturedFrame, OutputTransform};

    fn make_output(
        name: Option<&str>,
        global_name: u32,
        pos: (i32, i32),
        w: u32,
        h: u32,
    ) -> CapturedOutput {
        CapturedOutput {
            output_name: name.map(str::to_string),
            global_name,
            logical_position: pos,
            logical_size: Some((w as i32, h as i32)),
            scale_factor: 1,
            transform: OutputTransform::Normal,
            frame: CapturedFrame::new(vec![0u8; (w * h * 4) as usize], w, h),
        }
    }

    #[test]
    fn test_select_shm_format_prefers_abgr8888_and_falls_back_to_argb8888() {
        assert_eq!(
            select_shm_format(&[wl_shm::Format::Argb8888, wl_shm::Format::Abgr8888]),
            ShmTargetFormat::Abgr8888
        );
        assert_eq!(
            select_shm_format(&[wl_shm::Format::Argb8888, wl_shm::Format::Xrgb8888]),
            ShmTargetFormat::Argb8888
        );
        assert_eq!(select_shm_format(&[]), ShmTargetFormat::Argb8888);
    }

    #[test]
    fn test_parse_hex_rgba_valid_and_invalid() {
        assert_eq!(parse_hex_rgba("#181825"), Some((0x18, 0x18, 0x25, 0xFF)));
        assert_eq!(parse_hex_rgba("#38BDF8E6"), Some((0x38, 0xBD, 0xF8, 0xE6)));
        assert_eq!(parse_hex_rgba("181825"), None);
        assert_eq!(parse_hex_rgba("#12345"), None);
        assert_eq!(parse_hex_rgba("#ZZZZZZ"), None);
    }

    #[test]
    fn test_bake_dimmed_pixmap_opacity_bounds_and_invalid_inputs() {
        let white = [255, 255, 255, 255];

        // Zero dimming keeps pixel untouched.
        let untouched = bake_dimmed_pixmap(&white, 1, 1, 0.0).expect("0.0 opacity");
        assert_eq!(untouched.data(), &[255, 255, 255, 255]);

        // NaN is sanitized to 0.0.
        let nan_dim = bake_dimmed_pixmap(&white, 1, 1, f32::NAN).expect("NaN opacity");
        assert_eq!(nan_dim.data(), &[255, 255, 255, 255]);

        // 1.0 (or >1.0 clamped) turns opaque white into black.
        let full_dim = bake_dimmed_pixmap(&white, 1, 1, 2.5).expect("clamped 1.0 opacity");
        assert_eq!(full_dim.data(), &[0, 0, 0, 255]);

        // 0.5 halves luminance approximately.
        let half_dim = bake_dimmed_pixmap(&white, 1, 1, 0.5).expect("0.5 opacity");
        assert!(half_dim.data()[0] > 120 && half_dim.data()[0] < 135);
        assert_eq!(half_dim.data()[3], 255);

        // Invalid dimensions and undersized buffer fail cleanly.
        assert!(bake_dimmed_pixmap(&white, 0, 1, 0.4).is_err());
        assert!(bake_dimmed_pixmap(&white, 1, 0, 0.4).is_err());
        assert!(bake_dimmed_pixmap(&[0, 0], 1, 1, 0.4).is_err());
    }

    #[test]
    fn test_blit_pixmap_to_shm_abgr_and_argb_and_undersized_dst() {
        let src_rgba = [10, 20, 30, 255];
        let pixmap = bake_dimmed_pixmap(&src_rgba, 1, 1, 0.0).expect("1x1 pixmap");

        let mut abgr_dst = [0u8; 4];
        blit_pixmap_to_shm(&pixmap, &mut abgr_dst, ShmTargetFormat::Abgr8888).expect("abgr blit");
        assert_eq!(abgr_dst, [10, 20, 30, 255]);

        let mut argb_dst = [0u8; 4];
        blit_pixmap_to_shm(&pixmap, &mut argb_dst, ShmTargetFormat::Argb8888).expect("argb blit");
        assert_eq!(argb_dst, [30, 20, 10, 255]);

        let mut too_small = [0u8; 3];
        assert!(blit_pixmap_to_shm(&pixmap, &mut too_small, ShmTargetFormat::Abgr8888).is_err());
    }

    #[test]
    fn test_match_captured_output_priority_name_pos_index() {
        let outputs = vec![
            make_output(Some("DP-1"), 1, (0, 0), 2560, 1440),
            make_output(Some("HDMI-A-1"), 2, (2560, 0), 1920, 1080),
        ];

        // Priority 1: exact name wins over position and index.
        let by_name = match_captured_output(&outputs, Some("HDMI-A-1"), Some((0, 0)), 0)
            .expect("match by name");
        assert_eq!(by_name.output_name.as_deref(), Some("HDMI-A-1"));

        // Priority 2: logical position wins over index when name does not match.
        let by_pos = match_captured_output(&outputs, Some("UNKNOWN"), Some((2560, 0)), 0)
            .expect("match by pos");
        assert_eq!(by_pos.output_name.as_deref(), Some("HDMI-A-1"));

        // Priority 3: index fallback when neither name nor position matches.
        let by_idx =
            match_captured_output(&outputs, None, Some((9999, 0)), 1).expect("match by index");
        assert_eq!(by_idx.output_name.as_deref(), Some("HDMI-A-1"));

        // Out-of-bounds fallback returns None.
        assert!(match_captured_output(&outputs, None, Some((9999, 0)), 5).is_none());
    }

    #[test]
    fn test_compute_buffer_dimensions_with_and_without_viewporter() {
        // Viewporter prefers native captured dimensions for 1:1 sharpness.
        assert_eq!(
            compute_buffer_dimensions(1536, 864, Some(150), 2, Some((1920, 1080)), true),
            (1920, 1080)
        );

        // Viewporter without captured dims uses fractional scale (150/120 = 1.25).
        assert_eq!(
            compute_buffer_dimensions(1536, 864, Some(150), 2, None, true),
            (1920, 1080)
        );

        // Without viewporter, integer scale is enforced (ignoring captured/fractional dims).
        assert_eq!(
            compute_buffer_dimensions(1536, 864, Some(150), 2, Some((1920, 1080)), false),
            (3072, 1728)
        );

        // Never returns zero dimensions.
        assert_eq!(
            compute_buffer_dimensions(0, 0, None, 0, None, false),
            (1, 1)
        );
    }

    #[test]
    fn test_compose_selection_frame_reveals_clean_interior_and_draws_accent_border() {
        let w = 100u32;
        let h = 100u32;
        let white: Vec<u8> = std::iter::repeat_n([255u8, 255, 255, 255], (w * h) as usize)
            .flatten()
            .collect();
        let clean = bake_clean_pixmap(&white, w, h).expect("clean pixmap");
        let dimmed = bake_dimmed_pixmap(&white, w, h, 0.5).expect("dimmed pixmap");
        let mut out = Pixmap::new(w, h).expect("out pixmap");

        let mut gesture = ActiveGesture::start(CaptureMode::Rect, (20.0, 20.0));
        gesture.update((60.0, 60.0), InputModifiers::default(), (100.0, 100.0));

        let style = SelectionStyle {
            accent_rgba: (56, 189, 248, 255),
            stroke_width: 2.0,
            corner_radius: 12.0,
        };
        compose_selection_frame(
            &mut out,
            &clean,
            &dimmed,
            CaptureMode::Rect,
            &gesture,
            InputModifiers::default(),
            (w, h),
            style,
            None,
        );

        let px = |x: u32, y: u32| -> [u8; 4] {
            let idx = ((y * w + x) * 4) as usize;
            [
                out.data()[idx],
                out.data()[idx + 1],
                out.data()[idx + 2],
                out.data()[idx + 3],
            ]
        };

        // Outside remains dimmed.
        assert!(px(5, 5)[0] < 140);
        // Interior is bright original white.
        assert_eq!(px(40, 40), [255, 255, 255, 255]);
        // Border pixel carries the accent tint (blue channel > red channel).
        let border = px(20, 40);
        assert!(border[2] > border[0]);
    }

    #[test]
    fn test_copy_and_blit_pixmap_rect_matches_full_blit() {
        let (w, h) = (32u32, 24u32);
        let mut src = Pixmap::new(w, h).expect("src");
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let d = src.data_mut();
                d[i] = (x * 7) as u8;
                d[i + 1] = (y * 9) as u8;
                d[i + 2] = (x.wrapping_add(y) * 5) as u8;
                d[i + 3] = 255;
            }
        }

        let mut dst_copy = Pixmap::new(w, h).expect("dst_copy");
        copy_pixmap_rect(&src, &mut dst_copy, 5, 4, 12, 10);

        for fmt in [ShmTargetFormat::Abgr8888, ShmTargetFormat::Argb8888] {
            let mut full = vec![0u8; (w * h * 4) as usize];
            let mut partial = vec![0u8; (w * h * 4) as usize];
            blit_pixmap_to_shm(&src, &mut full, fmt).expect("full blit");
            blit_pixmap_rect_to_shm(&dst_copy, &mut partial, fmt, 5, 4, 12, 10)
                .expect("partial blit");
            for y in 4..14 {
                for x in 5..17 {
                    let i = ((y * w + x) * 4) as usize;
                    assert_eq!(&partial[i..i + 4], &full[i..i + 4]);
                }
            }
            // Outside damaged rect stays zeroed.
            assert_eq!(&partial[0..4], &[0, 0, 0, 0]);
        }
    }
}
