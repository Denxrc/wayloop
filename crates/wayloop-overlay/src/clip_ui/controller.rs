//! State controller, filtering, and formatting helpers for the clipboard history picker.

use super::ipc::ClipIpcClient;
use super::{CLEAR_CONFIRM_WINDOW, CLOSE_ANIM_MAX_MS, PREVIEW_MAX_DIM};
use crate::motion::SpringValue;
use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tiny_skia::Pixmap;
use tracing::warn;
use wayloop_core::{ClipEntryKind, ClipEntryMeta, Config, Messages, MotionScheme};

/// Active category filter chip inside the clipboard picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClipFilter {
    /// All history entries.
    #[default]
    All,
    /// Only UTF-8 text entries.
    Text,
    /// Only PNG image entries.
    Images,
    /// Only pinned entries.
    Pinned,
}

impl ClipFilter {
    /// Ordered list of filter chips displayed under the search bar.
    pub const ALL: [Self; 4] = [Self::All, Self::Text, Self::Images, Self::Pinned];

    /// Cycles to the next/previous filter chip.
    pub fn cycle(self, delta: i32) -> Self {
        let idx = Self::ALL.iter().position(|&f| f == self).unwrap_or(0) as i32;
        let next = (idx + delta).rem_euclid(Self::ALL.len() as i32) as usize;
        Self::ALL[next]
    }

    /// Returns the localized chip label.
    pub fn label(self, msgs: &Messages) -> &'static str {
        match self {
            Self::All => msgs.clip_filter_all,
            Self::Text => msgs.clip_filter_text,
            Self::Images => msgs.clip_filter_images,
            Self::Pinned => msgs.clip_filter_pinned,
        }
    }
}

/// Returns indices of entries matching `filter` and case-insensitive UTF-8 `query`.
pub fn filter_entries(entries: &[ClipEntryMeta], filter: ClipFilter, query: &str) -> Vec<usize> {
    let needle = query.trim().to_lowercase();
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            let kind_ok = match filter {
                ClipFilter::All => true,
                ClipFilter::Text => e.kind == ClipEntryKind::Text,
                ClipFilter::Images => e.kind == ClipEntryKind::Image,
                ClipFilter::Pinned => e.pinned,
            };
            if !kind_ok {
                return false;
            }
            if needle.is_empty() {
                return true;
            }
            e.preview.to_lowercase().contains(&needle)
        })
        .map(|(idx, _)| idx)
        .collect()
}

/// Formats a byte count into compact human-readable units (`B`, `KB`, `MB`).
pub fn format_byte_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Formats a UNIX timestamp as a concise localized relative age label.
pub fn format_relative_time(created_at_unix: u64, now_unix: u64, msgs: &Messages) -> String {
    let elapsed = now_unix.saturating_sub(created_at_unix);
    if elapsed < 60 {
        msgs.clip_just_now.to_string()
    } else if elapsed < 3600 {
        format!("{} {}", elapsed / 60, msgs.clip_min_ago)
    } else if elapsed < 86_400 {
        format!("{} {}", elapsed / 3600, msgs.clip_hr_ago)
    } else {
        format!("{} {}", elapsed / 86_400, msgs.clip_day_ago)
    }
}

pub(super) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Stateful controller for the clipboard picker (independent of Wayland for unit testing).
#[derive(Debug)]
pub struct ClipPickerController {
    /// Loaded entries from daemon.
    pub entries: Vec<ClipEntryMeta>,
    /// Total bytes used by history payloads.
    pub total_bytes: usize,
    /// Configured history memory budget in bytes.
    pub max_memory_bytes: usize,
    /// Whether disk persistence is active.
    pub persist: bool,
    /// Whether history collection is active.
    pub enabled: bool,
    /// Current search query.
    pub query: String,
    /// Active category filter chip.
    pub filter: ClipFilter,
    /// Selected index within the filtered view.
    pub selected_idx: usize,
    /// Scroll offset (index of the first visible filtered row).
    pub scroll_offset: usize,
    /// Hovered entry ID under pointer.
    pub hovered_entry_id: Option<u64>,
    /// Hovered row button target (`(entry_id, is_delete)`).
    pub hovered_row_btn: Option<(u64, bool)>,
    /// Armed timestamp for two-step Clear confirmation.
    pub clear_confirm_armed: Option<Instant>,
    /// Mutable config snapshot used when toggling persistence directly from the picker.
    pub config: Config,
    /// Cached decoded PNG preview pixmaps keyed by entry ID (`None` means unavailable/failed).
    pub preview_cache: HashMap<u64, Option<Pixmap>>,
    /// Whether closing spring transition is underway.
    pub closing: bool,
    /// Timestamp when close transition began.
    pub close_started_at: Option<Instant>,
    /// Spring progress (`0.0` hidden → `1.0` visible).
    pub open_progress: SpringValue,
    /// Last spring integration timestamp.
    pub(super) last_tick: Instant,
    /// Last observed error banner (displayed concisely when daemon is unreachable).
    pub error_banner: Option<String>,
    cached_filtered: Vec<usize>,
    filtered_dirty: bool,
}

