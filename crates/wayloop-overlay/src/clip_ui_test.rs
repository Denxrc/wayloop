//! Unit tests for `wayloop_overlay::clip_ui`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::text::TextRenderer;
use std::sync::Mutex;
use std::time::Instant;
use tiny_skia::Pixmap;
use wayloop_core::{ClipEntryKind, ClipEntryMeta, MaterialPalette, MotionScheme, get_messages};

#[derive(Debug, Default)]
struct MockClipIpcClient {
    entries: Mutex<Vec<ClipEntryMeta>>,
    selected: Mutex<Vec<u64>>,
    cleared: Mutex<Vec<bool>>,
    preview_calls: Mutex<usize>,
}

impl MockClipIpcClient {
    fn seeded(entries: Vec<ClipEntryMeta>) -> Self {
        Self {
            entries: Mutex::new(entries),
            ..Default::default()
        }
    }
}

impl ClipIpcClient for MockClipIpcClient {
    fn list_entries(&self) -> Result<ClipListData, String> {
        let entries = self.entries.lock().expect("entries").clone();
        let total_bytes = entries.iter().map(|e| e.byte_len).sum();
        Ok(ClipListData {
            entries,
            total_bytes,
            max_memory_bytes: 64 * 1024 * 1024,
            persist: false,
            enabled: true,
        })
    }

    fn fetch_preview(&self, _id: u64, _max_dim: u32) -> Result<Vec<u8>, String> {
        *self.preview_calls.lock().expect("preview calls") += 1;
        Err("no preview".to_string())
    }

    fn select_entry(&self, id: u64) -> Result<(), String> {
        let exists = self
            .entries
            .lock()
            .expect("entries")
            .iter()
            .any(|e| e.id == id);
        if !exists {
            return Err("not found".to_string());
        }
        self.selected.lock().expect("selected").push(id);
        Ok(())
    }

    fn delete_entry(&self, id: u64) -> Result<(), String> {
        let mut entries = self.entries.lock().expect("entries");
        let before = entries.len();
        entries.retain(|e| e.id != id);
        if entries.len() == before {
            Err("not found".to_string())
        } else {
            Ok(())
        }
    }

    fn set_pin(&self, id: u64, pinned: bool) -> Result<(), String> {
        let mut entries = self.entries.lock().expect("entries");
        if let Some(entry) = entries.iter_mut().find(|e| e.id == id) {
            entry.pinned = pinned;
            Ok(())
        } else {
            Err("not found".to_string())
        }
    }

    fn clear_entries(&self, include_pinned: bool) -> Result<(), String> {
        self.cleared.lock().expect("cleared").push(include_pinned);
        let mut entries = self.entries.lock().expect("entries");
        if include_pinned {
            entries.clear();
        } else {
            entries.retain(|e| e.pinned);
        }
        Ok(())
    }

    fn reload_config(&self) -> Result<(), String> {
        Ok(())
    }
}

fn sample_entries() -> Vec<ClipEntryMeta> {
    vec![
        ClipEntryMeta {
            id: 1,
            kind: ClipEntryKind::Text,
            preview: "Привет мир from Wayloop".to_string(),
            byte_len: 32,
            width: None,
            height: None,
            created_at_unix: 1000,
            pinned: true,
        },
        ClipEntryMeta {
            id: 2,
            kind: ClipEntryKind::Image,
            preview: "1920x1080 PNG".to_string(),
            byte_len: 4096,
            width: Some(1920),
            height: Some(1080),
            created_at_unix: 900,
            pinned: false,
        },
        ClipEntryMeta {
            id: 3,
            kind: ClipEntryKind::Text,
            preview: "cargo clippy --workspace".to_string(),
            byte_len: 24,
            width: None,
            height: None,
            created_at_unix: 500,
            pinned: false,
        },
    ]
}

#[test]
fn test_filter_entries_by_kind_pinned_and_cyrillic_query() {
    let entries = sample_entries();

    assert_eq!(filter_entries(&entries, ClipFilter::All, ""), vec![0, 1, 2]);
    assert_eq!(filter_entries(&entries, ClipFilter::Text, ""), vec![0, 2]);
    assert_eq!(filter_entries(&entries, ClipFilter::Images, ""), vec![1]);
    assert_eq!(filter_entries(&entries, ClipFilter::Pinned, ""), vec![0]);
    assert_eq!(filter_entries(&entries, ClipFilter::All, "привет"), vec![0]);
    assert_eq!(
        filter_entries(&entries, ClipFilter::Text, "CLIPPY"),
        vec![2]
    );
    assert!(filter_entries(&entries, ClipFilter::Images, "привет").is_empty());
}

