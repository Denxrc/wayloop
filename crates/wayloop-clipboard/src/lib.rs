//! Persistent Wayland clipboard ownership subsystem for Wayloop.
//!
//! Holds clipboard selections in memory via `ext-data-control-v1` / `zwlr-data-control-v1`
//! on dedicated OS threads so the daemon never blocks Tokio shutdown.

#![forbid(unsafe_code)]

pub mod error;

pub use error::{ClipboardError, ClipboardResult};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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

/// Native Wayland clipboard backend using `wl-clipboard-rs` (`ext-data-control-v1` / `zwlr-data-control-v1`).
#[derive(Debug, Default)]
pub struct WlClipboardBackend;

impl WlClipboardBackend {
    /// Creates a new native Wayland clipboard backend.
    pub fn new() -> Self {
        Self
    }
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

        let mut opts = Options::new();
        opts.clipboard(ClipboardType::Regular)
            .serve_requests(ServeRequests::Unlimited);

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

/// Manages persistent Wayland clipboard ownership and generation-safe status tracking.
#[derive(Debug)]
pub struct ClipboardManager {
    backend: Arc<dyn ClipboardBackend>,
    has_data: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
}

impl ClipboardManager {
    /// Creates a new `ClipboardManager` with the specified backend.
    pub fn new(backend: Arc<dyn ClipboardBackend>) -> Self {
        Self {
            backend,
            has_data: Arc::new(AtomicBool::new(false)),
            generation: Arc::new(AtomicU64::new(0)),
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

        let my_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.has_data.store(true, Ordering::Release);

        let has_data = Arc::clone(&self.has_data);
        let generation = Arc::clone(&self.generation);
        let on_cleared = Box::new(move || {
            if generation.load(Ordering::SeqCst) == my_gen {
                has_data.store(false, Ordering::Release);
            }
        });

        if let Err(err) = self.backend.copy(payload, on_cleared) {
            if self.generation.load(Ordering::SeqCst) == my_gen {
                self.has_data.store(false, Ordering::Release);
            }
            return Err(err);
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
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::sync::Mutex;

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
}
