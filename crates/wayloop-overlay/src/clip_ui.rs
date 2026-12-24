//! Material 3 Expressive CPU `zwlr-layer-shell-v1` clipboard history picker (`wayloop __clip`).
//!
//! Renders a centered searchable card with kind filters, PNG thumbnails, pin/delete row actions,
//! RAM/Disk persistence badge, two-step clear confirmation, and spring open/close transitions.

use crate::error::{OverlayError, OverlayResult};
use crate::motion::SpringValue;
use crate::render::{
    ShmTargetFormat, blit_pixmap_to_shm, compute_buffer_dimensions, select_shm_format,
};
use crate::text::TextRenderer;
use crate::toolbar::UiRect;
use calloop::{
    EventLoop, LoopSignal,
    signals::{Signal, Signals},
    timer::{TimeoutAction, Timer},
};
use calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_keyboard, delegate_layer, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{BTN_LEFT, BTN_RIGHT, PointerEvent, PointerEventKind, PointerHandler},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{
        Shm, ShmHandler,
        slot::{Buffer, SlotPool},
    },
};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tiny_skia::{
    Color, FillRule, FilterQuality, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapMut,
    PixmapPaint, Stroke, Transform,
};
use tracing::{debug, trace, warn};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface},
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::{self, WpFractionalScaleManagerV1},
        wp_fractional_scale_v1::{self, WpFractionalScaleV1},
    },
    keyboard_shortcuts_inhibit::zv1::client::{
        zwp_keyboard_shortcuts_inhibit_manager_v1::{self, ZwpKeyboardShortcutsInhibitManagerV1},
        zwp_keyboard_shortcuts_inhibitor_v1::{self, ZwpKeyboardShortcutsInhibitorV1},
    },
    viewporter::client::{
        wp_viewport::{self, WpViewport},
        wp_viewporter::{self, WpViewporter},
    },
};
use wayloop_core::{
    ClipEntryKind, ClipEntryMeta, Config, FRAME_HEADER_LEN, IpcMessage, IpcResponse,
    MaterialPalette, Messages, MotionScheme, ResolvedLanguage, decode_ipc_payload,
    default_socket_path, encode_ipc_frame, get_messages, resolve_theme,
};

/// IPC timeout for short-lived clipboard picker requests.
const CLIP_IPC_TIMEOUT: Duration = Duration::from_secs(2);
/// Window during which a second click on Clear confirms deletion.
const CLEAR_CONFIRM_WINDOW: Duration = Duration::from_secs(4);
/// Maximum duration to keep playing the closing spring animation before exiting unconditionally.
const CLOSE_ANIM_MAX_MS: u64 = 140;
/// Accumulated smooth-scroll threshold per row step.
const SCROLL_THRESHOLD: f64 = 15.0;
/// Maximum PNG thumbnail dimension requested from the daemon.
const PREVIEW_MAX_DIM: u32 = 128;

/// Launch configuration for the interactive clipboard history picker process.
#[derive(Debug, Clone)]
pub struct ClipPickerOptions {
    /// Loaded user configuration snapshot (theme, language, motion, clipboard settings).
    pub config: Config,
    /// Resolved interface language.
    pub language: ResolvedLanguage,
    /// Path to the daemon IPC Unix domain socket.
    pub socket_path: PathBuf,
}

impl ClipPickerOptions {
    /// Constructs picker options from the loaded configuration and default daemon socket path.
    pub fn from_config(config: &Config, language: ResolvedLanguage) -> Self {
        Self {
            config: config.clone(),
            language,
            socket_path: default_socket_path(),
        }
    }
}

/// Snapshot of clipboard history listing returned by the daemon IPC layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipListData {
    /// Ordered history entries (newest first).
    pub entries: Vec<ClipEntryMeta>,
    /// Total bytes occupied by stored payloads.
    pub total_bytes: usize,
    /// Configured total memory budget in bytes.
    pub max_memory_bytes: usize,
    /// Whether disk persistence is enabled.
    pub persist: bool,
    /// Whether background clipboard history collection is enabled.
    pub enabled: bool,
}