#[test]
fn test_format_relative_time_and_byte_size_bilingual() {
    let en = get_messages(ResolvedLanguage::En);
    let ru = get_messages(ResolvedLanguage::Ru);

    assert_eq!(format_byte_size(512), "512 B");
    assert_eq!(format_byte_size(2048), "2.0 KB");
    assert_eq!(format_byte_size(3 * 1024 * 1024), "3.0 MB");

    assert_eq!(format_relative_time(1000, 1020, en), "just now");
    assert_eq!(format_relative_time(1000, 1020, ru), "только что");
    assert_eq!(format_relative_time(1000, 1180, en), "3 m ago");
    assert_eq!(format_relative_time(1000, 1180, ru), "3 мин назад");
    assert_eq!(format_relative_time(1000, 8200, en), "2 h ago");
    assert_eq!(format_relative_time(1000, 8200, ru), "2 ч назад");
    assert_eq!(format_relative_time(1000, 173_800, en), "2 d ago");
    assert_eq!(format_relative_time(1000, 173_800, ru), "2 дн назад");
}

#[test]
fn test_clip_picker_layout_bounds_zero_overlap_and_smoke_render() {
    let entries = sample_entries();
    let msgs = get_messages(ResolvedLanguage::Ru);
    let text = TextRenderer::empty();
    let palette = MaterialPalette::material_blue();

    for (screen, font_size) in [((1280, 720), 13u32), ((1920, 1080), 13), ((2560, 1440), 16)] {
        let mut cfg = Config::default();
        cfg.theme.font_size = font_size;
        let mut ctrl = ClipPickerController::new(cfg);
        ctrl.open_progress.snap(1.0);
        ctrl.entries = entries.clone();
        let filtered = ctrl.filtered_indices();

        let layout = compute_clip_picker_layout(screen, font_size, &ctrl.entries, &filtered, 0);
        let c = layout.card_rect;
        assert!(c.x >= 0.0 && c.y >= 0.0);
        assert!(c.x + c.w <= screen.0 as f32);
        assert!(c.y + c.h <= screen.1 as f32);
        assert!(layout.search_rect.x + layout.search_rect.w <= layout.close_btn_rect.x + 0.5);
        assert!(
            layout.storage_badge_rect.x + layout.storage_badge_rect.w
                <= layout.clear_btn_rect.x + 0.5
        );
        assert!(layout.list_rect.y + layout.list_rect.h <= layout.clear_btn_rect.y + 0.5);

        let mut pixmap = Pixmap::new(screen.0, screen.1).expect("pixmap");
        render_clip_picker_mut(
            &mut pixmap.as_mut(),
            &layout,
            &ctrl,
            palette,
            msgs,
            &text,
            1.0,
            1200,
        );

        // Also smoke-render empty state.
        ctrl.entries.clear();
        let empty_layout = compute_clip_picker_layout(screen, font_size, &ctrl.entries, &[], 0);
        render_clip_picker_mut(
            &mut pixmap.as_mut(),
            &empty_layout,
            &ctrl,
            palette,
            msgs,
            &text,
            1.0,
            1200,
        );
    }
}

#[test]
fn test_clip_picker_controller_navigation_pin_delete_two_step_clear_and_select() {
    let ipc = MockClipIpcClient::seeded(sample_entries());
    let mut ctrl = ClipPickerController::new(Config::default());
    ctrl.refresh(&ipc);
    assert_eq!(ctrl.entries.len(), 3);
    assert_eq!(ctrl.selected_entry_id(), Some(1));

    ctrl.move_selection(2, 2);
    assert_eq!(ctrl.selected_entry_id(), Some(3));
    assert_eq!(ctrl.scroll_offset, 1);

    // Pin entry 3.
    ctrl.toggle_pin_selected(&ipc);
    assert!(ctrl.entries.iter().find(|e| e.id == 3).unwrap().pinned);

    // Preview error is cached so IPC is not spammed on subsequent frames.
    ctrl.ensure_preview_loaded(2, &ipc);
    ctrl.ensure_preview_loaded(2, &ipc);
    assert_eq!(*ipc.preview_calls.lock().unwrap(), 1);

    // Two-step clear: first click only arms confirmation.
    ctrl.trigger_clear(false, &ipc);
    assert!(ctrl.is_clear_confirm_active());
    assert!(ipc.cleared.lock().unwrap().is_empty());

    // Second click executes clear preserving pinned entries (1 and 3).
    ctrl.trigger_clear(false, &ipc);
    assert!(!ctrl.is_clear_confirm_active());
    assert_eq!(ctrl.entries.len(), 2);

    // Delete selected entry and select remaining one.
    ctrl.delete_by_id(3, &ipc);
    assert_eq!(ctrl.entries.len(), 1);
    assert!(ctrl.select_current(&ipc));
    assert_eq!(*ipc.selected.lock().unwrap(), vec![1]);
}