impl ClipPickerController {
    /// Creates a new controller initialized from `config`.
    pub fn new(config: Config) -> Self {
        let motion = config.theme.motion;
        let open_progress = if motion == MotionScheme::Off {
            SpringValue::new(1.0)
        } else {
            let mut s = SpringValue::new(0.0);
            s.target = 1.0;
            s
        };
        let max_memory_bytes = config.clipboard.effective_max_memory_bytes();
        let persist = config.clipboard.persist;
        let enabled = config.clipboard.enabled;

        Self {
            entries: Vec::new(),
            total_bytes: 0,
            max_memory_bytes,
            persist,
            enabled,
            query: String::new(),
            filter: ClipFilter::All,
            selected_idx: 0,
            scroll_offset: 0,
            hovered_entry_id: None,
            hovered_row_btn: None,
            clear_confirm_armed: None,
            config,
            preview_cache: HashMap::new(),
            closing: false,
            close_started_at: None,
            open_progress,
            last_tick: Instant::now(),
            error_banner: None,
            cached_filtered: Vec::new(),
            filtered_dirty: true,
        }
    }

    /// Refreshes history metadata from the daemon.
    pub fn refresh(&mut self, ipc: &dyn ClipIpcClient) {
        match ipc.list_entries() {
            Ok(data) => {
                self.entries = data.entries;
                self.total_bytes = data.total_bytes;
                self.max_memory_bytes = data.max_memory_bytes;
                self.persist = data.persist;
                self.enabled = data.enabled;
                self.error_banner = None;
                self.filtered_dirty = true;
                let filtered_len = self.filtered_indices_cached().len();
                if filtered_len == 0 {
                    self.selected_idx = 0;
                    self.scroll_offset = 0;
                } else if self.selected_idx >= filtered_len {
                    self.selected_idx = filtered_len - 1;
                }
            }
            Err(err) => {
                warn!(error = %err, "Failed to refresh clipboard history list");
                self.error_banner = Some(err);
            }
        }
    }

    /// Returns cached filtered indices, recomputing only when entries, filter, or query changed.
    pub fn filtered_indices_cached(&mut self) -> &[usize] {
        if self.filtered_dirty {
            self.cached_filtered = filter_entries(&self.entries, self.filter, &self.query);
            self.filtered_dirty = false;
        }
        &self.cached_filtered
    }

    /// Marks the cached filtered index list as stale (for callers mutating `entries` directly).
    pub fn invalidate_filter_cache(&mut self) {
        self.filtered_dirty = true;
    }

    /// Returns indices of entries visible under the active filter and search query.
    pub fn filtered_indices(&self) -> Vec<usize> {
        if !self.filtered_dirty {
            return self.cached_filtered.clone();
        }
        filter_entries(&self.entries, self.filter, &self.query)
    }

    /// Returns the currently selected entry ID, if any.
    pub fn selected_entry_id(&self) -> Option<u64> {
        let filtered = self.filtered_indices();
        let raw_idx = *filtered.get(self.selected_idx)?;
        self.entries.get(raw_idx).map(|e| e.id)
    }

