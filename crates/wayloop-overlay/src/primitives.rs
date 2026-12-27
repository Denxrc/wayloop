//! Shared `tiny-skia` drawing and color blending primitives for overlay UI modules.

use crate::selection::build_rounded_rect_path;
use tiny_skia::{Paint, Path, PathBuilder, PixmapMut, Rect, Stroke, Transform};

/// Scales color alpha by `factor` clamped to `[0.0, 1.0]`.
pub fn scale_alpha(c: (u8, u8, u8, u8), factor: f32) -> (u8, u8, u8, u8) {
    let f = factor.clamp(0.0, 1.0);
    (c.0, c.1, c.2, (c.3 as f32 * f).round() as u8)
}

/// Linearly blends two RGBA tuples by `t` clamped to `[0.0, 1.0]`.
pub fn blend_rgba(a: (u8, u8, u8, u8), b: (u8, u8, u8, u8), t: f32) -> (u8, u8, u8, u8) {
    let tc = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * tc).round() as u8 };
    (ch(a.0, b.0), ch(a.1, b.1), ch(a.2, b.2), ch(a.3, b.3))
}

/// Fills a rounded rectangle with uniform corner radius.
pub fn fill_round_rect(
    pixmap: &mut PixmapMut<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    rgba: (u8, u8, u8, u8),
) {
    let Some(path) = build_rounded_rect_path(x, y, w, h, radius) else {
        return;
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(rgba.0, rgba.1, rgba.2, rgba.3);
    pixmap.fill_path(
        &path,
        &paint,
        tiny_skia::FillRule::Winding,
        Transform::identity(),
        None,
    );
}

/// Strokes a rounded rectangle outline with uniform corner radius.
#[allow(clippy::too_many_arguments)]
pub fn stroke_round_rect(
    pixmap: &mut PixmapMut<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    rgba: (u8, u8, u8, u8),
    width: f32,
) {
    let Some(path) = build_rounded_rect_path(x, y, w, h, radius) else {
        return;
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(rgba.0, rgba.1, rgba.2, rgba.3);
    let stroke = Stroke {
        width,
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

/// Builds a rounded rectangle path with independent top and bottom corner radii.
#[allow(clippy::too_many_arguments)]
pub fn build_asymmetric_round_rect(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    top_r: f32,
    bottom_r: f32,
) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let max_r = (w * 0.5).min(h * 0.5);
    let tr = top_r.clamp(0.0, max_r);
    let br = bottom_r.clamp(0.0, max_r);
    if tr <= 0.01 && br <= 0.01 {
        return Rect::from_xywh(x, y, w, h).map(PathBuilder::from_rect);
    }
    let mut pb = PathBuilder::new();
    const K: f32 = 0.552_284_8;
    let x1 = x + w;
    let y1 = y + h;
    pb.move_to(x + tr, y);
    pb.line_to(x1 - tr, y);
    if tr > 0.01 {
        pb.cubic_to(x1 - tr + tr * K, y, x1, y + tr - tr * K, x1, y + tr);
    }
    pb.line_to(x1, y1 - br);
    if br > 0.01 {
        pb.cubic_to(x1, y1 - br + br * K, x1 - br + br * K, y1, x1 - br, y1);
    }
    pb.line_to(x + br, y1);
    if br > 0.01 {
        pb.cubic_to(x + br - br * K, y1, x, y1 - br + br * K, x, y1 - br);
    }
    pb.line_to(x, y + tr);
    if tr > 0.01 {
        pb.cubic_to(x, y + tr - tr * K, x + tr - tr * K, y, x + tr, y);
    }
    pb.close();
    pb.finish()
}

/// Fills a rounded rectangle with independent top and bottom corner radii.
#[allow(clippy::too_many_arguments)]
pub fn fill_asymmetric_round_rect(
    pixmap: &mut PixmapMut<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    top_r: f32,
    bottom_r: f32,
    rgba: (u8, u8, u8, u8),
) {
    let Some(path) = build_asymmetric_round_rect(x, y, w, h, top_r, bottom_r) else {
        return;
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(rgba.0, rgba.1, rgba.2, rgba.3);
    pixmap.fill_path(
        &path,
        &paint,
        tiny_skia::FillRule::Winding,
        Transform::identity(),
        None,
    );
}