#[test]
fn test_clip_picker_backdrop_and_below_card_are_fully_transparent() {
    let entries = sample_entries();
    let msgs = get_messages(ResolvedLanguage::Ru);
    let text = TextRenderer::empty();
    let palette = MaterialPalette::material_blue();
    let screen = (1920u32, 1080u32);

    let mut ctrl = ClipPickerController::new(Config::default());
    ctrl.open_progress.snap(1.0);
    ctrl.entries = entries;
    let filtered = ctrl.filtered_indices();
    let layout = compute_clip_picker_layout(screen, 13, &ctrl.entries, &filtered, 0);

    let mut pixmap = Pixmap::new(screen.0, screen.1).expect("pixmap");
    render_clip_picker_mut(
        &mut pixmap.as_mut(),
        &layout,
        &ctrl,
        palette,
        msgs,
        &text,
        1.0,
        1200,
    );

    let pixel_alpha = |x: u32, y: u32| -> u8 { pixmap.pixel(x, y).expect("in bounds").alpha() };

    // Corners outside the card must stay completely transparent (no fullscreen dim scrim).
    assert_eq!(pixel_alpha(8, 8), 0);
    assert_eq!(pixel_alpha(1910, 1070), 0);

    // Area directly below the card bottom edge must stay transparent (no protruding dark shadow).
    let card_cx = (layout.card_rect.x + layout.card_rect.w * 0.5) as u32;
    let card_below = (layout.card_rect.y + layout.card_rect.h).ceil() as u32 + 4;
    assert_eq!(pixel_alpha(card_cx, card_below), 0);

    // Card interior itself must be completely opaque (alpha == 255).
    let card_cy = (layout.card_rect.y + layout.card_rect.h * 0.5) as u32;
    assert_eq!(pixel_alpha(card_cx, card_cy), 255);
}

#[test]
fn test_clip_picker_open_animation_reaches_full_opacity() {
    let entries = sample_entries();
    let msgs = get_messages(ResolvedLanguage::Ru);
    let text = TextRenderer::empty();
    let palette = MaterialPalette::material_blue();
    let screen = (1920u32, 1080u32);

    let mut cfg = Config::default();
    cfg.theme.motion = MotionScheme::Expressive;
    let mut ctrl = ClipPickerController::new(cfg);
    ctrl.entries = entries;

    let mut now = ctrl.last_tick;
    let mut still_animating = true;
    for _ in 0..120 {
        now += Duration::from_millis(16);
        let (active, _) = ctrl.tick_animation(now);
        still_animating = active;
        if !active {
            break;
        }
    }
    assert!(
        !still_animating,
        "Open animation must settle within 120 frames"
    );

    let filtered = ctrl.filtered_indices();
    let layout = compute_clip_picker_layout(screen, 13, &ctrl.entries, &filtered, 0);
    let mut pixmap = Pixmap::new(screen.0, screen.1).expect("pixmap");
    render_clip_picker_mut(
        &mut pixmap.as_mut(),
        &layout,
        &ctrl,
        palette,
        msgs,
        &text,
        1.0,
        1200,
    );

    let card_cx = (layout.card_rect.x + layout.card_rect.w * 0.5) as u32;
    let card_cy = (layout.card_rect.y + layout.card_rect.h * 0.5) as u32;
    assert_eq!(
        pixmap.pixel(card_cx, card_cy).expect("in bounds").alpha(),
        255
    );
}

