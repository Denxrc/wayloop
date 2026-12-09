//! Persistent Wayland clipboard ownership subsystem for Wayloop.
//!
//! Holds clipboard selections in memory via `ext-data-control-v1` / `zwlr-data-control-v1`
//! on dedicated OS threads so the daemon never blocks Tokio shutdown.

#![forbid(unsafe_code)]

pub mod error;

pub use error::{ClipboardError, ClipboardResult};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tracing::{debug, warn};
use wl_clipboard_rs::copy::{
    ClipboardType, Error as WlCopyError, MimeType, Options, ServeRequests, Source,
};

/// Payload types supported by the Wayloop clipboard manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardPayload {
    /// Lossless PNG image bytes (`image/png`).
    Png(Vec<u8>),
    /// Plain UTF-8 text (`text/plain;charset=utf-8`).
    Text(String),
}

impl ClipboardPayload {
    fn is_empty(&self) -> bool {
        match self {
            Self::Png(bytes) => bytes.is_empty(),
            Self::Text(text) => text.is_empty(),
        }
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
                    Source::Bytes(bytes.into_boxed_slice()),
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

        // Prepare selection synchronously so Wayland protocol/connection errors fail fast.
        let prepared = opts
            .prepare_copy(source, mime_type)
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
    has_data: Arc<AtomicBool>,
    state: Arc<Mutex<ClipboardState>>,
    copy_lock: Mutex<()>,
}

impl ClipboardManager {
    /// Creates a new `ClipboardManager` with the specified backend.
    pub fn new(backend: Arc<dyn ClipboardBackend>) -> Self {
        Self {
            backend,
            has_data: Arc::new(AtomicBool::new(false)),
            state: Arc::new(Mutex::new(ClipboardState::default())),
            copy_lock: Mutex::new(()),
        }
    }

    /// Creates a `ClipboardManager` backed by the native Wayland `WlClipboardBackend`.
    pub fn with_wayland() -> Self {
        Self::new(Arc::new(WlClipboardBackend::new()))
    }

    /// Copies PNG image bytes to the clipboard.
    pub fn copy_png(&self, png_bytes: Vec<u8>) -> ClipboardResult<()> {
        self.copy_payload(ClipboardPayload::Png(png_bytes))
    }

    /// Copies UTF-8 text to the clipboard.
    pub fn copy_text(&self, text: String) -> ClipboardResult<()> {
        self.copy_payload(ClipboardPayload::Text(text))
    }

    fn copy_payload(&self, payload: ClipboardPayload) -> ClipboardResult<()> {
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

        self.backend.copy(payload, on_cleared)?;
        rollback.disarm();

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
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MockBackend {
        callbacks: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
        fail_next: AtomicBool,
    }

    impl std::fmt::Debug for MockBackend {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("MockBackend").finish()
        }
    }

    impl MockBackend {
        fn trigger_clear(&self, index: usize) {
            let mut guard = self.callbacks.lock().expect("mock lock");
            if index < guard.len() {
                let cb = guard.remove(index);
                cb();
            }
        }
    }

    impl ClipboardBackend for MockBackend {
        fn copy(
            &self,
            _payload: ClipboardPayload,
            on_cleared: Box<dyn FnOnce() + Send>,
        ) -> ClipboardResult<()> {
            if self.fail_next.load(Ordering::SeqCst) {
                return Err(ClipboardError::UnsupportedProtocol("mock".to_string()));
            }
            self.callbacks.lock().expect("mock lock").push(on_cleared);
            Ok(())
        }
    }

    #[test]
    fn test_copy_empty_png_and_text_rejected() {
        let backend = Arc::new(MockBackend::default());
        let manager = ClipboardManager::new(backend);

        assert!(matches!(
            manager.copy_png(Vec::new()),
            Err(ClipboardError::EmptyPayload)
        ));
        assert!(matches!(
            manager.copy_text(String::new()),
            Err(ClipboardError::EmptyPayload)
        ));
        assert!(!manager.has_clipboard_data());
    }

