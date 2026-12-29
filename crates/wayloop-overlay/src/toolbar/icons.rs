//! Vector icon rendering for toolbar capsule buttons.

use super::types::ToolbarButtonKind;
use crate::selection::{build_ellipse_path, build_rounded_rect_path};
use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Rect, Stroke, Transform};
use wayloop_core::{CaptureAction, CaptureMode};

pub(super) fn draw_icon(
    pixmap: &mut PixmapMut<'_>,
    kind: ToolbarButtonKind,
    cx: f32,
    cy: f32,
    size: f32,
    rgba: (u8, u8, u8, u8),
    scale: f32,
) {
    let r = size * 0.42;
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(rgba.0, rgba.1, rgba.2, rgba.3);
    let stroke = Stroke {
        width: (1.6 * scale).max(1.2),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };

    match kind {
        ToolbarButtonKind::Mode(CaptureMode::Smart) => {
            let inner = r * 0.34;
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r);
            pb.quad_to(cx, cy, cx + r, cy);
            pb.quad_to(cx, cy, cx, cy + r);
            pb.quad_to(cx, cy, cx - r, cy);
            pb.quad_to(cx, cy, cx, cy - r);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.fill_path(
                    &p,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
            if let Some(dot) = build_ellipse_path(cx + r * 0.65, cy - r * 0.85, inner, inner) {
                pixmap.fill_path(
                    &dot,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        ToolbarButtonKind::Mode(CaptureMode::Rect) => {
            if let Some(rect) = Rect::from_xywh(cx - r, cy - r * 0.78, r * 2.0, r * 1.56) {
                let path = PathBuilder::from_rect(rect);
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Mode(CaptureMode::Lasso) => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r * 0.7, cy + r * 0.35);
            pb.cubic_to(
                cx - r * 1.1,
                cy - r * 0.9,
                cx + r * 0.9,
                cy - r * 1.0,
                cx + r * 0.85,
                cy + r * 0.1,
            );
            pb.cubic_to(
                cx + r * 0.8,
                cy + r * 0.95,
                cx - r * 0.25,
                cy + r * 0.8,
                cx - r * 0.5,
                cy + r * 0.2,
            );
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Mode(CaptureMode::Cutout) => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r * 0.9);
            pb.cubic_to(
                cx + r * 1.0,
                cy - r * 0.7,
                cx + r,
                cy + r * 0.7,
                cx,
                cy + r * 0.9,
            );
            pb.cubic_to(
                cx - r * 1.0,
                cy + r * 0.65,
                cx - r,
                cy - r * 0.7,
                cx,
                cy - r * 0.9,
            );
            pb.close();
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
            if let Some(dot) = build_ellipse_path(cx - r * 0.22, cy - r * 0.22, r * 0.44, r * 0.44)
            {
                pixmap.fill_path(
                    &dot,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        ToolbarButtonKind::Mode(CaptureMode::Ellipse) => {
            if let Some(path) = build_ellipse_path(cx - r, cy - r * 0.82, r * 2.0, r * 1.64) {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Mode(CaptureMode::Rounded) => {
            if let Some(path) =
                build_rounded_rect_path(cx - r, cy - r * 0.78, r * 2.0, r * 1.56, r * 0.48)
            {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Mode(CaptureMode::Full) => {
            let l = r * 0.55;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r, cy - r + l);
            pb.line_to(cx - r, cy - r);
            pb.line_to(cx - r + l, cy - r);
            pb.move_to(cx + r - l, cy - r);
            pb.line_to(cx + r, cy - r);
            pb.line_to(cx + r, cy - r + l);
            pb.move_to(cx + r, cy + r - l);
            pb.line_to(cx + r, cy + r);
            pb.line_to(cx + r - l, cy + r);
            pb.move_to(cx - r + l, cy + r);
            pb.line_to(cx - r, cy + r);
            pb.line_to(cx - r, cy + r - l);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Action(CaptureAction::Copy) => {
            if let Some(back) = build_rounded_rect_path(
                cx - r * 0.85,
                cy - r * 0.85,
                r * 1.2,
                r * 1.35,
                1.5 * scale,
            ) {
                pixmap.stroke_path(&back, &paint, &stroke, Transform::identity(), None);
            }
            if let Some(front) = build_rounded_rect_path(
                cx - r * 0.35,
                cy - r * 0.35,
                r * 1.2,
                r * 1.35,
                1.5 * scale,
            ) {
                pixmap.stroke_path(&front, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Action(CaptureAction::Save) => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r * 0.9);
            pb.line_to(cx, cy + r * 0.35);
            pb.move_to(cx - r * 0.45, cy - r * 0.1);
            pb.line_to(cx, cy + r * 0.35);
            pb.line_to(cx + r * 0.45, cy - r * 0.1);
            pb.move_to(cx - r * 0.85, cy + r * 0.55);
            pb.line_to(cx - r * 0.85, cy + r * 0.85);
            pb.line_to(cx + r * 0.85, cy + r * 0.85);
            pb.line_to(cx + r * 0.85, cy + r * 0.55);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Action(CaptureAction::Both) => {
            // Compact clipboard card (top-left) paired with a down-arrow tray (bottom-right).
            if let Some(card) = build_rounded_rect_path(
                cx - r * 0.9,
                cy - r * 0.85,
                r * 1.05,
                r * 1.25,
                1.5 * scale,
            ) {
                pixmap.stroke_path(&card, &paint, &stroke, Transform::identity(), None);
            }
            let ax = cx + r * 0.48;
            let mut pb = PathBuilder::new();
            pb.move_to(ax, cy - r * 0.2);
            pb.line_to(ax, cy + r * 0.55);
            pb.move_to(ax - r * 0.32, cy + r * 0.22);
            pb.line_to(ax, cy + r * 0.55);
            pb.line_to(ax + r * 0.32, cy + r * 0.22);
            pb.move_to(ax - r * 0.48, cy + r * 0.82);
            pb.line_to(ax + r * 0.48, cy + r * 0.82);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Action(CaptureAction::Ocr) => {
            // Rounded corner brackets framing three spaced text lines for clear OCR legibility at 14-16 px.
            let l = r * 0.50;
            let cr = r * 0.24;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r, cy - r + l);
            pb.line_to(cx - r, cy - r + cr);
            pb.quad_to(cx - r, cy - r, cx - r + cr, cy - r);
            pb.line_to(cx - r + l, cy - r);
            pb.move_to(cx + r - l, cy - r);
            pb.line_to(cx + r - cr, cy - r);
            pb.quad_to(cx + r, cy - r, cx + r, cy - r + cr);
            pb.line_to(cx + r, cy - r + l);
            pb.move_to(cx + r, cy + r - l);
            pb.line_to(cx + r, cy + r - cr);
            pb.quad_to(cx + r, cy + r, cx + r - cr, cy + r);
            pb.line_to(cx + r - l, cy + r);
            pb.move_to(cx - r + l, cy + r);
            pb.line_to(cx - r + cr, cy + r);
            pb.quad_to(cx - r, cy + r, cx - r, cy + r - cr);
            pb.line_to(cx - r, cy + r - l);
            pb.move_to(cx - r * 0.44, cy - r * 0.46);
            pb.line_to(cx + r * 0.44, cy - r * 0.46);
            pb.move_to(cx - r * 0.44, cy);
            pb.line_to(cx + r * 0.44, cy);
            pb.move_to(cx - r * 0.44, cy + r * 0.46);
            pb.line_to(cx + r * 0.18, cy + r * 0.46);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Action(CaptureAction::Lens) => {
            if let Some(path) = build_ellipse_path(cx - r * 0.45, cy - r * 0.45, r * 0.9, r * 0.9) {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
            let l = r * 0.45;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r, cy - r + l);
            pb.line_to(cx - r, cy - r);
            pb.line_to(cx - r + l, cy - r);
            pb.move_to(cx + r - l, cy + r);
            pb.line_to(cx + r, cy + r);
            pb.line_to(cx + r, cy + r - l);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Action(CaptureAction::Ai) => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r);
            pb.line_to(cx + r * 0.65, cy);
            pb.line_to(cx, cy + r);
            pb.line_to(cx - r * 0.65, cy);
            pb.close();
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Settings => {
            let ring_r = r * 0.6;
            if let Some(ring) =
                build_ellipse_path(cx - ring_r, cy - ring_r, ring_r * 2.0, ring_r * 2.0)
            {
                pixmap.stroke_path(&ring, &paint, &stroke, Transform::identity(), None);
            }
            let mut pb = PathBuilder::new();
            for i in 0..6 {
                let angle = (i as f32) * std::f32::consts::FRAC_PI_3;
                let (sin_a, cos_a) = angle.sin_cos();
                pb.move_to(cx + cos_a * ring_r, cy + sin_a * ring_r);
                pb.line_to(cx + cos_a * r, cy + sin_a * r);
            }
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Close => {
            let d = r * 0.72;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - d, cy - d);
            pb.line_to(cx + d, cy + d);
            pb.move_to(cx + d, cy - d);
            pb.line_to(cx - d, cy + d);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
    }
}
