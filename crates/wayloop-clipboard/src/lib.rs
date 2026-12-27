//! Persistent Wayland clipboard ownership subsystem for Wayloop.
//!
//! Holds clipboard selections in memory via `ext-data-control-v1` / `zwlr-data-control-v1`
//! on dedicated OS threads so the daemon never blocks Tokio shutdown.

#![forbid(unsafe_code)]

pub mod error;
pub mod history;
pub mod watcher;

pub use error::{ClipboardError, ClipboardResult};
pub use history::{
    ClipListSnapshot, ClipboardHistory, content_hash, make_text_preview, parse_png_dimensions,
};
pub use watcher::{INTERNAL_MARKER_MIME, SelectedMime, WatcherHandle, spawn_clipboard_watcher};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tracing::{debug, warn};
use wayloop_core::ClipboardConfig;
use wl_clipboard_rs::copy::{
    ClipboardType, Error as WlCopyError, MimeSource, MimeType, Options, Seat, ServeRequests, Source,
};

/// Payload types supported by the Wayloop clipboard manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardPayload {
    /// Lossless PNG image bytes (`image/png`) stored behind an `Arc` to avoid large clones.
    Png(Arc<[u8]>),
    /// Plain UTF-8 text (`text/plain;charset=utf-8`).
    Text(String),
}

impl ClipboardPayload {
    /// Returns the payload size in bytes.
    pub fn byte_len(&self) -> usize {
        match self {
            Self::Png(bytes) => bytes.len(),
            Self::Text(text) => text.len(),
        }
    }

    fn is_empty(&self) -> bool {
        self.byte_len() == 0
    }
}

/// Abstraction over Wayland clipboard ownership for testability.
pub trait ClipboardBackend: Send + Sync + std::fmt::Debug {
    /// Publishes `payload` to the Wayland clipboard and invokes `on_cleared` when ownership ends.
    fn copy(
        &self,
        payload: ClipboardPayload,
        on_cleared: Box<dyn FnOnce() + Send>,
    ) -> ClipboardResult<()>;

    /// Clears the regular Wayland clipboard selection.
    fn clear(&self) -> ClipboardResult<()> {
        Ok(())
    }
}

/// Ensures `on_cleared` executes whenever the clipboard serving thread exits.
struct ClearGuard(Option<Box<dyn FnOnce() + Send>>);

impl Drop for ClearGuard {
    fn drop(&mut self) {
        if let Some(cb) = self.0.take() {
            cb();
        }
    }
}

/// Rolls back registered clipboard generation state if `backend.copy()` errors or panics.
struct RollbackGuard {
    state: Arc<Mutex<ClipboardState>>,
    has_data: Arc<AtomicBool>,
    gen_id: u64,
    armed: bool,
}