    #[test]
    fn test_generation_guard_prevents_stale_clear() {
        let backend = Arc::new(MockBackend::default());
        let manager = ClipboardManager::new(backend.clone());

        manager
            .copy_png(vec![0x89, b'P', b'N', b'G'])
            .expect("first copy succeeds");
        assert!(manager.has_clipboard_data());

        manager
            .copy_png(vec![0x89, b'P', b'N', b'G', 1])
            .expect("second copy succeeds");
        assert!(manager.has_clipboard_data());

        // Stale clear from first copy must not clear second copy's flag
        backend.trigger_clear(0);
        assert!(
            manager.has_clipboard_data(),
            "stale selection clear must not clear newer selection"
        );

        // Current clear from second copy clears the flag
        backend.trigger_clear(0);
        assert!(!manager.has_clipboard_data());
    }

    #[test]
    fn test_backend_error_resets_flag_only_for_current_generation() {
        let backend = Arc::new(MockBackend::default());
        backend.fail_next.store(true, Ordering::SeqCst);
        let manager = ClipboardManager::new(backend);

        let res = manager.copy_text("hello".to_string());
        assert!(matches!(res, Err(ClipboardError::UnsupportedProtocol(_))));
        assert!(!manager.has_clipboard_data());
    }

    #[test]
    fn test_error_on_second_copy_preserves_first_active_clipboard() {
        let backend = Arc::new(MockBackend::default());
        let manager = ClipboardManager::new(backend.clone());

        manager
            .copy_png(vec![0x89, b'P', b'N', b'G'])
            .expect("first copy succeeds");
        assert!(manager.has_clipboard_data());

        backend.fail_next.store(true, Ordering::SeqCst);
        let res = manager.copy_png(vec![0x89, b'P', b'N', b'G', 2]);
        assert!(matches!(res, Err(ClipboardError::UnsupportedProtocol(_))));
        assert!(
            manager.has_clipboard_data(),
            "failed second copy must not clear active first clipboard selection"
        );

        backend.trigger_clear(0);
        assert!(!manager.has_clipboard_data());
    }

    #[test]
    fn test_wl_backend_options_enable_foreground() {
        assert!(build_copy_options_foreground_enabled());
    }

    #[derive(Default)]
    struct PanicMockBackend {
        callbacks: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
        panic_next: AtomicBool,
    }

    impl std::fmt::Debug for PanicMockBackend {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("PanicMockBackend").finish()
        }
    }

    impl ClipboardBackend for PanicMockBackend {
        fn copy(
            &self,
            _payload: ClipboardPayload,
            on_cleared: Box<dyn FnOnce() + Send>,
        ) -> ClipboardResult<()> {
            if self.panic_next.swap(false, Ordering::SeqCst) {
                panic!("simulated backend panic during copy");
            }
            self.callbacks.lock().expect("mock lock").push(on_cleared);
            Ok(())
        }
    }

    #[test]
    fn test_backend_panic_does_not_leak_clipboard_state() {
        let backend = Arc::new(PanicMockBackend::default());
        backend.panic_next.store(true, Ordering::SeqCst);
        let manager = Arc::new(ClipboardManager::new(backend.clone()));

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = manager.copy_text("boom".to_string());
        }));
        assert!(res.is_err());
        assert!(
            !manager.has_clipboard_data(),
            "panic on first copy must roll back has_clipboard_data"
        );

        manager
            .copy_png(vec![0x89, b'P', b'N', b'G'])
            .expect("first healthy copy succeeds");
        assert!(manager.has_clipboard_data());

        backend.panic_next.store(true, Ordering::SeqCst);
        let res2 = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = manager.copy_png(vec![0x89, b'P', b'N', b'G', 2]);
        }));
        assert!(res2.is_err());
        assert!(
            manager.has_clipboard_data(),
            "panic on second copy must preserve first active clipboard selection"
        );

        let cb = backend.callbacks.lock().expect("mock lock").remove(0);
        cb();
        assert!(!manager.has_clipboard_data());
    }
}
