//! Rendering for the floating toolbar capsule, companion FAB pill, and hover tooltips.

use super::icons::draw_icon;
use super::types::*;
use crate::motion::UiMotionState;
use crate::primitives::{fill_round_rect, scale_alpha};
use crate::text::TextRenderer;
use tiny_skia::{Paint, Pixmap, PixmapMut, Rect, Transform};
use wayloop_core::{CaptureAction, CaptureMode};

/// Draws the Material 3 Expressive Floating Toolbar and detached Companion FAB Pill.
#[allow(clippy::too_many_arguments)]
pub fn draw_toolbar_capsule(
    pixmap: &mut Pixmap,
    layout: &ToolbarLayout,
    active_mode: CaptureMode,
    active_action: CaptureAction,
    hovered: Option<ToolbarButtonKind>,
    settings_open: bool,
    show_labels: bool,
    theme: ToolbarTheme,
    motion: &UiMotionState,
    scale: f32,
    text_renderer: &TextRenderer,
) {
    draw_toolbar_capsule_mut(
        &mut pixmap.as_mut(),
        layout,
        active_mode,
        active_action,
        hovered,
        settings_open,
        show_labels,
        theme,
        motion,
        scale,
        text_renderer,
    );
}

/// Draws the Material 3 Expressive Floating Toolbar directly into a borrowed [`PixmapMut`].
#[allow(clippy::too_many_arguments)]
pub fn draw_toolbar_capsule_mut(
    pixmap: &mut PixmapMut<'_>,
    layout: &ToolbarLayout,
    active_mode: CaptureMode,
    active_action: CaptureAction,
    hovered: Option<ToolbarButtonKind>,
    settings_open: bool,
    show_labels: bool,
    theme: ToolbarTheme,
    motion: &UiMotionState,
    scale: f32,
    text_renderer: &TextRenderer,
) {
    let pal = theme.palette;
    let enter = motion.capsule_enter.value;
    if !motion.is_capsule_visible() || enter <= 0.005 {
        return;
    }
    let enter_alpha = 1.0f32;
    let dy = layout.capsule_slide_offset_px(enter, scale);

    // 1. Main Floating Toolbar Pill (tonal elevation, no hard wireframe border).
    let cap = layout.capsule_rect;
    let cr = cap.h * scale * 0.5;
    fill_round_rect(
        pixmap,
        cap.x * scale,
        cap.y * scale + dy + 3.0 * scale,
        cap.w * scale,
        cap.h * scale,
        cr,
        scale_alpha((0, 0, 0, if pal.is_light { 34 } else { 96 }), enter_alpha),
    );
    fill_round_rect(
        pixmap,
        cap.x * scale,
        cap.y * scale + dy,
        cap.w * scale,
        cap.h * scale,
        cr,
        scale_alpha(pal.surface_container(), enter_alpha),
    );

    // 2. Detached Companion FAB Pill (`⚙` + `✕`).
    let comp = layout.companion_rect;
    let comp_r = comp.h * scale * 0.5;
    fill_round_rect(
        pixmap,
        comp.x * scale,
        comp.y * scale + dy + 3.0 * scale,
        comp.w * scale,
        comp.h * scale,
        comp_r,
        scale_alpha((0, 0, 0, if pal.is_light { 34 } else { 96 }), enter_alpha),
    );
    fill_round_rect(
        pixmap,
        comp.x * scale,
        comp.y * scale + dy,
        comp.w * scale,
        comp.h * scale,
        comp_r,
        scale_alpha(pal.surface_container_high(), enter_alpha),
    );

    // Subtle M3 hairline divider between modes and actions.
    let mut sep_paint = Paint {
        anti_alias: false,
        ..Paint::default()
    };
    let sep_col = scale_alpha(pal.outline_variant(), enter_alpha * 0.65);
    sep_paint.set_color_rgba8(sep_col.0, sep_col.1, sep_col.2, sep_col.3);
    let sy0 = (cap.y + CAPSULE_PAD + 8.0) * scale + dy;
    let sy1 = (cap.y + cap.h - CAPSULE_PAD - 8.0) * scale + dy;
    for &sep_x in &layout.separators_x {
        if let Some(rect) =
            Rect::from_xywh(sep_x * scale, sy0, scale.max(1.0), (sy1 - sy0).max(1.0))
        {
            pixmap.fill_rect(rect, &sep_paint, Transform::identity(), None);
        }
    }

    // 3. Spring-gliding active Mode pill (vibrant M3 Expressive `primary`).
    let btn_y_px = (cap.y + CAPSULE_PAD) * scale + dy;
    let btn_h_px = BTN_HEIGHT * scale;
    if motion.mode_pill_w.value > 1.0 {
        fill_round_rect(
            pixmap,
            motion.mode_pill_x.value * scale,
            btn_y_px,
            motion.mode_pill_w.value * scale,
            btn_h_px,
            btn_h_px * 0.5,
            scale_alpha(pal.primary, enter_alpha),
        );
    }

    // 4. Spring-gliding active Action pill (`secondary_container`).
    if motion.action_pill_w.value > 1.0 {
        fill_round_rect(
            pixmap,
            motion.action_pill_x.value * scale,
            btn_y_px,
            motion.action_pill_w.value * scale,
            btn_h_px,
            btn_h_px * 0.5,
            scale_alpha(pal.secondary_container, enter_alpha),
        );
    }

    // 5. Button icons, hover pills, and morphing Settings squircle.
    for btn in &layout.buttons {
        let is_mode_active = matches!(btn.kind, ToolbarButtonKind::Mode(m) if m == active_mode);
        let is_action_active =
            matches!(btn.kind, ToolbarButtonKind::Action(a) if a == active_action);
        let is_hovered = hovered == Some(btn.kind);

        let bx = btn.rect.x * scale;
        let by = btn.rect.y * scale + dy;
        let bw = btn.rect.w * scale;
        let bh = btn.rect.h * scale;

        if btn.kind == ToolbarButtonKind::Settings {
            let morph = motion.settings_fab_morph.value.clamp(0.0, 1.0);
            if morph > 0.02 || settings_open {
                let rad = (bh * 0.5) + (10.0 * scale - bh * 0.5) * morph;
                fill_round_rect(
                    pixmap,
                    bx,
                    by,
                    bw,
                    bh,
                    rad.max(4.0 * scale),
                    scale_alpha(pal.primary_container, enter_alpha * morph.max(0.15)),
                );
            } else if is_hovered {
                fill_round_rect(
                    pixmap,
                    bx,
                    by,
                    bw,
                    bh,
                    bh * 0.5,
                    scale_alpha(pal.surface_container_highest(), enter_alpha),
                );
            }
        } else if !is_mode_active && !is_action_active && is_hovered {
            let hover_bg = if btn.kind == ToolbarButtonKind::Close {
                (pal.error.0, pal.error.1, pal.error.2, 62)
            } else {
                pal.surface_container_highest()
            };
            fill_round_rect(
                pixmap,
                bx,
                by,
                bw,
                bh,
                bh * 0.5,
                scale_alpha(hover_bg, enter_alpha),
            );
        }

        let icon_color = if is_mode_active {
            pal.on_primary
        } else if is_action_active {
            pal.on_secondary_container
        } else if btn.kind == ToolbarButtonKind::Settings && settings_open {
            pal.on_primary_container
        } else if is_hovered && btn.kind == ToolbarButtonKind::Close {
            pal.error
        } else if is_hovered {
            pal.on_surface
        } else {
            pal.on_surface_variant
        };
        let icon_color = scale_alpha(icon_color, enter_alpha);

        let icon_size = 16.0 * scale;
        if show_labels && !btn.short_label.is_empty() {
            draw_icon(
                pixmap,
                btn.kind,
                bx + 16.0 * scale,
                by + bh * 0.5,
                icon_size,
                icon_color,
                scale,
            );
            let font_px = 12.0 * scale;
            let (_, th) = text_renderer.measure_text(btn.short_label, font_px);
            text_renderer.draw_text_mut(
                pixmap,
                bx + 30.0 * scale,
                by + (bh - th) * 0.5,
                btn.short_label,
                font_px,
                icon_color,
            );
        } else {
            draw_icon(
                pixmap,
                btn.kind,
                bx + bw * 0.5,
                by + bh * 0.5,
                icon_size,
                icon_color,
                scale,
            );
        }
    }
}