/// Abstraction over daemon clipboard IPC calls so controller logic can be unit-tested.
pub trait ClipIpcClient: std::fmt::Debug {
    /// Fetches metadata for all clipboard history entries.
    fn list_entries(&self) -> Result<ClipListData, String>;
    /// Fetches downscaled PNG thumbnail bytes for image entry `id`.
    fn fetch_preview(&self, id: u64, max_dim: u32) -> Result<Vec<u8>, String>;
    /// Restores entry `id` to the active Wayland clipboard.
    fn select_entry(&self, id: u64) -> Result<(), String>;
    /// Deletes entry `id` from clipboard history.
    fn delete_entry(&self, id: u64) -> Result<(), String>;
    /// Updates the pinned state of entry `id`.
    fn set_pin(&self, id: u64, pinned: bool) -> Result<(), String>;
    /// Clears clipboard history entries (`include_pinned` also clears pinned + active selection).
    fn clear_entries(&self, include_pinned: bool) -> Result<(), String>;
    /// Tells the daemon to reload `config.toml` from disk.
    fn reload_config(&self) -> Result<(), String>;
}

/// Synchronous Unix-socket implementation of [`ClipIpcClient`].
#[derive(Debug, Clone)]
pub struct UnixClipIpcClient {
    sock_path: PathBuf,
    max_payload_bytes: u32,
}

impl UnixClipIpcClient {
    /// Creates a new Unix socket IPC client targeting `sock_path`.
    pub fn new(sock_path: PathBuf, max_payload_bytes: u32) -> Self {
        Self {
            sock_path,
            max_payload_bytes,
        }
    }

    fn exchange(
        &self,
        msg: &IpcMessage,
        expect_preview_tail: bool,
    ) -> Result<(IpcResponse, Option<Vec<u8>>), String> {
        let mut stream = UnixStream::connect(&self.sock_path)
            .map_err(|err| format!("failed connecting to {:?}: {err}", self.sock_path))?;
        let _ = stream.set_read_timeout(Some(CLIP_IPC_TIMEOUT));
        let _ = stream.set_write_timeout(Some(CLIP_IPC_TIMEOUT));

        let frame = encode_ipc_frame(msg).map_err(|err| err.to_string())?;
        stream
            .write_all(&frame)
            .map_err(|err| format!("IPC write failed: {err}"))?;

        let mut header = [0u8; FRAME_HEADER_LEN];
        stream
            .read_exact(&mut header)
            .map_err(|err| format!("IPC header read failed: {err}"))?;
        let payload_len = u32::from_be_bytes(header);
        if payload_len > self.max_payload_bytes {
            return Err(format!(
                "IPC response size {payload_len} exceeds limit {}",
                self.max_payload_bytes
            ));
        }
        let mut body = vec![0u8; payload_len as usize];
        stream
            .read_exact(&mut body)
            .map_err(|err| format!("IPC body read failed: {err}"))?;
        let resp: IpcResponse = decode_ipc_payload(&body).map_err(|err| err.to_string())?;

        let tail = if expect_preview_tail && let IpcResponse::ClipPreview { byte_len, .. } = &resp {
            if *byte_len == 0 || *byte_len > self.max_payload_bytes {
                return Err(format!("invalid preview PNG length {byte_len}"));
            }
            let mut png = vec![0u8; *byte_len as usize];
            stream
                .read_exact(&mut png)
                .map_err(|err| format!("IPC preview read failed: {err}"))?;
            Some(png)
        } else {
            None
        };

        Ok((resp, tail))
    }

    fn expect_ok(&self, msg: &IpcMessage) -> Result<(), String> {
        let (resp, _) = self.exchange(msg, false)?;
        match resp {
            IpcResponse::Ok { .. } => Ok(()),
            IpcResponse::Error { message } => Err(message),
            other => Err(format!("unexpected IPC response: {other:?}")),
        }
    }
}

impl ClipIpcClient for UnixClipIpcClient {
    fn list_entries(&self) -> Result<ClipListData, String> {
        let (resp, _) = self.exchange(&IpcMessage::ClipList { limit: None }, false)?;
        match resp {
            IpcResponse::ClipList {
                entries,
                total_bytes,
                max_memory_bytes,
                persist,
                enabled,
            } => Ok(ClipListData {
                entries,
                total_bytes,
                max_memory_bytes,
                persist,
                enabled,
            }),
            IpcResponse::Error { message } => Err(message),
            other => Err(format!("unexpected IPC response: {other:?}")),
        }
    }

    fn fetch_preview(&self, id: u64, max_dim: u32) -> Result<Vec<u8>, String> {
        let (resp, tail) = self.exchange(&IpcMessage::ClipGetPreview { id, max_dim }, true)?;
        match resp {
            IpcResponse::ClipPreview { .. } => {
                tail.ok_or_else(|| "missing preview PNG payload".to_string())
            }
            IpcResponse::Error { message } => Err(message),
            other => Err(format!("unexpected IPC response: {other:?}")),
        }
    }

