//! Pure geometry layout calculation for the clipboard history picker.

use super::controller::ClipFilter;
use crate::toolbar::UiRect;
use wayloop_core::ClipEntryMeta;

/// Logical hit-test rectangles for one rendered history row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipRowLayout {
    /// Entry identifier.
    pub entry_id: u64,
    /// Index into `ClipPickerController::entries` for O(1) lookup during rendering.
    pub entry_index: usize,
    /// Full row bounding box.
    pub row_rect: UiRect,
    /// Thumbnail slot for image entries.
    pub thumb_rect: UiRect,
    /// Pin/unpin icon button box.
    pub pin_btn_rect: UiRect,
    /// Delete icon button box.
    pub delete_btn_rect: UiRect,
}

/// Complete logical layout snapshot of the centered clipboard picker card.
#[derive(Debug, Clone)]
pub struct ClipPickerLayout {
    /// Centered card bounds.
    pub card_rect: UiRect,
    /// Search input bounds.
    pub search_rect: UiRect,
    /// Top-right close icon button bounds.
    pub close_btn_rect: UiRect,
    /// Category filter chip bounds.
    pub filter_rects: [(ClipFilter, UiRect); 4],
    /// Scrollable list viewport bounds.
    pub list_rect: UiRect,
    /// Visible rows inside `list_rect`.
    pub visible_rows: Vec<ClipRowLayout>,
    /// Maximum number of rows fitting inside `list_rect`.
    pub max_visible_rows: usize,
    /// Clickable RAM/Disk storage badge bounds.
    pub storage_badge_rect: UiRect,
    /// Clear button bounds.
    pub clear_btn_rect: UiRect,
    /// Footer keyboard hints rect.
    pub hints_rect: UiRect,
    /// UI scale derived from configured font size.
    pub ui_scale: f32,
    /// Base logical font size.
    pub base_font_px: f32,
}

/// Computes the compact layer-shell surface size wrapping the clipboard picker card and slide margin.
pub fn compute_clip_picker_surface_size(font_size: u32) -> (u32, u32) {
    let base_font_px = font_size.clamp(11, 18) as f32;
    let ui_scale = (base_font_px / 13.0).clamp(0.9, 1.35);
    let card_w = (620.0 * ui_scale).round() as u32;
    let card_h = (560.0 * ui_scale).round() as u32;
    // Reserve 16px horizontal and 24px vertical margin matching compute_clip_picker_layout
    // (`sw - 32`, `sh - 48`) plus room for the 20px slide animation.
    (card_w + 32, card_h + 48)
}

