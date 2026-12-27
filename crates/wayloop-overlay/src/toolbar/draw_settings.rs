//! Rendering for the Material 3 Expressive 5-tab settings sheet popover.

use super::icons::draw_icon;
use super::types::*;
use crate::motion::UiMotionState;
use crate::primitives::{
    blend_rgba, fill_asymmetric_round_rect, fill_round_rect, scale_alpha, stroke_round_rect,
};
use crate::selection::build_ellipse_path;
use crate::text::TextRenderer;
use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapMut, Stroke, Transform};
use wayloop_core::{MaterialPalette, ThemePreset};

/// Draws the Material 3 Expressive 5-tab settings sheet with grouped cards, sliders, and springs.
#[allow(clippy::too_many_arguments)]
pub fn draw_settings_panel(
    pixmap: &mut Pixmap,
    layout: &ToolbarLayout,
    theme: ToolbarTheme,
    motion: &UiMotionState,
    active_slider: Option<SliderKind>,
    scale: f32,
    text_renderer: &TextRenderer,
) {
    draw_settings_panel_mut(
        &mut pixmap.as_mut(),
        layout,
        theme,
        motion,
        active_slider,
        scale,
        text_renderer,
    );
}

/// Draws the Material 3 Expressive 5-tab settings sheet directly into a borrowed [`PixmapMut`].
#[allow(clippy::too_many_arguments)]
pub fn draw_settings_panel_mut(
    pixmap: &mut PixmapMut<'_>,
    layout: &ToolbarLayout,
    theme: ToolbarTheme,
    motion: &UiMotionState,
    active_slider: Option<SliderKind>,
    scale: f32,
    text_renderer: &TextRenderer,
) {
    let Some(panel) = layout.settings_panel_rect else {
        return;
    };
    let open_t = motion.popover_open.value;
    let alpha = open_t.clamp(0.0, 1.0);
    if alpha < 0.02 {
        return;
    }

    let pal = theme.palette;
    let dy = (1.0 - open_t)
        * if layout.is_bottom_anchored {
            12.0
        } else {
            -12.0
        }
        * scale;
    let draw_h = if motion.popover_height.value > 40.0 {
        motion.popover_height.value
    } else {
        panel.h
    };
    let pr = 24.0 * scale;

    // Soft elevation shadow + tonal container sheet (no wireframe border).
    fill_round_rect(
        pixmap,
        panel.x * scale,
        panel.y * scale + dy + 5.0 * scale,
        panel.w * scale,
        draw_h * scale,
        pr,
        scale_alpha((0, 0, 0, if pal.is_light { 42 } else { 118 }), alpha),
    );
    fill_round_rect(
        pixmap,
        panel.x * scale,
        panel.y * scale + dy,
        panel.w * scale,
        draw_h * scale,
        pr,
        scale_alpha(pal.surface_container(), alpha),
    );

    // Backdrops (segmented tab strip well).
    for (rect, rad) in &layout.settings_backdrops {
        fill_round_rect(
            pixmap,
            rect.x * scale,
            rect.y * scale + dy,
            rect.w * scale,
            rect.h * scale,
            rad * scale,
            scale_alpha(pal.surface_container_high(), alpha),
        );
    }

    // Gliding segmented tab indicator pill.
    if let Some(first_tab) = layout
        .settings_controls
        .iter()
        .find(|c| c.visual == ControlVisual::Tab)
        && motion.tab_pill_w.value > 1.0
    {
        fill_round_rect(
            pixmap,
            motion.tab_pill_x.value * scale,
            first_tab.rect.y * scale + dy,
            motion.tab_pill_w.value * scale,
            first_tab.rect.h * scale,
            first_tab.rect.h * scale * 0.5,
            scale_alpha(pal.secondary_container, alpha),
        );
    }

    // Section headings and status text.
    let base_font = layout.base_font_px;
    for deco in &layout.settings_decorations {
        let fpx = deco.font_px * scale;
        let col = match deco.kind {
            DecorationKind::SectionHeading => pal.primary,
            DecorationKind::StatusOk => pal.tertiary,
            DecorationKind::StatusWarn => pal.error,
            DecorationKind::EditHint => pal.on_surface_variant,
        };
        if deco.kind == DecorationKind::SectionHeading {
            text_renderer.draw_text_medium_mut(
                pixmap,
                deco.x * scale,
                deco.y * scale + dy,
                &deco.text,
                fpx,
                scale_alpha(col, alpha),
            );
        } else {
            text_renderer.draw_text_mut(
                pixmap,
                deco.x * scale,
                deco.y * scale + dy,
                &deco.text,
                fpx,
                scale_alpha(col, alpha),
            );
        }
    }

    // Interactive Material 3 Expressive controls.
    for ctrl in &layout.settings_controls {
        let rx = ctrl.rect.x * scale;
        let ry = ctrl.rect.y * scale + dy;
        let rw = ctrl.rect.w * scale;
        let rh = ctrl.rect.h * scale;

        match ctrl.visual {
            ControlVisual::Tab => {
                let fpx = (base_font - 0.5).max(11.0) * scale;
                let (tw, th) = if ctrl.active {
                    text_renderer.measure_text_medium(ctrl.label, fpx)
                } else {
                    text_renderer.measure_text(ctrl.label, fpx)
                };
                let fg = if ctrl.active {
                    pal.on_secondary_container
                } else {
                    pal.on_surface_variant
                };
                if ctrl.active {
                    text_renderer.draw_text_medium_mut(
                        pixmap,
                        rx + (rw - tw) * 0.5,
                        ry + (rh - th) * 0.5,
                        ctrl.label,
                        fpx,
                        scale_alpha(fg, alpha),
                    );
                } else {
                    text_renderer.draw_text_mut(
                        pixmap,
                        rx + (rw - tw) * 0.5,
                        ry + (rh - th) * 0.5,
                        ctrl.label,
                        fpx,
                        scale_alpha(fg, alpha),
                    );
                }
            }
            ControlVisual::ModeChip(mode) => {
                let bg = if ctrl.active {
                    pal.primary_container
                } else {
                    pal.surface_container_high()
                };
                let fg = if ctrl.active {
                    pal.on_primary_container
                } else {
                    pal.on_surface_variant
                };
                let rad = if ctrl.active { rh * 0.5 } else { 10.0 * scale };
                fill_round_rect(pixmap, rx, ry, rw, rh, rad, scale_alpha(bg, alpha));
                draw_icon(
                    pixmap,
                    ToolbarButtonKind::Mode(mode),
                    rx + rw * 0.5,
                    ry + rh * 0.5,
                    14.5 * scale,
                    scale_alpha(fg, alpha),
                    scale,
                );
            }
            ControlVisual::ActionChip(action) => {
                let bg = if ctrl.active {
                    pal.primary_container
                } else {
                    pal.surface_container_high()
                };
                let fg = if ctrl.active {
                    pal.on_primary_container
                } else {
                    pal.on_surface_variant
                };
                let rad = if ctrl.active { rh * 0.5 } else { 10.0 * scale };
                fill_round_rect(pixmap, rx, ry, rw, rh, rad, scale_alpha(bg, alpha));
                draw_icon(
                    pixmap,
                    ToolbarButtonKind::Action(action),
                    rx + rw * 0.5,
                    ry + rh * 0.5,
                    14.0 * scale,
                    scale_alpha(fg, alpha),
                    scale,
                );
            }
            ControlVisual::PresetChip | ControlVisual::MotionChip => {
                let bg = if ctrl.active {
                    pal.secondary_container
                } else {
                    pal.surface_container_high()
                };
                let fg = if ctrl.active {
                    pal.on_secondary_container
                } else {
                    pal.on_surface_variant
                };
                let text = if ctrl.visual == ControlVisual::MotionChip {
                    ctrl.label
                } else {
                    &ctrl.value_text
                };
                fill_round_rect(pixmap, rx, ry, rw, rh, rh * 0.5, scale_alpha(bg, alpha));
                let fpx = (base_font - 1.5).max(10.5) * scale;
                let (tw, th) = text_renderer.measure_text(text, fpx);
                text_renderer.draw_text_mut(
                    pixmap,
                    rx + (rw - tw) * 0.5,
                    ry + (rh - th) * 0.5,
                    text,
                    fpx,
                    scale_alpha(fg, alpha),
                );
            }
            ControlVisual::SwatchChip(preset) => {
                let bg = if ctrl.active {
                    pal.primary_container
                } else {
                    pal.surface_container_high()
                };
                let fg = if ctrl.active {
                    pal.on_primary_container
                } else {
                    pal.on_surface
                };
                let rad = if ctrl.active { rh * 0.5 } else { 12.0 * scale };
                fill_round_rect(pixmap, rx, ry, rw, rh, rad, scale_alpha(bg, alpha));

                // Classic Material You 3-tone color picker circle.
                let sample = MaterialPalette::for_preset(preset);
                let dot_d = 16.0 * scale;
                let cx = rx + 7.0 * scale + dot_d * 0.5;
                let cy = ry + rh * 0.5;
                let r = dot_d * 0.5;
                let (top_c, bl_c, br_c) = match preset {
                    ThemePreset::Termonet => (pal.primary, pal.secondary_container, pal.tertiary),
                    ThemePreset::Custom => (pal.secondary, pal.primary_container, pal.tertiary),
                    _ => (sample.primary, sample.secondary_container, sample.tertiary),
                };
                draw_three_tone_swatch(pixmap, cx, cy, r, top_c, bl_c, br_c, alpha);

                let fpx = (base_font - 1.5).max(10.5) * scale;
                let (_, th) = text_renderer.measure_text(ctrl.label, fpx);
                text_renderer.draw_text_mut(
                    pixmap,
                    cx + r + 7.0 * scale,
                    ry + (rh - th) * 0.5,
                    ctrl.label,
                    fpx,
                    scale_alpha(fg, alpha),
                );
            }
            ControlVisual::SwitchRow { id, card } => {
                let (tr, br) = card.radii();
                fill_asymmetric_round_rect(
                    pixmap,
                    rx,
                    ry,
                    rw,
                    rh,
                    tr * scale,
                    br * scale,
                    scale_alpha(pal.surface_container_high(), alpha),
                );
                let fpx = base_font * scale;
                let (_, lh) = text_renderer.measure_text(ctrl.label, fpx);
                text_renderer.draw_text_mut(
                    pixmap,
                    rx + 12.0 * scale,
                    ry + (rh - lh) * 0.5,
                    ctrl.label,
                    fpx,
                    scale_alpha(pal.on_surface, alpha),
                );

                // Spring-animated M3 Expressive switch with `✓` inside thumb.
                let t = motion.switches[id as usize].value.clamp(0.0, 1.0);
                let sw_w = 40.0 * scale;
                let sw_h = 22.0 * scale;
                let sx = rx + rw - sw_w - 10.0 * scale;
                let sy = ry + (rh - sw_h) * 0.5;
                let track_col = blend_rgba(pal.surface_container_highest(), pal.primary, t);
                fill_round_rect(
                    pixmap,
                    sx,
                    sy,
                    sw_w,
                    sw_h,
                    sw_h * 0.5,
                    scale_alpha(track_col, alpha),
                );
                if t < 0.92 {
                    stroke_round_rect(
                        pixmap,
                        sx,
                        sy,
                        sw_w,
                        sw_h,
                        sw_h * 0.5,
                        scale_alpha(pal.outline, alpha * (1.0 - t)),
                        1.2 * scale.max(1.0),
                    );
                }
                let thumb_d = (12.0 + 6.0 * t) * scale;
                let tx_off = sx + 5.0 * scale;
                let tx_on = sx + sw_w - thumb_d - 2.0 * scale;
                let tx = tx_off + (tx_on - tx_off) * t;
                let ty = sy + (sw_h - thumb_d) * 0.5;
                let thumb_col = blend_rgba(pal.outline, pal.on_primary, t);
                if let Some(p) = build_ellipse_path(tx, ty, thumb_d, thumb_d) {
                    let mut paint = Paint {
                        anti_alias: true,
                        ..Paint::default()
                    };
                    let tc = scale_alpha(thumb_col, alpha);
                    paint.set_color_rgba8(tc.0, tc.1, tc.2, tc.3);
                    pixmap.fill_path(
                        &p,
                        &paint,
                        tiny_skia::FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
                if t > 0.55 {
                    let check_alpha = ((t - 0.55) / 0.45).clamp(0.0, 1.0) * alpha;
                    draw_checkmark(
                        pixmap,
                        tx + thumb_d * 0.5,
                        ty + thumb_d * 0.5,
                        thumb_d * 0.30,
                        scale_alpha(pal.primary, check_alpha),
                        1.5 * scale.max(1.0),
                    );
                }
            }
            ControlVisual::CycleRow { card } => {
                let (tr, br) = card.radii();
                fill_asymmetric_round_rect(
                    pixmap,
                    rx,
                    ry,
                    rw,
                    rh,
                    tr * scale,
                    br * scale,
                    scale_alpha(pal.surface_container_high(), alpha),
                );
                let fpx = base_font * scale;
                let (_, lh) = text_renderer.measure_text(ctrl.label, fpx);
                text_renderer.draw_text_mut(
                    pixmap,
                    rx + 12.0 * scale,
                    ry + (rh - lh) * 0.5,
                    ctrl.label,
                    fpx,
                    scale_alpha(pal.on_surface, alpha),
                );

                let vfpx = (base_font - 0.5).max(11.0) * scale;
                let (vw, vh) = text_renderer.measure_text_medium(&ctrl.value_text, vfpx);
                let badge_w = vw + 16.0 * scale;
                let badge_h = 22.0 * scale;
                let bx = rx + rw - badge_w - 8.0 * scale;
                let by = ry + (rh - badge_h) * 0.5;
                fill_round_rect(
                    pixmap,
                    bx,
                    by,
                    badge_w,
                    badge_h,
                    badge_h * 0.5,
                    scale_alpha(pal.secondary_container, alpha),
                );
                text_renderer.draw_text_medium_mut(
                    pixmap,
                    bx + 8.0 * scale,
                    by + (badge_h - vh) * 0.5,
                    &ctrl.value_text,
                    vfpx,
                    scale_alpha(pal.on_secondary_container, alpha),
                );
            }
            ControlVisual::Slider { kind, ratio, card } => {
                let (tr, br) = card.radii();
                fill_asymmetric_round_rect(
                    pixmap,
                    rx,
                    ry,
                    rw,
                    rh,
                    tr * scale,
                    br * scale,
                    scale_alpha(pal.surface_container_high(), alpha),
                );

                let fpx = base_font * scale;
                text_renderer.draw_text_mut(
                    pixmap,
                    rx + 12.0 * scale,
                    ry + 5.5 * scale,
                    ctrl.label,
                    fpx,
                    scale_alpha(pal.on_surface, alpha),
                );
                let vfpx = (base_font - 0.5).max(11.0) * scale;
                let (vw, _) = text_renderer.measure_text_medium(&ctrl.value_text, vfpx);
                text_renderer.draw_text_medium_mut(
                    pixmap,
                    rx + rw - vw - 12.0 * scale,
                    ry + 5.5 * scale,
                    &ctrl.value_text,
                    vfpx,
                    scale_alpha(pal.primary, alpha),
                );

                // Authentic M3 Expressive thick slider track with gap + vertical handle pill.
                if let Some(tr_rect) = ctrl.slider_track {
                    let dragging = active_slider == Some(kind);
                    let tx = tr_rect.x * scale;
                    let ty = tr_rect.y * scale + dy;
                    let tw = tr_rect.w * scale;
                    let th = tr_rect.h * scale;
                    let handle_x = tx + tw * ratio.clamp(0.0, 1.0);
                    let handle_w = if dragging { 3.2 * scale } else { 4.2 * scale };
                    let handle_h = if dragging { 22.0 * scale } else { 19.0 * scale };
                    let gap = 4.0 * scale;

                    let left_w = (handle_x - gap - tx).max(0.0);
                    if left_w > 2.0 * scale {
                        fill_round_rect(
                            pixmap,
                            tx,
                            ty,
                            left_w,
                            th,
                            th * 0.5,
                            scale_alpha(pal.primary, alpha),
                        );
                    }
                    let right_x = handle_x + gap;
                    let right_w = (tx + tw - right_x).max(0.0);
                    if right_w > 2.0 * scale {
                        fill_round_rect(
                            pixmap,
                            right_x,
                            ty,
                            right_w,
                            th,
                            th * 0.5,
                            scale_alpha(pal.surface_container_highest(), alpha),
                        );
                        // M3E end stop dot.
                        if right_w > 10.0 * scale
                            && let Some(dot) = build_ellipse_path(
                                tx + tw - 7.0 * scale,
                                ty + (th - 3.6 * scale) * 0.5,
                                3.6 * scale,
                                3.6 * scale,
                            )
                        {
                            let mut paint = Paint {
                                anti_alias: true,
                                ..Paint::default()
                            };
                            let dc = scale_alpha(pal.primary, alpha);
                            paint.set_color_rgba8(dc.0, dc.1, dc.2, dc.3);
                            pixmap.fill_path(
                                &dot,
                                &paint,
                                tiny_skia::FillRule::Winding,
                                Transform::identity(),
                                None,
                            );
                        }
                    }

                    fill_round_rect(
                        pixmap,
                        handle_x - handle_w * 0.5,
                        ty + (th - handle_h) * 0.5,
                        handle_w,
                        handle_h,
                        handle_w * 0.5,
                        scale_alpha(pal.primary, alpha),
                    );
                }
            }
            ControlVisual::TextInput(_) => {
                fill_round_rect(
                    pixmap,
                    rx,
                    ry,
                    rw,
                    rh,
                    10.0 * scale,
                    scale_alpha(pal.surface_container_lowest(), alpha),
                );
                if ctrl.focused {
                    stroke_round_rect(
                        pixmap,
                        rx,
                        ry,
                        rw,
                        rh,
                        10.0 * scale,
                        scale_alpha(pal.primary, alpha),
                        1.8 * scale.max(1.0),
                    );
                }
                let fpx = base_font * scale;
                let max_text_w = (rw - 20.0 * scale).max(20.0);
                let display = tail_truncate(&ctrl.value_text, max_text_w, fpx, text_renderer);
                let draw_str = if ctrl.focused {
                    format!("{display}|")
                } else {
                    display
                };
                let (_, th) = text_renderer.measure_text(&draw_str, fpx);
                text_renderer.draw_text_mut(
                    pixmap,
                    rx + 10.0 * scale,
                    ry + (rh - th) * 0.5,
                    &draw_str,
                    fpx,
                    scale_alpha(pal.on_surface, alpha),
                );
            }
            ControlVisual::TonalButton => {
                fill_round_rect(
                    pixmap,
                    rx,
                    ry,
                    rw,
                    rh,
                    rh * 0.5,
                    scale_alpha(pal.secondary_container, alpha),
                );
                let fpx = (base_font - 1.5).max(10.5) * scale;
                let (tw, th) = text_renderer.measure_text_medium(ctrl.label, fpx);
                text_renderer.draw_text_medium_mut(
                    pixmap,
                    rx + (rw - tw) * 0.5,
                    ry + (rh - th) * 0.5,
                    ctrl.label,
                    fpx,
                    scale_alpha(pal.on_secondary_container, alpha),
                );
            }
            ControlVisual::PrimaryButton => {
                let (bg, fg) = if ctrl.active {
                    (pal.tertiary, pal.on_tertiary)
                } else {
                    (pal.primary, pal.on_primary)
                };
                fill_round_rect(pixmap, rx, ry, rw, rh, rh * 0.5, scale_alpha(bg, alpha));
                let fpx = (base_font + 0.5) * scale;
                let (tw, th) = text_renderer.measure_text_medium(ctrl.label, fpx);
                text_renderer.draw_text_medium_mut(
                    pixmap,
                    rx + (rw - tw) * 0.5,
                    ry + (rh - th) * 0.5,
                    ctrl.label,
                    fpx,
                    scale_alpha(fg, alpha),
                );
            }
        }
    }
}

/// Draws a classic Material You 3-segment circular swatch previewing primary/secondary/tertiary.
#[allow(clippy::too_many_arguments)]
fn draw_three_tone_swatch(
    pixmap: &mut PixmapMut<'_>,
    cx: f32,
    cy: f32,
    r: f32,
    top: (u8, u8, u8, u8),
    bottom_left: (u8, u8, u8, u8),
    bottom_right: (u8, u8, u8, u8),
    alpha: f32,
) {
    let mut fill_sector = |start_deg: f32, end_deg: f32, col: (u8, u8, u8, u8)| {
        let mut pb = PathBuilder::new();
        pb.move_to(cx, cy);
        let steps = 12;
        for i in 0..=steps {
            let deg = start_deg + (end_deg - start_deg) * (i as f32 / steps as f32);
            let (s, c) = deg.to_radians().sin_cos();
            pb.line_to(cx + c * r, cy + s * r);
        }
        pb.close();
        if let Some(path) = pb.finish() {
            let mut paint = Paint {
                anti_alias: true,
                ..Paint::default()
            };
            let sc = scale_alpha(col, alpha);
            paint.set_color_rgba8(sc.0, sc.1, sc.2, sc.3);
            pixmap.fill_path(
                &path,
                &paint,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    };
    fill_sector(180.0, 360.0, top);
    fill_sector(90.0, 180.0, bottom_left);
    fill_sector(0.0, 90.0, bottom_right);
}

fn draw_checkmark(
    pixmap: &mut PixmapMut<'_>,
    cx: f32,
    cy: f32,
    size: f32,
    rgba: (u8, u8, u8, u8),
    width: f32,
) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - size * 0.9, cy + size * 0.05);
    pb.line_to(cx - size * 0.2, cy + size * 0.75);
    pb.line_to(cx + size * 0.95, cy - size * 0.65);
    if let Some(path) = pb.finish() {
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color_rgba8(rgba.0, rgba.1, rgba.2, rgba.3);
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

/// Keeps the rightmost characters fitting `max_width` so typed suffixes remain visible.
fn tail_truncate(text: &str, max_width: f32, font_px: f32, renderer: &TextRenderer) -> String {
    renderer.tail_truncate_fit(text, font_px, max_width)
}