    fn select_entry(&self, id: u64) -> Result<(), String> {
        self.expect_ok(&IpcMessage::ClipSelect { id })
    }

    fn delete_entry(&self, id: u64) -> Result<(), String> {
        self.expect_ok(&IpcMessage::ClipDelete { id })
    }

    fn set_pin(&self, id: u64, pinned: bool) -> Result<(), String> {
        self.expect_ok(&IpcMessage::ClipSetPin { id, pinned })
    }

    fn clear_entries(&self, include_pinned: bool) -> Result<(), String> {
        self.expect_ok(&IpcMessage::ClipClear { include_pinned })
    }

    fn reload_config(&self) -> Result<(), String> {
        self.expect_ok(&IpcMessage::ReloadConfig)
    }
}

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

fn now_unix_secs() -> u64 {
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
    last_tick: Instant,
    /// Last observed error banner (displayed concisely when daemon is unreachable).
    pub error_banner: Option<String>,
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
                let filtered_len = self.filtered_indices().len();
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

    /// Returns indices of entries visible under the active filter and search query.
    pub fn filtered_indices(&self) -> Vec<usize> {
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
        let len = self.filtered_indices().len();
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
        let len = self.filtered_indices().len();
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
        }
    }

    /// Removes the last Unicode scalar from the search query.
    pub fn pop_query_char(&mut self) {
        if self.query.pop().is_some() {
            self.selected_idx = 0;
            self.scroll_offset = 0;
            self.clear_confirm_armed = None;
        }
    }

    /// Clears the search query.
    pub fn clear_query(&mut self) {
        if !self.query.is_empty() {
            self.query.clear();
            self.selected_idx = 0;
            self.scroll_offset = 0;
        }
    }

    /// Switches the active filter chip and resets scroll/selection.
    pub fn set_filter(&mut self, filter: ClipFilter) {
        if self.filter != filter {
            self.filter = filter;
            self.selected_idx = 0;
            self.scroll_offset = 0;
            self.clear_confirm_armed = None;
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
        self.clear_confirm_armed
            .is_some_and(|t| t.elapsed() < CLEAR_CONFIRM_WINDOW)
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

/// Logical hit-test rectangles for one rendered history row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipRowLayout {
    /// Entry identifier.
    pub entry_id: u64,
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

fn fill_round_rect(pixmap: &mut PixmapMut<'_>, rect: UiRect, radius: f32, rgba: (u8, u8, u8, u8)) {
    if rect.w <= 0.0 || rect.h <= 0.0 || rgba.3 == 0 {
        return;
    }
    let r = radius.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0);
    let x = rect.x;
    let y = rect.y;
    let w = rect.w;
    let h = rect.h;
    let k = 0.552_284_8 * r;

    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();

    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(rgba.0, rgba.1, rgba.2, rgba.3));
        paint.anti_alias = true;
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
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
    let r = radius.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0);
    let x = rect.x;
    let y = rect.y;
    let w = rect.w;
    let h = rect.h;
    let k = 0.552_284_8 * r;

    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();

    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(rgba.0, rgba.1, rgba.2, rgba.3));
        paint.anti_alias = true;
        let stroke = Stroke {
            width,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn opaque(c: (u8, u8, u8, u8)) -> (u8, u8, u8, u8) {
    (c.0, c.1, c.2, 0xFF)
}

fn scale_alpha(c: (u8, u8, u8, u8), factor: f32) -> (u8, u8, u8, u8) {
    let f = factor.clamp(0.0, 1.0);
    (c.0, c.1, c.2, (c.3 as f32 * f).round() as u8)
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
fn render_clip_picker_with_filtered(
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

struct ClipUiState {
    registry_state: RegistryState,
    output_state: OutputState,
    seat_state: SeatState,
    shm: Shm,
    qh: QueueHandle<Self>,
    loop_signal: LoopSignal,
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    _fractional_scale: Option<WpFractionalScaleV1>,
    _shortcuts_inhibitor: Option<ZwpKeyboardShortcutsInhibitorV1>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    modifiers: Modifiers,
    pool: Option<SlotPool>,
    pool_size: usize,
    buffer: Option<Buffer>,
    fallback_pixmap: Option<Pixmap>,
    shm_format: ShmTargetFormat,
    default_width: u32,
    default_height: u32,
    logical_width: u32,
    logical_height: u32,
    scale_120: Option<u32>,
    integer_scale: i32,
    configured: bool,
    dirty: bool,
    frame_pending: bool,
    scroll_accum: f64,
    last_activity: Instant,
    idle_timeout_secs: u64,
    msgs: &'static Messages,
    palette: MaterialPalette,
    text_renderer: TextRenderer,
    ipc: UnixClipIpcClient,
    ctrl: ClipPickerController,
    last_layout: Option<ClipPickerLayout>,
}

impl ClipUiState {
    fn touch_activity(&mut self) {
        self.last_activity = Instant::now();
    }

    fn current_max_rows(&self) -> usize {
        self.last_layout
            .as_ref()
            .map(|l| l.max_visible_rows)
            .unwrap_or(6)
    }

    fn render_if_needed(&mut self) {
        if !self.configured || !self.dirty || self.frame_pending {
            return;
        }
        let (still_animating, should_exit) = self.ctrl.tick_animation(Instant::now());
        if should_exit {
            self.loop_signal.stop();
            return;
        }

        let filtered = self.ctrl.filtered_indices();
        let layout = compute_clip_picker_layout(
            (self.logical_width.max(1), self.logical_height.max(1)),
            self.ctrl.config.theme.font_size,
            &self.ctrl.entries,
            &filtered,
            self.ctrl.scroll_offset,
        );

        // Lazily fetch PNG thumbnails for visible image rows (cached even on error).
        for row in &layout.visible_rows {
            let is_img = self
                .ctrl
                .entries
                .iter()
                .any(|e| e.id == row.entry_id && e.kind == ClipEntryKind::Image);
            if is_img {
                self.ctrl.ensure_preview_loaded(row.entry_id, &self.ipc);
            }
        }

        let has_viewporter = self.viewport.is_some();
        let (buf_w, buf_h) = compute_buffer_dimensions(
            self.logical_width,
            self.logical_height,
            self.scale_120,
            self.integer_scale,
            None,
            has_viewporter,
        );

        let stride = match buf_w.checked_mul(4) {
            Some(s) => s,
            None => return,
        };
        let byte_size = match (stride as usize).checked_mul(buf_h as usize) {
            Some(b) if b > 0 => b,
            _ => return,
        };
        if self.pool.is_none() || self.pool_size < byte_size {
            self.buffer = None;
            match SlotPool::new(byte_size, &self.shm) {
                Ok(pool) => {
                    self.pool = Some(pool);
                    self.pool_size = byte_size;
                }
                Err(err) => {
                    warn!(error = %err, "Failed allocating clipboard picker SHM pool");
                    return;
                }
            }
        }
        let Some(pool) = self.pool.as_mut() else {
            return;
        };

        let buf_w_i32 = buf_w as i32;
        let buf_h_i32 = buf_h as i32;
        let stride_i32 = stride as i32;
        let needs_new_buf = match self.buffer.as_ref() {
            Some(existing) => existing.height() != buf_h_i32 || existing.stride() != stride_i32,
            None => true,
        };
        if needs_new_buf {
            self.buffer = None;
        }
        let buffer = if let Some(buf) = self.buffer.take() {
            buf
        } else {
            match pool.create_buffer(
                buf_w_i32,
                buf_h_i32,
                stride_i32,
                self.shm_format.wl_format(),
            ) {
                Ok((buf, _canvas)) => buf,
                Err(err) => {
                    warn!(error = %err, "Failed creating clipboard picker SHM buffer");
                    return;
                }
            }
        };
        let (active_buf, canvas) = if pool.canvas(&buffer).is_some() {
            let Some(c) = pool.canvas(&buffer) else {
                return;
            };
            (buffer, c)
        } else {
            self.buffer = Some(buffer);
            match pool.create_buffer(
                buf_w_i32,
                buf_h_i32,
                stride_i32,
                self.shm_format.wl_format(),
            ) {
                Ok(pair) => pair,
                Err(err) => {
                    warn!(error = %err, "Failed allocating double-buffer slot for clipboard picker");
                    return;
                }
            }
        };

        let eff_scale = buf_w as f32 / self.logical_width.max(1) as f32;
        let now_unix = now_unix_secs();
        if self.shm_format == ShmTargetFormat::Abgr8888 {
            self.fallback_pixmap = None;
            let Some(slice) = canvas.get_mut(..byte_size) else {
                self.buffer = Some(active_buf);
                return;
            };
            let Some(mut target) = PixmapMut::from_bytes(slice, buf_w.max(1), buf_h.max(1)) else {
                self.buffer = Some(active_buf);
                return;
            };
            render_clip_picker_with_filtered(
                &mut target,
                &layout,
                &self.ctrl,
                &filtered,
                self.palette,
                self.msgs,
                &self.text_renderer,
                eff_scale,
                now_unix,
            );
        } else {
            let needs_pm = match self.fallback_pixmap.as_ref() {
                Some(pm) => pm.width() != buf_w.max(1) || pm.height() != buf_h.max(1),
                None => true,
            };
            if needs_pm {
                self.fallback_pixmap = Pixmap::new(buf_w.max(1), buf_h.max(1));
            }
            let Some(pixmap) = self.fallback_pixmap.as_mut() else {
                self.buffer = Some(active_buf);
                return;
            };
            render_clip_picker_with_filtered(
                &mut pixmap.as_mut(),
                &layout,
                &self.ctrl,
                &filtered,
                self.palette,
                self.msgs,
                &self.text_renderer,
                eff_scale,
                now_unix,
            );
            if let Err(err) = blit_pixmap_to_shm(pixmap, canvas, self.shm_format) {
                warn!(error = %err, "Failed blitting clipboard picker frame to SHM buffer");
                self.buffer = Some(active_buf);
                return;
            }
        }
        self.last_layout = Some(layout);

        let wl_surface = self.layer.wl_surface();
        if let Some(vp) = &self.viewport {
            vp.set_destination(
                self.logical_width.max(1) as i32,
                self.logical_height.max(1) as i32,
            );
        } else {
            wl_surface.set_buffer_scale(self.integer_scale.max(1));
        }

        wl_surface.damage_buffer(0, 0, buf_w_i32, buf_h_i32);
        if active_buf.attach_to(wl_surface).is_ok() {
            if still_animating {
                wl_surface.frame(&self.qh, wl_surface.clone());
                self.frame_pending = true;
                self.dirty = true;
            } else {
                self.dirty = false;
            }
            self.layer.commit();
        }
        self.buffer = Some(active_buf);
    }
}

/// Runs the short-lived interactive clipboard history picker (`wayloop __clip`).
pub fn run_clip_picker(options: ClipPickerOptions) -> OverlayResult<()> {
    let conn = Connection::connect_to_env()
        .map_err(|err| OverlayError::WaylandConnection(err.to_string()))?;
    let (globals, mut event_queue) = registry_queue_init::<ClipUiState>(&conn).map_err(|err| {
        OverlayError::WaylandConnection(format!("registry initialization failed: {err}"))
    })?;
    let qh = event_queue.handle();

    let compositor = CompositorState::bind(&globals, &qh)
        .map_err(|_| OverlayError::UnsupportedProtocol("wl_compositor"))?;
    let layer_shell = LayerShell::bind(&globals, &qh)
        .map_err(|_| OverlayError::UnsupportedProtocol("zwlr_layer_shell_v1"))?;
    let shm = Shm::bind(&globals, &qh).map_err(|_| OverlayError::UnsupportedProtocol("wl_shm"))?;
    let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, ()).ok();
    let fractional_scale_mgr = globals
        .bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, ())
        .ok();
    let shortcuts_inhibit_mgr = globals
        .bind::<ZwpKeyboardShortcutsInhibitManagerV1, _, _>(&qh, 1..=1, ())
        .ok();

    let mut event_loop: EventLoop<ClipUiState> =
        EventLoop::try_new().map_err(|err| OverlayError::EventLoop(err.to_string()))?;
    let loop_handle = event_loop.handle();
    let loop_signal = event_loop.get_signal();

    let (surf_w, surf_h) = compute_clip_picker_surface_size(options.config.theme.font_size);
    let wl_surface = compositor.create_surface(&qh);
    let layer = layer_shell.create_layer_surface(
        &qh,
        wl_surface.clone(),
        Layer::Overlay,
        Some("wayloop-clip"),
        None,
    );
    layer.set_anchor(Anchor::empty());
    layer.set_exclusive_zone(-1);
    layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    layer.set_size(surf_w, surf_h);
    layer.commit();

    let viewport = viewporter
        .as_ref()
        .map(|vp| vp.get_viewport(&wl_surface, &qh, ()));
    let fractional_scale = fractional_scale_mgr
        .as_ref()
        .map(|fm| fm.get_fractional_scale(&wl_surface, &qh, ()));

    let seat_state = SeatState::new(&globals, &qh);
    let max_payload = options.config.security.effective_max_ipc_payload_bytes();
    let ipc = UnixClipIpcClient::new(options.socket_path, max_payload);
    let mut ctrl = ClipPickerController::new(options.config.clone());
    ctrl.refresh(&ipc);

    let resolved_theme = resolve_theme(&options.config.theme);
    let text_renderer = TextRenderer::load_system_font(&options.config.theme.font_family);
    let msgs = get_messages(options.language);
    let idle_timeout_secs = options.config.security.overlay_idle_timeout_secs;

    let mut state = ClipUiState {
        registry_state: RegistryState::new(&globals),
        output_state: OutputState::new(&globals, &qh),
        seat_state,
        shm,
        qh: qh.clone(),
        loop_signal,
        layer,
        viewport,
        _fractional_scale: fractional_scale,
        _shortcuts_inhibitor: None,
        keyboard: None,
        pointer: None,
        modifiers: Modifiers::default(),
        pool: None,
        pool_size: 0,
        buffer: None,
        fallback_pixmap: None,
        shm_format: ShmTargetFormat::Abgr8888,
        default_width: surf_w,
        default_height: surf_h,
        logical_width: 0,
        logical_height: 0,
        scale_120: None,
        integer_scale: 1,
        configured: false,
        dirty: false,
        frame_pending: false,
        scroll_accum: 0.0,
        last_activity: Instant::now(),
        idle_timeout_secs,
        msgs,
        palette: resolved_theme.palette,
        text_renderer,
        ipc,
        ctrl,
        last_layout: None,
    };

    let _ = event_queue.roundtrip(&mut state);
    state.shm_format = select_shm_format(state.shm.formats());

    if options.config.security.inhibit_shortcuts
        && let Some(mgr) = shortcuts_inhibit_mgr.as_ref()
        && let Some(seat) = state.seat_state.seats().next()
    {
        state._shortcuts_inhibitor =
            Some(mgr.inhibit_shortcuts(state.layer.wl_surface(), &seat, &qh, ()));
    }

    WaylandSource::new(conn.clone(), event_queue)
        .insert(loop_handle.clone())
        .map_err(|err| OverlayError::EventLoop(format!("WaylandSource insert failed: {err}")))?;

    let signals = Signals::new(&[Signal::SIGTERM, Signal::SIGINT])
        .map_err(|err| OverlayError::EventLoop(format!("signal source failed: {err}")))?;
    loop_handle
        .insert_source(signals, |event, _meta, st| {
            debug!(signal = ?event.signal(), "Clipboard picker received termination signal");
            st.loop_signal.stop();
        })
        .map_err(|err| OverlayError::EventLoop(format!("signal insert failed: {err}")))?;

    if idle_timeout_secs > 0 {
        let timer = Timer::from_duration(Duration::from_secs(idle_timeout_secs));
        loop_handle
            .insert_source(timer, |_dl, _meta, st| {
                let limit = Duration::from_secs(st.idle_timeout_secs);
                match limit.checked_sub(st.last_activity.elapsed()) {
                    Some(rem) => TimeoutAction::ToDuration(rem),
                    None => {
                        st.loop_signal.stop();
                        TimeoutAction::Drop
                    }
                }
            })
            .map_err(|err| OverlayError::EventLoop(format!("watchdog insert failed: {err}")))?;
    }

    let _ = conn.flush();
    event_loop
        .run(None, &mut state, |st| {
            st.render_if_needed();
        })
        .map_err(|err| OverlayError::EventLoop(format!("event loop dispatch error: {err}")))?;

    Ok(())
}

impl CompositorHandler for ClipUiState {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        self.integer_scale = new_factor.max(1);
        self.dirty = true;
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        self.frame_pending = false;
        if !self.ctrl.open_progress.is_settled() || self.ctrl.closing {
            self.dirty = true;
        }
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for ClipUiState {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }
    fn update_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }
    fn output_destroyed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }
}