/// Draws a spring-faded localized hover tooltip pill centered under (or above) the hovered button.
#[allow(clippy::too_many_arguments)]
pub fn draw_tooltip(
    pixmap: &mut Pixmap,
    button: &ToolbarButton,
    combined_rect: UiRect,
    screen_bounds: (u32, u32),
    theme: ToolbarTheme,
    alpha: f32,
    scale: f32,
    text_renderer: &TextRenderer,
) {
    draw_tooltip_mut(
        &mut pixmap.as_mut(),
        button,
        combined_rect,
        screen_bounds,
        theme,
        alpha,
        scale,
        text_renderer,
    );
}

/// Draws a spring-faded localized hover tooltip pill directly into a borrowed [`PixmapMut`].
#[allow(clippy::too_many_arguments)]
pub fn draw_tooltip_mut(
    pixmap: &mut PixmapMut<'_>,
    button: &ToolbarButton,
    combined_rect: UiRect,
    screen_bounds: (u32, u32),
    theme: ToolbarTheme,
    alpha: f32,
    scale: f32,
    text_renderer: &TextRenderer,
) {
    let a = alpha.clamp(0.0, 1.0);
    if !text_renderer.is_loaded() || button.tooltip.is_empty() || a < 0.02 {
        return;
    }
    let pal = theme.palette;
    let font_px = 13.5 * scale;
    let (tw, th) = text_renderer.measure_text_medium(button.tooltip, font_px);
    let pad_x = 13.0 * scale;
    let pad_y = 7.0 * scale;
    let pill_w = tw + pad_x * 2.0;
    let pill_h = th + pad_y * 2.0;

    let screen_w = screen_bounds.0.max(1) as f32 * scale;
    let screen_h = screen_bounds.1.max(1) as f32 * scale;
    let btn_cx = (button.rect.x + button.rect.w * 0.5) * scale;
    let pill_x =
        (btn_cx - pill_w * 0.5).clamp(6.0 * scale, (screen_w - pill_w - 6.0 * scale).max(0.0));

    let slide = (1.0 - a) * 4.0 * scale;
    let below_y = (combined_rect.y + combined_rect.h + 8.0) * scale;
    let pill_y = if below_y + pill_h + 6.0 * scale <= screen_h {
        below_y - slide
    } else {
        ((combined_rect.y - 8.0) * scale - pill_h + slide).max(6.0 * scale)
    };

    fill_round_rect(
        pixmap,
        pill_x,
        pill_y,
        pill_w,
        pill_h,
        pill_h * 0.5,
        scale_alpha(pal.surface_container_highest(), a),
    );
    text_renderer.draw_text_medium_mut(
        pixmap,
        pill_x + pad_x,
        pill_y + pad_y,
        button.tooltip,
        font_px,
        scale_alpha(pal.on_surface, a),
    );
}