#[test]
fn test_compact_clip_picker_surface_size_fits_card_and_slide_margin() {
    let entries = sample_entries();
    let msgs = get_messages(ResolvedLanguage::Ru);
    let text = TextRenderer::empty();
    let palette = MaterialPalette::material_blue();

    for font_size in 11u32..=18 {
        let surface = compute_clip_picker_surface_size(font_size);
        let mut cfg = Config::default();
        cfg.theme.font_size = font_size;
        let mut ctrl = ClipPickerController::new(cfg);
        ctrl.entries = entries.clone();
        let filtered = ctrl.filtered_indices();

        let layout = compute_clip_picker_layout(surface, font_size, &ctrl.entries, &filtered, 0);
        let c = layout.card_rect;
        assert!(c.x >= 0.0 && c.y >= 0.0);
        assert!(c.x + c.w <= surface.0 as f32);
        // Bottom margin must accommodate the 20px slide-in offset at open_progress = 0.0.
        assert!(c.y + c.h + 20.0 <= surface.1 as f32);

        let mut pixmap = Pixmap::new(surface.0, surface.1).expect("compact pixmap");
        // Render at start of animation (open_progress = 0.0) and at rest (1.0).
        ctrl.open_progress.snap(0.0);
        render_clip_picker_mut(
            &mut pixmap.as_mut(),
            &layout,
            &ctrl,
            palette,
            msgs,
            &text,
            1.0,
            1200,
        );
        ctrl.open_progress.snap(1.0);
        render_clip_picker_mut(
            &mut pixmap.as_mut(),
            &layout,
            &ctrl,
            palette,
            msgs,
            &text,
            1.0,
            1200,
        );
        // Card interior is opaque while surface size stays far below fullscreen QHD/4K.
        let cx = (c.x + c.w * 0.5) as u32;
        let cy = (c.y + c.h * 0.5) as u32;
        assert_eq!(pixmap.pixel(cx, cy).expect("in bounds").alpha(), 255);
        assert!(surface.0 < 1000 && surface.1 < 900);
    }
}

#[test]
fn test_clear_confirm_expiry_clears_armed_state() {
    let mut ctrl = ClipPickerController::new(Config::default());
    let ipc = MockClipIpcClient::seeded(sample_entries());
    ctrl.refresh(&ipc);

    // First trigger arms confirmation without clearing.
    ctrl.trigger_clear(false, &ipc);
    assert!(ctrl.is_clear_confirm_active());
    assert!(
        ctrl.clear_confirm_remaining()
            .is_some_and(|rem| !rem.is_zero() && rem <= CLEAR_CONFIRM_WINDOW)
    );
    assert!(!ctrl.expire_clear_confirm()); // Not yet expired.

    // Simulate elapsed window.
    ctrl.clear_confirm_armed = Some(Instant::now() - CLEAR_CONFIRM_WINDOW - Duration::from_secs(1));
    assert_eq!(ctrl.clear_confirm_remaining(), None);
    assert!(ctrl.expire_clear_confirm());
    assert!(ctrl.clear_confirm_armed.is_none());
    assert!(!ctrl.is_clear_confirm_active());
}

#[test]
fn test_clip_row_layout_entry_index_and_filter_cache() {
    let entries = sample_entries();
    let mut ctrl = ClipPickerController::new(Config::default());
    let ipc = MockClipIpcClient::seeded(entries.clone());
    ctrl.refresh(&ipc);

    // Cached slice must match uncached filter_entries.
    let cached_all = ctrl.filtered_indices_cached().to_vec();
    assert_eq!(
        cached_all,
        filter_entries(&ctrl.entries, ctrl.filter, &ctrl.query)
    );

    // Filter to Pinned and verify entry_index resolves O(1) directly into ctrl.entries.
    ctrl.set_filter(ClipFilter::Pinned);
    let cached_pinned = ctrl.filtered_indices_cached().to_vec();
    assert_eq!(cached_pinned.len(), 1);

    let layout = compute_clip_picker_layout((800, 600), 13, &ctrl.entries, &cached_pinned, 0);
    assert_eq!(layout.visible_rows.len(), 1);
    let row = &layout.visible_rows[0];
    assert_eq!(
        ctrl.entries[row.entry_index].id, row.entry_id,
        "entry_index must point to the exact entry matching row.entry_id"
    );

    // Clear filter and verify cache invalidates cleanly.
    ctrl.set_filter(ClipFilter::All);
    assert_eq!(ctrl.filtered_indices_cached().len(), entries.len());
}