impl LayerShellHandler for ClipUiState {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _layer: &LayerSurface) {
        self.loop_signal.stop();
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        if configure.new_size.0 > 0 {
            self.logical_width = configure.new_size.0;
        }
        if configure.new_size.1 > 0 {
            self.logical_height = configure.new_size.1;
        }
        if self.logical_width == 0 {
            self.logical_width = self.default_width;
        }
        if self.logical_height == 0 {
            self.logical_height = self.default_height;
        }
        self.configured = true;
        self.dirty = true;
    }
}

impl SeatHandler for ClipUiState {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _seat: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self.seat_state.get_keyboard(qh, &seat, None).ok();
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
        }
    }

    fn remove_capability(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard
            && let Some(kb) = self.keyboard.take()
        {
            kb.release();
        }
        if capability == Capability::Pointer
            && let Some(ptr) = self.pointer.take()
        {
            ptr.release();
        }
    }

    fn remove_seat(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _seat: wl_seat::WlSeat) {
    }
}

impl KeyboardHandler for ClipUiState {
    fn enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _surface: &wl_surface::WlSurface,
        _serial: u32,
        _raw: &[u32],
        _keysyms: &[Keysym],
    ) {
        trace!("Clipboard picker acquired keyboard focus");
    }

    fn leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _surface: &wl_surface::WlSurface,
        _serial: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        event: KeyEvent,
    ) {
        self.touch_activity();
        let vis = self.current_max_rows();

        match event.keysym {
            Keysym::Escape => {
                if self.ctrl.closing {
                    self.loop_signal.stop();
                } else if !self.ctrl.query.is_empty() {
                    self.ctrl.clear_query();
                    self.dirty = true;
                } else {
                    self.ctrl.begin_close();
                    self.dirty = true;
                }
            }
            Keysym::Return | Keysym::KP_Enter => {
                if self.ctrl.select_current(&self.ipc) {
                    self.ctrl.begin_close();
                    self.dirty = true;
                } else {
                    self.dirty = true;
                }
            }
            Keysym::Up => {
                self.ctrl.move_selection(-1, vis);
                self.dirty = true;
            }
            Keysym::Down => {
                self.ctrl.move_selection(1, vis);
                self.dirty = true;
            }
            Keysym::Page_Up => {
                self.ctrl.move_selection(-(vis as i32), vis);
                self.dirty = true;
            }
            Keysym::Page_Down => {
                self.ctrl.move_selection(vis as i32, vis);
                self.dirty = true;
            }
            Keysym::Tab => {
                let next = self.ctrl.filter.cycle(1);
                self.ctrl.set_filter(next);
                self.dirty = true;
            }
            Keysym::ISO_Left_Tab => {
                let next = self.ctrl.filter.cycle(-1);
                self.ctrl.set_filter(next);
                self.dirty = true;
            }
            Keysym::Delete => {
                self.ctrl.delete_selected(&self.ipc);
                self.dirty = true;
            }
            Keysym::BackSpace => {
                if self.modifiers.ctrl {
                    self.ctrl.clear_query();
                } else {
                    self.ctrl.pop_query_char();
                }
                self.dirty = true;
            }
            Keysym::p | Keysym::P if self.modifiers.ctrl => {
                self.ctrl.toggle_pin_selected(&self.ipc);
                self.dirty = true;
            }
            Keysym::u | Keysym::U if self.modifiers.ctrl => {
                self.ctrl.clear_query();
                self.dirty = true;
            }
            _ => {
                if !self.modifiers.ctrl
                    && !self.modifiers.alt
                    && let Some(utf8) = event.utf8.as_deref()
                {
                    self.ctrl.push_query_text(utf8);
                    self.dirty = true;
                }
            }
        }
    }

    fn repeat_key(
        &mut self,
        conn: &Connection,
        qh: &QueueHandle<Self>,
        keyboard: &wl_keyboard::WlKeyboard,
        serial: u32,
        event: KeyEvent,
    ) {
        self.press_key(conn, qh, keyboard, serial, event);
    }

    fn release_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        _event: KeyEvent,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        modifiers: Modifiers,
        _raw_modifiers: RawModifiers,
        _layout: u32,
    ) {
        self.modifiers = modifiers;
    }
}