/// Computes the responsive, non-overlapping layout for `screen_logical`.
pub fn compute_clip_picker_layout(
    screen_logical: (u32, u32),
    font_size: u32,
    entries: &[ClipEntryMeta],
    filtered_indices: &[usize],
    scroll_offset: usize,
) -> ClipPickerLayout {
    let base_font_px = font_size.clamp(11, 18) as f32;
    let ui_scale = (base_font_px / 13.0).clamp(0.9, 1.35);

    let sw = screen_logical.0.max(320) as f32;
    let sh = screen_logical.1.max(240) as f32;
    let card_w = (sw - 32.0).min((620.0 * ui_scale).round()).max(288.0);
    let card_h = (sh - 48.0).min((560.0 * ui_scale).round()).max(220.0);
    let card_x = ((sw - card_w) * 0.5).round();
    let card_y = ((sh - card_h) * 0.5).round();
    let card_rect = UiRect {
        x: card_x,
        y: card_y,
        w: card_w,
        h: card_h,
    };

    let pad = (16.0 * ui_scale).round();
    let inner_x = card_x + pad;
    let inner_w = card_w - pad * 2.0;

    // Header: Search bar + Close button
    let search_h = (40.0 * ui_scale).round();
    let close_sz = (36.0 * ui_scale).round();
    let search_rect = UiRect {
        x: inner_x,
        y: card_y + pad,
        w: (inner_w - close_sz - 8.0).max(100.0),
        h: search_h,
    };
    let close_btn_rect = UiRect {
        x: inner_x + inner_w - close_sz,
        y: card_y + pad + (search_h - close_sz) * 0.5,
        w: close_sz,
        h: close_sz,
    };

    // Filter chips
    let filter_y = search_rect.y + search_rect.h + 10.0;
    let filter_h = (28.0 * ui_scale).round();
    let f_gap = 6.0;
    let f_w = (inner_w - f_gap * 3.0) / 4.0;
    let filter_rects = [
        (
            ClipFilter::All,
            UiRect {
                x: inner_x,
                y: filter_y,
                w: f_w,
                h: filter_h,
            },
        ),
        (
            ClipFilter::Text,
            UiRect {
                x: inner_x + (f_w + f_gap),
                y: filter_y,
                w: f_w,
                h: filter_h,
            },
        ),
        (
            ClipFilter::Images,
            UiRect {
                x: inner_x + (f_w + f_gap) * 2.0,
                y: filter_y,
                w: f_w,
                h: filter_h,
            },
        ),
        (
            ClipFilter::Pinned,
            UiRect {
                x: inner_x + (f_w + f_gap) * 3.0,
                y: filter_y,
                w: f_w,
                h: filter_h,
            },
        ),
    ];

    // Footer reserved height
    let footer_btn_h = (28.0 * ui_scale).round();
    let hints_h = (18.0 * ui_scale).round();
    let footer_total_h = footer_btn_h + 6.0 + hints_h + pad;
    let list_y = filter_y + filter_h + 10.0;
    let list_h = (card_y + card_h - footer_total_h - list_y).max(60.0);
    let list_rect = UiRect {
        x: inner_x,
        y: list_y,
        w: inner_w,
        h: list_h,
    };

    let row_h = (56.0 * ui_scale).round();
    let row_gap = 6.0;
    let row_step = row_h + row_gap;
    let max_visible_rows = ((list_h + row_gap) / row_step).floor().max(1.0) as usize;
    let btn_sz = (28.0 * ui_scale).round();

    let mut visible_rows = Vec::new();
    for (slot, &raw_idx) in filtered_indices
        .iter()
        .skip(scroll_offset)
        .take(max_visible_rows)
        .enumerate()
    {
        let Some(entry) = entries.get(raw_idx) else {
            continue;
        };
        let ry = list_y + slot as f32 * row_step;
        let row_rect = UiRect {
            x: inner_x,
            y: ry,
            w: inner_w,
            h: row_h,
        };
        let thumb_sz = (row_h - 12.0).max(24.0);
        let thumb_rect = UiRect {
            x: inner_x + 8.0,
            y: ry + 6.0,
            w: thumb_sz,
            h: thumb_sz,
        };
        let delete_btn_rect = UiRect {
            x: inner_x + inner_w - btn_sz - 8.0,
            y: ry + (row_h - btn_sz) * 0.5,
            w: btn_sz,
            h: btn_sz,
        };
        let pin_btn_rect = UiRect {
            x: delete_btn_rect.x - btn_sz - 4.0,
            y: delete_btn_rect.y,
            w: btn_sz,
            h: btn_sz,
        };
        visible_rows.push(ClipRowLayout {
            entry_id: entry.id,
            entry_index: raw_idx,
            row_rect,
            thumb_rect,
            pin_btn_rect,
            delete_btn_rect,
        });
    }

    let footer_y = list_y + list_h + 8.0;
    let clear_w = (122.0 * ui_scale).round().min(inner_w * 0.36);
    let badge_w = (76.0 * ui_scale).round().min(inner_w * 0.24);
    let clear_btn_rect = UiRect {
        x: inner_x + inner_w - clear_w,
        y: footer_y,
        w: clear_w,
        h: footer_btn_h,
    };
    let storage_badge_rect = UiRect {
        x: clear_btn_rect.x - badge_w - 8.0,
        y: footer_y,
        w: badge_w,
        h: footer_btn_h,
    };
    let hints_rect = UiRect {
        x: inner_x,
        y: footer_y + footer_btn_h + 6.0,
        w: inner_w,
        h: hints_h,
    };

    ClipPickerLayout {
        card_rect,
        search_rect,
        close_btn_rect,
        filter_rects,
        list_rect,
        visible_rows,
        max_visible_rows,
        storage_badge_rect,
        clear_btn_rect,
        hints_rect,
        ui_scale,
        base_font_px,
    }
}
