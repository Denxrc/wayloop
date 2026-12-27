//! CPU rendering for the clipboard history picker using shared overlay primitives.

use super::controller::{ClipPickerController, format_byte_size, format_relative_time};
use super::layout::ClipPickerLayout;
use crate::primitives::scale_alpha;
use crate::text::TextRenderer;
use crate::toolbar::UiRect;
use tiny_skia::{
    Color, FillRule, FilterQuality, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapMut,
    PixmapPaint, Stroke, Transform,
};
use wayloop_core::{ClipEntryKind, MaterialPalette, Messages};

fn fill_round_rect(pixmap: &mut PixmapMut<'_>, rect: UiRect, radius: f32, rgba: (u8, u8, u8, u8)) {
    if rect.w <= 0.0 || rect.h <= 0.0 || rgba.3 == 0 {
        return;
    }
    crate::primitives::fill_round_rect(pixmap, rect.x, rect.y, rect.w, rect.h, radius, rgba);
}

fn stroke_round_rect(
    pixmap: &mut PixmapMut<'_>,
    rect: UiRect,
    radius: f32,
    width: f32,
    rgba: (u8, u8, u8, u8),
) {
    if rect.w <= 0.0 || rect.h <= 0.0 || width <= 0.0 || rgba.3 == 0 {
        return;
    }
    crate::primitives::stroke_round_rect(
        pixmap, rect.x, rect.y, rect.w, rect.h, radius, rgba, width,
    );
}

fn opaque(c: (u8, u8, u8, u8)) -> (u8, u8, u8, u8) {
    (c.0, c.1, c.2, 0xFF)
}

fn scaled_rect(r: UiRect, dy: f32, scale: f32) -> UiRect {
    UiRect {
        x: r.x * scale,
        y: (r.y + dy) * scale,
        w: r.w * scale,
        h: r.h * scale,
    }
}