impl PointerHandler for ClipUiState {
    fn pointer_frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            match event.kind {
                PointerEventKind::Motion { .. } => {
                    self.touch_activity();
                    let (px, py) = event.position;
                    let mut next_row = None;
                    let mut next_btn = None;
                    if let Some(ref layout) = self.last_layout {
                        for row in &layout.visible_rows {
                            if row.row_rect.contains(px, py) {
                                next_row = Some(row.entry_id);
                                if row.pin_btn_rect.contains(px, py) {
                                    next_btn = Some((row.entry_id, false));
                                } else if row.delete_btn_rect.contains(px, py) {
                                    next_btn = Some((row.entry_id, true));
                                }
                                break;
                            }
                        }
                    }
                    if next_row != self.ctrl.hovered_entry_id
                        || next_btn != self.ctrl.hovered_row_btn
                    {
                        self.ctrl.hovered_entry_id = next_row;
                        self.ctrl.hovered_row_btn = next_btn;
                        self.dirty = true;
                    }
                }
                PointerEventKind::Press { button, .. } => {
                    self.touch_activity();
                    let (px, py) = event.position;
                    if button == BTN_RIGHT {
                        self.ctrl.begin_close();
                        self.dirty = true;
                        continue;
                    }
                    if button != BTN_LEFT {
                        continue;
                    }
                    let Some(layout) = self.last_layout.clone() else {
                        continue;
                    };
                    if !layout.card_rect.contains(px, py) {
                        self.ctrl.begin_close();
                        self.dirty = true;
                        continue;
                    }
                    if layout.close_btn_rect.contains(px, py) {
                        self.ctrl.begin_close();
                        self.dirty = true;
                        continue;
                    }
                    let mut handled = false;
                    for (filter, rect) in layout.filter_rects {
                        if rect.contains(px, py) {
                            self.ctrl.set_filter(filter);
                            self.dirty = true;
                            handled = true;
                            break;
                        }
                    }
                    if handled {
                        continue;
                    }
                    if layout.storage_badge_rect.contains(px, py) {
                        self.ctrl.toggle_persist(&self.ipc);
                        self.dirty = true;
                        continue;
                    }
                    if layout.clear_btn_rect.contains(px, py) {
                        self.ctrl.trigger_clear(self.modifiers.shift, &self.ipc);
                        self.dirty = true;
                        continue;
                    }
                    for row in &layout.visible_rows {
                        if row.pin_btn_rect.contains(px, py) {
                            self.ctrl.toggle_pin_by_id(row.entry_id, &self.ipc);
                            self.dirty = true;
                            break;
                        }
                        if row.delete_btn_rect.contains(px, py) {
                            self.ctrl.delete_by_id(row.entry_id, &self.ipc);
                            self.dirty = true;
                            break;
                        }
                        if row.row_rect.contains(px, py) {
                            if self.ctrl.select_by_id(row.entry_id, &self.ipc) {
                                self.ctrl.begin_close();
                            }
                            self.dirty = true;
                            break;
                        }
                    }
                }
                PointerEventKind::Axis { vertical, .. } => {
                    self.touch_activity();
                    let step = if vertical.discrete != 0 {
                        if vertical.discrete > 0 { 1 } else { -1 }
                    } else {
                        self.scroll_accum += vertical.absolute;
                        if self.scroll_accum >= SCROLL_THRESHOLD {
                            self.scroll_accum = 0.0;
                            1
                        } else if self.scroll_accum <= -SCROLL_THRESHOLD {
                            self.scroll_accum = 0.0;
                            -1
                        } else {
                            0
                        }
                    };
                    if step != 0 {
                        let vis = self.current_max_rows();
                        self.ctrl.scroll_by(step, vis);
                        self.dirty = true;
                    }
                }
                _ => {}
            }
        }
    }
}