impl RollbackGuard {
    fn new(state: Arc<Mutex<ClipboardState>>, has_data: Arc<AtomicBool>, gen_id: u64) -> Self {
        Self {
            state,
            has_data,
            gen_id,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for RollbackGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Ok(mut st) = self.state.lock() {
            st.active_gens.retain(|&g| g != self.gen_id);
            self.has_data
                .store(!st.active_gens.is_empty(), Ordering::Release);
        }
    }
}

/// Native Wayland clipboard backend using `wl-clipboard-rs` (`ext-data-control-v1` / `zwlr-data-control-v1`).
#[derive(Debug, Default)]
pub struct WlClipboardBackend;

impl WlClipboardBackend {
    /// Creates a new native Wayland clipboard backend.
    pub fn new() -> Self {
        Self
    }
}

fn build_copy_options() -> Options {
    let mut opts = Options::new();
    // `prepare_copy` requires `foreground(true)` because we manage the owner OS thread ourselves.
    opts.clipboard(ClipboardType::Regular)
        .serve_requests(ServeRequests::Unlimited)
        .foreground(true);
    opts
}

#[cfg(test)]
fn build_copy_options_foreground_enabled() -> bool {
    format!("{:?}", build_copy_options()).contains("foreground: true")
}

fn map_wl_copy_error(err: WlCopyError) -> ClipboardError {
    match err {
        WlCopyError::MissingProtocol { name, version } => {
            ClipboardError::UnsupportedProtocol(format!("{} v{}", name, version))
        }
        WlCopyError::WaylandConnection(conn_err) => {
            ClipboardError::WaylandConnection(conn_err.to_string())
        }
        WlCopyError::NoSeats => {
            ClipboardError::UnsupportedProtocol("no Wayland seats available".to_string())
        }
        other => ClipboardError::ServeFailed(other.to_string()),
    }
}

impl ClipboardBackend for WlClipboardBackend {
    fn copy(
        &self,
        payload: ClipboardPayload,
        on_cleared: Box<dyn FnOnce() + Send>,
    ) -> ClipboardResult<()> {
        if payload.is_empty() {
            return Err(ClipboardError::EmptyPayload);
        }

        let (source, mime_type, byte_len) = match payload {
            ClipboardPayload::Png(bytes) => {
                let len = bytes.len();
                (
                    Source::Bytes(bytes.as_ref().to_vec().into_boxed_slice()),
                    MimeType::Specific("image/png".to_string()),
                    len,
                )
            }
            ClipboardPayload::Text(text) => {
                let bytes = text.into_bytes();
                let len = bytes.len();
                (Source::Bytes(bytes.into_boxed_slice()), MimeType::Text, len)
            }
        };

        let opts = build_copy_options();

        // Attach an empty internal marker MIME so Wayloop's own watcher skips loopback offers
        // before calling `offer.receive()`.
        let sources = vec![
            MimeSource { source, mime_type },
            MimeSource {
                source: Source::Bytes(Box::new([])),
                mime_type: MimeType::Specific(INTERNAL_MARKER_MIME.to_string()),
            },
        ];

        // Prepare selection synchronously so Wayland protocol/connection errors fail fast.
        let prepared = opts
            .prepare_copy_multi(sources)
            .map_err(map_wl_copy_error)?;

        debug!(
            byte_len,
            "Prepared Wayland clipboard selection, spawning owner thread"
        );

        // Run blocking serve loop on a dedicated OS thread so Tokio runtime shutdown never stalls.
        std::thread::Builder::new()
            .name("wayloop-clipboard".to_string())
            .spawn(move || {
                let _guard = ClearGuard(Some(on_cleared));
                if let Err(err) = prepared.serve() {
                    warn!(error = %err, "Wayland clipboard owner loop exited with error");
                } else {
                    debug!("Wayland clipboard ownership ended (superseded or cleared)");
                }
            })?;

        Ok(())
    }

    fn clear(&self) -> ClipboardResult<()> {
        wl_clipboard_rs::copy::clear(ClipboardType::Regular, Seat::All).map_err(map_wl_copy_error)
    }
}

#[derive(Debug, Default)]
struct ClipboardState {
    next_gen: u64,
    active_gens: Vec<u64>,
}

/// Manages persistent Wayland clipboard ownership and generation-safe status tracking.
#[derive(Debug)]
pub struct ClipboardManager {
    backend: Arc<dyn ClipboardBackend>,
    history: Arc<ClipboardHistory>,
    has_data: Arc<AtomicBool>,
    state: Arc<Mutex<ClipboardState>>,
    copy_lock: Mutex<()>,
}

impl ClipboardManager {
    /// Creates a new `ClipboardManager` with the specified backend and default RAM-only history.
    pub fn new(backend: Arc<dyn ClipboardBackend>) -> Self {
        let history = Arc::new(ClipboardHistory::new(ClipboardConfig::default(), None));
        Self::with_history(backend, history)
    }

    /// Creates a new `ClipboardManager` sharing the provided `ClipboardHistory`.
    pub fn with_history(
        backend: Arc<dyn ClipboardBackend>,
        history: Arc<ClipboardHistory>,
    ) -> Self {
        Self {
            backend,
            history,
            has_data: Arc::new(AtomicBool::new(false)),
            state: Arc::new(Mutex::new(ClipboardState::default())),
            copy_lock: Mutex::new(()),
        }
    }

    /// Creates a `ClipboardManager` backed by the native Wayland `WlClipboardBackend`.
    pub fn with_wayland() -> Self {
        Self::new(Arc::new(WlClipboardBackend::new()))
    }