    /// Moves selection by `delta` rows and keeps it inside the scrolled viewport.
    pub fn move_selection(&mut self, delta: i32, visible_rows: usize) {
        let len = self.filtered_indices_cached().len();
        if len == 0 {
            self.selected_idx = 0;
            self.scroll_offset = 0;
            return;
        }
        let next = (self.selected_idx as i32 + delta).clamp(0, len as i32 - 1) as usize;
        self.selected_idx = next;
        let vis = visible_rows.max(1);
        if self.selected_idx < self.scroll_offset {
            self.scroll_offset = self.selected_idx;
        } else if self.selected_idx >= self.scroll_offset + vis {
            self.scroll_offset = self.selected_idx + 1 - vis;
        }
    }

    /// Scrolls the viewport without changing selected row when possible.
    pub fn scroll_by(&mut self, delta: i32, visible_rows: usize) {
        let len = self.filtered_indices_cached().len();
        let vis = visible_rows.max(1);
        let max_off = len.saturating_sub(vis);
        self.scroll_offset = (self.scroll_offset as i32 + delta).clamp(0, max_off as i32) as usize;
    }

    /// Appends typed UTF-8 characters to the search query.
    pub fn push_query_text(&mut self, text: &str) {
        let mut changed = false;
        for ch in text.chars() {
            if !ch.is_control() {
                self.query.push(ch);
                changed = true;
            }
        }
        if changed {
            self.selected_idx = 0;
            self.scroll_offset = 0;
            self.clear_confirm_armed = None;
            self.filtered_dirty = true;
        }
    }

    /// Removes the last Unicode scalar from the search query.
    pub fn pop_query_char(&mut self) {
        if self.query.pop().is_some() {
            self.selected_idx = 0;
            self.scroll_offset = 0;
            self.clear_confirm_armed = None;
            self.filtered_dirty = true;
        }
    }

    /// Clears the search query.
    pub fn clear_query(&mut self) {
        if !self.query.is_empty() {
            self.query.clear();
            self.selected_idx = 0;
            self.scroll_offset = 0;
            self.filtered_dirty = true;
        }
    }

    /// Switches the active filter chip and resets scroll/selection.
    pub fn set_filter(&mut self, filter: ClipFilter) {
        if self.filter != filter {
            self.filter = filter;
            self.selected_idx = 0;
            self.scroll_offset = 0;
            self.clear_confirm_armed = None;
            self.filtered_dirty = true;
        }
    }

    /// Restores the currently selected entry to the clipboard; returns `true` if close should begin.
    pub fn select_current(&mut self, ipc: &dyn ClipIpcClient) -> bool {
        let Some(id) = self.selected_entry_id() else {
            return false;
        };
        self.select_by_id(id, ipc)
    }

    /// Restores entry `id` to the clipboard; returns `true` if close should begin.
    pub fn select_by_id(&mut self, id: u64, ipc: &dyn ClipIpcClient) -> bool {
        match ipc.select_entry(id) {
            Ok(()) => true,
            Err(err) => {
                warn!(id, error = %err, "Failed to restore clipboard entry");
                self.error_banner = Some(err);
                false
            }
        }
    }

    /// Toggles pin status of the selected entry.
    pub fn toggle_pin_selected(&mut self, ipc: &dyn ClipIpcClient) {
        if let Some(id) = self.selected_entry_id() {
            self.toggle_pin_by_id(id, ipc);
        }
    }

    /// Toggles pin status of entry `id`.
    pub fn toggle_pin_by_id(&mut self, id: u64, ipc: &dyn ClipIpcClient) {
        let Some(current) = self.entries.iter().find(|e| e.id == id).map(|e| e.pinned) else {
            return;
        };
        if let Err(err) = ipc.set_pin(id, !current) {
            warn!(id, error = %err, "Failed to toggle clipboard entry pin");
            self.error_banner = Some(err);
            return;
        }
        self.refresh(ipc);
    }

    /// Deletes the currently selected entry.
    pub fn delete_selected(&mut self, ipc: &dyn ClipIpcClient) {
        if let Some(id) = self.selected_entry_id() {
            self.delete_by_id(id, ipc);
        }
    }

    /// Deletes entry `id`.
    pub fn delete_by_id(&mut self, id: u64, ipc: &dyn ClipIpcClient) {
        if let Err(err) = ipc.delete_entry(id) {
            warn!(id, error = %err, "Failed to delete clipboard entry");
            self.error_banner = Some(err);
            return;
        }
        self.preview_cache.remove(&id);
        self.refresh(ipc);
    }