impl ShmHandler for ClipUiState {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl Dispatch<WpViewporter, ()> for ClipUiState {
    fn event(
        _state: &mut Self,
        _proxy: &WpViewporter,
        _event: wp_viewporter::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpViewport, ()> for ClipUiState {
    fn event(
        _state: &mut Self,
        _proxy: &WpViewport,
        _event: wp_viewport::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpFractionalScaleManagerV1, ()> for ClipUiState {
    fn event(
        _state: &mut Self,
        _proxy: &WpFractionalScaleManagerV1,
        _event: wp_fractional_scale_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for ClipUiState {
    fn event(
        state: &mut Self,
        _proxy: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.scale_120 = Some(scale);
            state.dirty = true;
        }
    }
}

impl Dispatch<ZwpKeyboardShortcutsInhibitManagerV1, ()> for ClipUiState {
    fn event(
        _state: &mut Self,
        _proxy: &ZwpKeyboardShortcutsInhibitManagerV1,
        _event: zwp_keyboard_shortcuts_inhibit_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwpKeyboardShortcutsInhibitorV1, ()> for ClipUiState {
    fn event(
        _state: &mut Self,
        _proxy: &ZwpKeyboardShortcutsInhibitorV1,
        _event: zwp_keyboard_shortcuts_inhibitor_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

delegate_compositor!(ClipUiState);
delegate_output!(ClipUiState);
delegate_shm!(ClipUiState);
delegate_seat!(ClipUiState);
delegate_keyboard!(ClipUiState);
delegate_pointer!(ClipUiState);
delegate_layer!(ClipUiState);
delegate_registry!(ClipUiState);

impl ProvidesRegistryState for ClipUiState {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

#[cfg(test)]
#[path = "clip_ui_test.rs"]
mod tests;