fn draw_pin_icon(
    pixmap: &mut PixmapMut<'_>,
    rect: UiRect,
    dy: f32,
    scale: f32,
    rgba: (u8, u8, u8, u8),
    filled: bool,
) {
    let cx = (rect.x + rect.w * 0.5) * scale;
    let cy = (rect.y + dy + rect.h * 0.5) * scale;
    let r = 5.0 * scale;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - r * 0.65, cy - r * 0.8);
    pb.line_to(cx + r * 0.65, cy - r * 0.8);
    pb.line_to(cx + r * 0.35, cy + r * 0.05);
    pb.line_to(cx + r * 0.8, cy + r * 0.25);
    pb.line_to(cx - r * 0.8, cy + r * 0.25);
    pb.line_to(cx - r * 0.35, cy + r * 0.05);
    pb.close();

    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(rgba.0, rgba.1, rgba.2, rgba.3));
    paint.anti_alias = true;
    let stroke = Stroke {
        width: (1.5 * scale).max(1.0),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    if let Some(path) = pb.finish() {
        if filled {
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        } else {
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }
    let mut stem = PathBuilder::new();
    stem.move_to(cx, cy + r * 0.25);
    stem.line_to(cx, cy + r * 1.1);
    if let Some(path) = stem.finish() {
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_close_icon(
    pixmap: &mut PixmapMut<'_>,
    rect: UiRect,
    dy: f32,
    scale: f32,
    rgba: (u8, u8, u8, u8),
) {
    let cx = (rect.x + rect.w * 0.5) * scale;
    let cy = (rect.y + dy + rect.h * 0.5) * scale;
    let d = 4.8 * scale;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - d, cy - d);
    pb.line_to(cx + d, cy + d);
    pb.move_to(cx + d, cy - d);
    pb.line_to(cx - d, cy + d);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(rgba.0, rgba.1, rgba.2, rgba.3));
        paint.anti_alias = true;
        let stroke = Stroke {
            width: (1.7 * scale).max(1.0),
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn truncate_text(text_renderer: &TextRenderer, text: &str, font_px: f32, max_w: f32) -> String {
    text_renderer.truncate_text_fit(text, font_px, max_w, false)
}

/// Renders the clipboard picker frame directly into `pixmap`.
#[allow(clippy::too_many_arguments)]
pub fn render_clip_picker(
    pixmap: &mut Pixmap,
    layout: &ClipPickerLayout,
    ctrl: &ClipPickerController,
    palette: MaterialPalette,
    msgs: &Messages,
    text_renderer: &TextRenderer,
    scale: f32,
    now_unix: u64,
) {
    render_clip_picker_mut(
        &mut pixmap.as_mut(),
        layout,
        ctrl,
        palette,
        msgs,
        text_renderer,
        scale,
        now_unix,
    );
}

/// Renders the clipboard picker frame directly into a borrowed [`PixmapMut`].
#[allow(clippy::too_many_arguments)]
pub fn render_clip_picker_mut(
    pixmap: &mut PixmapMut<'_>,
    layout: &ClipPickerLayout,
    ctrl: &ClipPickerController,
    palette: MaterialPalette,
    msgs: &Messages,
    text_renderer: &TextRenderer,
    scale: f32,
    now_unix: u64,
) {
    let filtered = ctrl.filtered_indices();
    render_clip_picker_with_filtered(
        pixmap,
        layout,
        ctrl,
        &filtered,
        palette,
        msgs,
        text_renderer,
        scale,
        now_unix,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_clip_picker_with_filtered(
    pixmap: &mut PixmapMut<'_>,
    layout: &ClipPickerLayout,
    ctrl: &ClipPickerController,
    filtered: &[usize],
    palette: MaterialPalette,
    msgs: &Messages,
    text_renderer: &TextRenderer,
    scale: f32,
    now_unix: u64,
) {
    pixmap.fill(Color::TRANSPARENT);
    let progress = ctrl.open_progress.value;
    let alpha = progress.clamp(0.0, 1.0);
    let dy = (1.0 - progress) * 20.0;

    // Card container with crisp hairline border (no full-screen scrim or hard drop shadow).
    let card_r = 24.0 * layout.ui_scale * scale;
    let card_s = scaled_rect(layout.card_rect, dy, scale);
    fill_round_rect(
        pixmap,
        card_s,
        card_r,
        scale_alpha(opaque(palette.surface_container()), alpha),
    );
    let border_w = 1.0 * scale;
    let border_inset = border_w * 0.5;
    let border_rect = UiRect {
        x: card_s.x + border_inset,
        y: card_s.y + border_inset,
        w: (card_s.w - border_w).max(0.0),
        h: (card_s.h - border_w).max(0.0),
    };
    stroke_round_rect(
        pixmap,
        border_rect,
        (card_r - border_inset).max(0.0),
        border_w,
        scale_alpha(palette.outline_variant(), alpha * 0.7),
    );

    // Search bar.
    let search_s = scaled_rect(layout.search_rect, dy, scale);
    fill_round_rect(
        pixmap,
        search_s,
        search_s.h * 0.5,
        scale_alpha(opaque(palette.surface_container_high()), alpha),
    );
    let font_px = layout.base_font_px * scale;
    let small_px = (layout.base_font_px - 1.5).max(10.0) * scale;
    let query_text = if ctrl.query.is_empty() {
        msgs.clip_search_placeholder
    } else {
        ctrl.query.as_str()
    };
    let query_color = if ctrl.query.is_empty() {
        scale_alpha(palette.on_surface_variant, alpha)
    } else {
        scale_alpha(palette.on_surface, alpha)
    };
    let clipped_query = truncate_text(
        text_renderer,
        query_text,
        font_px,
        search_s.w - 32.0 * scale,
    );
    let (_, qh) = text_renderer.measure_text(&clipped_query, font_px);
    text_renderer.draw_text_mut(
        pixmap,
        search_s.x + 16.0 * scale,
        search_s.y + (search_s.h - qh) * 0.5,
        &clipped_query,
        font_px,
        query_color,
    );

    // Close button.
    let close_s = scaled_rect(layout.close_btn_rect, dy, scale);
    fill_round_rect(
        pixmap,
        close_s,
        close_s.h * 0.5,
        scale_alpha(opaque(palette.surface_container_high()), alpha),
    );
    draw_close_icon(
        pixmap,
        layout.close_btn_rect,
        dy,
        scale,
        scale_alpha(palette.on_surface, alpha),
    );

    // Filter chips.
    for (filter, rect) in layout.filter_rects {
        let active = ctrl.filter == filter;
        let rs = scaled_rect(rect, dy, scale);
        let bg = if active {
            palette.primary_container
        } else {
            opaque(palette.surface_container_high())
        };
        let fg = if active {
            palette.on_primary_container
        } else {
            palette.on_surface_variant
        };
        fill_round_rect(pixmap, rs, rs.h * 0.5, scale_alpha(bg, alpha));
        let lbl = filter.label(msgs);
        let (lw, lh) = text_renderer.measure_text_medium(lbl, small_px);
        text_renderer.draw_text_medium_mut(
            pixmap,
            rs.x + (rs.w - lw) * 0.5,
            rs.y + (rs.h - lh) * 0.5,
            lbl,
            small_px,
            scale_alpha(fg, alpha),
        );
    }

    // List rows or empty state.
    if filtered.is_empty() {
        let msg = if ctrl.entries.is_empty() {
            msgs.clip_empty_state
        } else {
            msgs.clip_no_matches
        };
        let (mw, mh) = text_renderer.measure_text(msg, font_px);
        let ls = scaled_rect(layout.list_rect, dy, scale);
        text_renderer.draw_text_mut(
            pixmap,
            ls.x + (ls.w - mw) * 0.5,
            ls.y + (ls.h - mh) * 0.5,
            msg,
            font_px,
            scale_alpha(palette.on_surface_variant, alpha),
        );
    } else {
        let selected_id = filtered
            .get(ctrl.selected_idx)
            .and_then(|&raw_idx| ctrl.entries.get(raw_idx))
            .map(|e| e.id);
        for row in &layout.visible_rows {
            let Some(entry) = ctrl.entries.iter().find(|e| e.id == row.entry_id) else {
                continue;
            };
            let is_selected = selected_id == Some(entry.id);
            let is_hovered = ctrl.hovered_entry_id == Some(entry.id);
            let rs = scaled_rect(row.row_rect, dy, scale);
            let bg = if is_selected {
                palette.secondary_container
            } else if is_hovered {
                palette.surface_container_highest()
            } else {
                opaque(palette.surface_container_high())
            };
            fill_round_rect(pixmap, rs, 14.0 * scale, scale_alpha(bg, alpha));

            let mut text_x = rs.x + 14.0 * scale;
            if entry.kind == ClipEntryKind::Image {
                let ts = scaled_rect(row.thumb_rect, dy, scale);
                fill_round_rect(
                    pixmap,
                    ts,
                    8.0 * scale,
                    scale_alpha(palette.surface_container_low(), alpha),
                );
                if let Some(Some(thumb)) = ctrl.preview_cache.get(&entry.id) {
                    let sx = ts.w / thumb.width().max(1) as f32;
                    let sy = ts.h / thumb.height().max(1) as f32;
                    let fit = sx.min(sy);
                    let dx = ts.x + (ts.w - thumb.width() as f32 * fit) * 0.5;
                    let dy_img = ts.y + (ts.h - thumb.height() as f32 * fit) * 0.5;
                    let paint = PixmapPaint {
                        opacity: alpha,
                        quality: FilterQuality::Bilinear,
                        blend_mode: tiny_skia::BlendMode::SourceOver,
                    };
                    pixmap.draw_pixmap(
                        0,
                        0,
                        thumb.as_ref(),
                        &paint,
                        Transform::from_scale(fit, fit).post_translate(dx, dy_img),
                        None,
                    );
                } else {
                    let badge = "IMG";
                    let (bw, bh) = text_renderer.measure_text_medium(badge, small_px);
                    text_renderer.draw_text_medium_mut(
                        pixmap,
                        ts.x + (ts.w - bw) * 0.5,
                        ts.y + (ts.h - bh) * 0.5,
                        badge,
                        small_px,
                        scale_alpha(palette.primary, alpha),
                    );
                }
                text_x = ts.x + ts.w + 12.0 * scale;
            }

            let right_limit = row.pin_btn_rect.x * scale - 10.0 * scale;
            let text_max_w = (right_limit - text_x).max(24.0);
            let title_fg = if is_selected {
                palette.on_secondary_container
            } else {
                palette.on_surface
            };
            let clipped_title = truncate_text(text_renderer, &entry.preview, font_px, text_max_w);
            text_renderer.draw_text_medium_mut(
                pixmap,
                text_x,
                rs.y + 10.0 * scale,
                &clipped_title,
                font_px,
                scale_alpha(title_fg, alpha),
            );

            let kind_label = match entry.kind {
                ClipEntryKind::Text => msgs.clip_kind_text,
                ClipEntryKind::Image => msgs.clip_kind_image,
            };
            let meta = format!(
                "{}{} · {} · {}",
                if entry.pinned { "★ " } else { "" },
                kind_label,
                format_byte_size(entry.byte_len),
                format_relative_time(entry.created_at_unix, now_unix, msgs)
            );
            let clipped_meta = truncate_text(text_renderer, &meta, small_px, text_max_w);
            text_renderer.draw_text_mut(
                pixmap,
                text_x,
                rs.y + rs.h - small_px - 9.0 * scale,
                &clipped_meta,
                small_px,
                scale_alpha(palette.on_surface_variant, alpha),
            );

            // Pin button (always visible if pinned, otherwise shown on selected/hovered row).
            if entry.pinned || is_selected || is_hovered {
                let pin_hover = ctrl.hovered_row_btn == Some((entry.id, false));
                let ps = scaled_rect(row.pin_btn_rect, dy, scale);
                if pin_hover || entry.pinned {
                    let bg_p = if entry.pinned {
                        palette.primary_container
                    } else {
                        palette.surface_container_highest()
                    };
                    fill_round_rect(pixmap, ps, ps.h * 0.5, scale_alpha(bg_p, alpha));
                }
                let pin_fg = if entry.pinned {
                    palette.primary
                } else {
                    palette.on_surface_variant
                };
                draw_pin_icon(
                    pixmap,
                    row.pin_btn_rect,
                    dy,
                    scale,
                    scale_alpha(pin_fg, alpha),
                    entry.pinned,
                );
            }

            // Delete button on selected/hovered row.
            if is_selected || is_hovered {
                let del_hover = ctrl.hovered_row_btn == Some((entry.id, true));
                let ds = scaled_rect(row.delete_btn_rect, dy, scale);
                if del_hover {
                    fill_round_rect(pixmap, ds, ds.h * 0.5, scale_alpha(palette.error, alpha));
                }
                let del_fg = if del_hover {
                    palette.on_error
                } else {
                    palette.on_surface_variant
                };
                draw_close_icon(
                    pixmap,
                    row.delete_btn_rect,
                    dy,
                    scale,
                    scale_alpha(del_fg, alpha),
                );
            }
        }
    }

    // Footer status summary.
    let badge_s = scaled_rect(layout.storage_badge_rect, dy, scale);
    let summary_max_w =
        (badge_s.x - (layout.card_rect.x + 16.0 * layout.ui_scale) * scale - 10.0).max(40.0);
    let summary = if let Some(ref err) = ctrl.error_banner {
        err.clone()
    } else {
        format!(
            "{} · {} / {}",
            ctrl.entries.len(),
            format_byte_size(ctrl.total_bytes),
            format_byte_size(ctrl.max_memory_bytes)
        )
    };
    let clipped_sum = truncate_text(text_renderer, &summary, small_px, summary_max_w);
    let (_, sh_txt) = text_renderer.measure_text(&clipped_sum, small_px);
    text_renderer.draw_text_mut(
        pixmap,
        (layout.card_rect.x + 16.0 * layout.ui_scale) * scale,
        badge_s.y + (badge_s.h - sh_txt) * 0.5,
        &clipped_sum,
        small_px,
        scale_alpha(
            if ctrl.error_banner.is_some() {
                palette.error
            } else {
                palette.on_surface_variant
            },
            alpha,
        ),
    );

    // RAM / Disk badge button.
    let mode_lbl = if ctrl.persist {
        msgs.clip_mode_disk
    } else {
        msgs.clip_mode_ram
    };
    let mode_bg = if ctrl.persist {
        palette.primary_container
    } else {
        opaque(palette.surface_container_high())
    };
    let mode_fg = if ctrl.persist {
        palette.on_primary_container
    } else {
        palette.on_surface_variant
    };
    fill_round_rect(
        pixmap,
        badge_s,
        badge_s.h * 0.5,
        scale_alpha(mode_bg, alpha),
    );
    let (mlw, mlh) = text_renderer.measure_text_medium(mode_lbl, small_px);
    text_renderer.draw_text_medium_mut(
        pixmap,
        badge_s.x + (badge_s.w - mlw) * 0.5,
        badge_s.y + (badge_s.h - mlh) * 0.5,
        mode_lbl,
        small_px,
        scale_alpha(mode_fg, alpha),
    );

    // Clear button (two-step confirmation turns red/error).
    let confirm = ctrl.is_clear_confirm_active();
    let clear_s = scaled_rect(layout.clear_btn_rect, dy, scale);
    let clear_bg = if confirm {
        palette.error
    } else {
        opaque(palette.surface_container_high())
    };
    let clear_fg = if confirm {
        palette.on_error
    } else {
        palette.on_surface
    };
    fill_round_rect(
        pixmap,
        clear_s,
        clear_s.h * 0.5,
        scale_alpha(clear_bg, alpha),
    );
    let clear_lbl = if confirm {
        msgs.clip_clear_confirm
    } else {
        msgs.clip_clear_btn
    };
    let clipped_clear = truncate_text(text_renderer, clear_lbl, small_px, clear_s.w - 10.0 * scale);
    let (cw, ch) = text_renderer.measure_text_medium(&clipped_clear, small_px);
    text_renderer.draw_text_medium_mut(
        pixmap,
        clear_s.x + (clear_s.w - cw) * 0.5,
        clear_s.y + (clear_s.h - ch) * 0.5,
        &clipped_clear,
        small_px,
        scale_alpha(clear_fg, alpha),
    );

    // Bottom keyboard hints.
    let hints_s = scaled_rect(layout.hints_rect, dy, scale);
    let hints_px = (layout.base_font_px - 2.2).max(9.5) * scale;
    let clipped_hints = truncate_text(text_renderer, msgs.clip_hints, hints_px, hints_s.w);
    let (hw, hh) = text_renderer.measure_text(&clipped_hints, hints_px);
    text_renderer.draw_text_mut(
        pixmap,
        hints_s.x + (hints_s.w - hw) * 0.5,
        hints_s.y + (hints_s.h - hh) * 0.5,
        &clipped_hints,
        hints_px,
        scale_alpha(palette.on_surface_variant, alpha),
    );
}