    /// Returns whether two-step Clear confirmation is currently armed.
    pub fn is_clear_confirm_active(&self) -> bool {
        self.clear_confirm_remaining().is_some()
    }

    /// Returns the remaining duration before two-step Clear confirmation auto-expires.
    pub fn clear_confirm_remaining(&self) -> Option<Duration> {
        self.clear_confirm_armed
            .and_then(|t| CLEAR_CONFIRM_WINDOW.checked_sub(t.elapsed()))
    }

    /// Clears `clear_confirm_armed` if the confirmation window has elapsed.
    /// Returns `true` when state changed so the UI can schedule a redraw.
    pub fn expire_clear_confirm(&mut self) -> bool {
        if let Some(armed_at) = self.clear_confirm_armed
            && armed_at.elapsed() >= CLEAR_CONFIRM_WINDOW
        {
            self.clear_confirm_armed = None;
            return true;
        }
        false
    }

    /// Arms Clear confirmation on first call and executes clearing on second call within window.
    pub fn trigger_clear(&mut self, include_pinned: bool, ipc: &dyn ClipIpcClient) {
        if self.is_clear_confirm_active() {
            self.clear_confirm_armed = None;
            if let Err(err) = ipc.clear_entries(include_pinned) {
                warn!(error = %err, "Failed to clear clipboard history");
                self.error_banner = Some(err);
                return;
            }
            self.preview_cache.clear();
            self.refresh(ipc);
        } else {
            self.clear_confirm_armed = Some(Instant::now());
        }
    }

    /// Toggles `clipboard.persist`, saves `config.toml`, and notifies the daemon to reload.
    pub fn toggle_persist(&mut self, ipc: &dyn ClipIpcClient) {
        let next = !self.persist;
        self.config.clipboard.persist = next;
        if let Err(err) = self.config.save_to_default_path() {
            warn!(error = %err, "Failed to save clipboard persist toggle");
            self.error_banner = Some(err.to_string());
            self.config.clipboard.persist = !next;
            return;
        }
        if let Err(err) = ipc.reload_config() {
            warn!(error = %err, "Failed to reload daemon after persist toggle");
            self.error_banner = Some(err);
            return;
        }
        self.persist = next;
        self.refresh(ipc);
    }

    /// Lazily fetches and decodes PNG preview bytes for image entry `id` once.
    pub fn ensure_preview_loaded(&mut self, id: u64, ipc: &dyn ClipIpcClient) {
        if self.preview_cache.contains_key(&id) {
            return;
        }
        let pixmap = ipc
            .fetch_preview(id, PREVIEW_MAX_DIM)
            .ok()
            .and_then(|bytes| Pixmap::decode_png(&bytes).ok());
        self.preview_cache.insert(id, pixmap);
    }

    /// Begins the closing spring transition.
    pub fn begin_close(&mut self) {
        if !self.closing {
            self.closing = true;
            self.close_started_at = Some(Instant::now());
            self.open_progress.set_target(0.0, self.config.theme.motion);
        }
    }

    /// Advances the open/close spring animation. Returns `(still_animating, should_exit)`.
    pub fn tick_animation(&mut self, now: Instant) -> (bool, bool) {
        let dt = now
            .saturating_duration_since(self.last_tick)
            .as_secs_f32()
            .clamp(0.0, 0.05);
        self.last_tick = now;

        let scheme = self.config.theme.motion;
        if scheme == MotionScheme::Off {
            self.open_progress.snap(self.open_progress.target);
            return (false, self.closing);
        }

        let (stiffness, damping) = match scheme {
            MotionScheme::Expressive => (480.0, 0.78),
            MotionScheme::Standard => (620.0, 0.94),
            MotionScheme::Off => (1000.0, 1.0),
        };
        let active = self.open_progress.step(dt, stiffness, damping);
        let timed_out = self
            .close_started_at
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(CLOSE_ANIM_MAX_MS));
        let should_exit = self.closing && (self.open_progress.value <= 0.04 || timed_out);
        (active, should_exit)
    }
}