    /// Creates a `ClipboardManager` backed by `WlClipboardBackend` sharing `history`.
    pub fn with_wayland_and_history(history: Arc<ClipboardHistory>) -> Self {
        Self::with_history(Arc::new(WlClipboardBackend::new()), history)
    }

    /// Returns a shared handle to the underlying clipboard history store.
    pub fn history(&self) -> Arc<ClipboardHistory> {
        Arc::clone(&self.history)
    }

    /// Copies PNG image bytes to the clipboard and records them in history.
    pub fn copy_png(&self, png_bytes: Vec<u8>) -> ClipboardResult<()> {
        self.copy_payload_internal(ClipboardPayload::Png(Arc::from(png_bytes)), true)
    }

    /// Copies UTF-8 text to the clipboard and records it in history.
    pub fn copy_text(&self, text: String) -> ClipboardResult<()> {
        self.copy_payload_internal(ClipboardPayload::Text(text), true)
    }

    /// Promotes history entry `id` to the front and publishes it back to the Wayland clipboard.
    pub fn select_from_history(&self, id: u64) -> ClipboardResult<()> {
        let payload = self
            .history
            .promote(id)
            .ok_or(ClipboardError::EntryNotFound(id))?;
        self.copy_payload_internal(payload, false)
    }

    /// Clears the active Wayland clipboard selection and resets local ownership tracking.
    pub fn clear_clipboard(&self) -> ClipboardResult<()> {
        let _copy_guard = match self.copy_lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                warn!("Recovering poisoned clipboard copy serialization lock during clear");
                poisoned.into_inner()
            }
        };
        self.backend.clear()?;
        if let Ok(mut st) = self.state.lock() {
            st.active_gens.clear();
        }
        self.has_data.store(false, Ordering::Release);
        Ok(())
    }

    fn copy_payload_internal(
        &self,
        payload: ClipboardPayload,
        record_in_history: bool,
    ) -> ClipboardResult<()> {
        if payload.is_empty() {
            return Err(ClipboardError::EmptyPayload);
        }

        // Serialize concurrent copy operations so Wayland ownership order matches generation order.
        // Recover from poison because `copy_lock` holds no data (`()`), preventing one backend
        // panic from permanently bricking subsequent clipboard copies.
        let _copy_guard = match self.copy_lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                warn!("Recovering poisoned clipboard copy serialization lock after prior panic");
                poisoned.into_inner()
            }
        };

        let my_gen = {
            let mut st = self.state.lock().map_err(|_| {
                ClipboardError::ServeFailed("clipboard state lock poisoned".to_string())
            })?;
            st.next_gen = st.next_gen.saturating_add(1);
            let gen_id = st.next_gen;
            st.active_gens.push(gen_id);
            self.has_data.store(true, Ordering::Release);
            gen_id
        };

        let mut rollback =
            RollbackGuard::new(Arc::clone(&self.state), Arc::clone(&self.has_data), my_gen);

        let has_data = Arc::clone(&self.has_data);
        let state = Arc::clone(&self.state);
        let on_cleared = Box::new(move || {
            if let Ok(mut st) = state.lock() {
                st.active_gens.retain(|&g| g != my_gen);
                has_data.store(!st.active_gens.is_empty(), Ordering::Release);
            }
        });

        let payload_hash = content_hash(&payload);
        self.history.suppress_hash(payload_hash);
        let history_clone = record_in_history.then(|| payload.clone());
        if let Err(err) = self.backend.copy(payload, on_cleared) {
            self.history.remove_suppressed_hash(payload_hash);
            return Err(err);
        }
        rollback.disarm();

        if let Some(entry_payload) = history_clone {
            let _ = self.history.record_with_hash(entry_payload, payload_hash);
        }

        Ok(())
    }

    /// Returns whether this manager currently holds active clipboard data.
    pub fn has_clipboard_data(&self) -> bool {
        self.has_data.load(Ordering::Acquire)
    }

    /// Returns a shared handle to the active clipboard state flag.
    pub fn state_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.has_data)
    }
}

#[cfg(test)]
#[path = "lib_test.rs"]
mod tests;
