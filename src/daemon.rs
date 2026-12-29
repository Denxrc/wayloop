//! Wayloop background daemon: exclusive flock locking, 0600 socket, SO_PEERCRED,
//! persistent Wayland clipboard ownership, and isolated action dispatch.

mod actions;
mod dispatch;
#[cfg(feature = "local-ocr")]
mod ocr_runner;
mod socket;
mod spawner;

use dispatch::accept_loop;
#[cfg(feature = "local-ocr")]
pub(super) use ocr_runner::{MAX_INFLIGHT_OCR_TASKS, OcrRunner, SubprocessOcrRunner};
use socket::wait_for_os_signals;
pub use socket::{acquire_daemon_lock, bind_secure_socket, check_peer_credentials};
pub use spawner::{OverlaySpawner, SelfExeOverlaySpawner};

use crate::notify::Notifier;
use crate::overlay_mgr::{OverlayManager, UiProcessManager};
use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::{Mutex as AsyncMutex, Semaphore, broadcast};
use tracing::{debug, info, warn};
use wayloop_clipboard::{
    ClipboardBackend, ClipboardHistory, ClipboardManager, WlClipboardBackend,
    spawn_clipboard_watcher,
};
use wayloop_core::{
    ClipboardConfig, Config, Messages, default_lock_path, default_socket_path,
    ensure_default_config_exists, get_messages,
};
#[cfg(feature = "google-lens")]
use wayloop_providers::{BrowserLauncher, XdgOpenLauncher};

/// Timeout for reading/writing control IPC frames (seconds).
pub(super) const CLIENT_IO_TIMEOUT: Duration = Duration::from_secs(5);

/// Timeout for reading binary PNG crop payloads (seconds).
pub(super) const BINARY_READ_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum number of concurrent IPC client connections accepted by the daemon.
pub(super) const MAX_CONCURRENT_IPC_CONNECTIONS: usize = 32;

/// Maximum number of concurrent crop action tasks holding PNG payloads in memory.
pub(super) const MAX_INFLIGHT_CROP_TASKS: usize = 4;

/// Maximum number of concurrent visual search trampoline sessions waiting on the browser.
#[cfg(feature = "google-lens")]
pub(super) const MAX_INFLIGHT_LENS_SESSIONS: usize = 4;

/// Maximum time to wait for in-flight crop tasks to finish during graceful shutdown.
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(3);

/// Cached filesystem metadata `(mtime, len)` used to skip redundant config reloads.
pub(super) type ConfigMeta = (Option<SystemTime>, u64);

pub(super) fn read_config_meta(path: &Path) -> Option<ConfigMeta> {
    fs::metadata(path)
        .ok()
        .map(|m| (m.modified().ok(), m.len()))
}

/// Shared runtime state held by the background daemon across client tasks.
pub(super) struct DaemonState {
    pub(super) start_time: Instant,
    pub(super) config: RwLock<Config>,
    pub(super) config_path: Option<PathBuf>,
    pub(super) config_reload_lock: AsyncMutex<()>,
    pub(super) last_config_meta: Mutex<Option<ConfigMeta>>,
    pub(super) clipboard: Arc<ClipboardManager>,
    dbus_conn: crate::notify::SharedDbusConnection,
    pub(super) ui_mgr: Arc<UiProcessManager>,
    pub(super) overlay_spawner: Arc<dyn OverlaySpawner>,
    pub(super) reload_config_from_disk: bool,
    ipc_semaphore: Arc<Semaphore>,
    pub(super) crop_semaphore: Arc<Semaphore>,
    #[cfg(feature = "google-lens")]
    pub(super) lens_semaphore: Arc<Semaphore>,
    #[cfg(feature = "google-lens")]
    browser_launcher: Arc<dyn BrowserLauncher>,
    #[cfg(feature = "local-ocr")]
    pub(super) ocr_semaphore: Arc<Semaphore>,
    #[cfg(feature = "local-ocr")]
    pub(super) ocr_runner: Arc<dyn OcrRunner>,
    shutting_down: AtomicBool,
    pub(super) shutdown_tx: broadcast::Sender<()>,
}

impl DaemonState {
    pub(super) fn current_config(&self) -> Config {
        match self.config.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => {
                warn!("Recovering poisoned daemon config read lock");
                poisoned.into_inner().clone()
            }
        }
    }

    fn set_config(&self, next: Config) {
        match self.config.write() {
            Ok(mut guard) => *guard = next,
            Err(poisoned) => {
                warn!("Recovering poisoned daemon config write lock");
                *poisoned.into_inner() = next;
            }
        }
    }

    pub(super) fn last_config_meta(&self) -> Option<ConfigMeta> {
        match self.last_config_meta.lock() {
            Ok(guard) => *guard,
            Err(poisoned) => *poisoned.into_inner(),
        }
    }

    pub(super) fn set_last_config_meta(&self, meta: Option<ConfigMeta>) {
        match self.last_config_meta.lock() {
            Ok(mut guard) => *guard = meta,
            Err(poisoned) => *poisoned.into_inner() = meta,
        }
    }

    fn notifier_and_messages(&self) -> (Notifier, &'static Messages) {
        let cfg = self.current_config();
        let lang = cfg.general.resolved_language();
        (
            Notifier::with_shared_connection(cfg.notifications, lang, self.dbus_conn.clone()),
            get_messages(lang),
        )
    }
}

/// Runs the background daemon process.
pub async fn run_daemon() -> Result<()> {
    let default_lang = Config::default().general.resolved_language();
    match ensure_default_config_exists(default_lang) {
        Ok(Some(created_path)) => {
            info!(
                path = ?created_path,
                "{}",
                get_messages(default_lang).config_created
            );
        }
        Ok(None) => {}
        Err(err) => {
            warn!(
                error = %err,
                "Failed to auto-create default config.toml; continuing with defaults"
            );
        }
    }

    let config = Config::load().map_err(|err| {
        anyhow::anyhow!("{}: {}", get_messages(default_lang).config_load_error, err)
    })?;
    let lock_path = default_lock_path();
    let sock_path = default_socket_path();
    let clipboard_backend: Arc<dyn ClipboardBackend> = Arc::new(WlClipboardBackend::new());
    let overlay_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    let clip_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));

    run_daemon_internal(
        &config,
        &lock_path,
        &sock_path,
        clipboard_backend,
        None,
        ClipboardConfig::default_history_path(),
        overlay_mgr,
        clip_mgr,
        Arc::new(SelfExeOverlaySpawner),
        Config::default_config_path(),
        true,
        true,
        #[cfg(feature = "google-lens")]
        Arc::new(XdgOpenLauncher),
        #[cfg(feature = "local-ocr")]
        Arc::new(SubprocessOcrRunner),
    )
    .await
}

/// Runs the daemon with an injected clipboard backend (enables deterministic integration tests).
pub async fn run_daemon_with_backend(
    config: &Config,
    lock_path: &Path,
    sock_path: &Path,
    clipboard_backend: Arc<dyn ClipboardBackend>,
) -> Result<()> {
    let overlay_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    run_daemon_with_parts(config, lock_path, sock_path, clipboard_backend, overlay_mgr).await
}

/// Runs the daemon with injected clipboard backend and overlay manager (for integration tests).
pub async fn run_daemon_with_parts(
    config: &Config,
    lock_path: &Path,
    sock_path: &Path,
    clipboard_backend: Arc<dyn ClipboardBackend>,
    overlay_mgr: Arc<OverlayManager>,
) -> Result<()> {
    run_daemon_with_spawner(
        config,
        lock_path,
        sock_path,
        clipboard_backend,
        overlay_mgr,
        Arc::new(SelfExeOverlaySpawner),
    )
    .await
}

/// Runs the daemon with injected clipboard backend, overlay manager, and overlay spawner.
pub async fn run_daemon_with_spawner(
    config: &Config,
    lock_path: &Path,
    sock_path: &Path,
    clipboard_backend: Arc<dyn ClipboardBackend>,
    overlay_mgr: Arc<OverlayManager>,
    overlay_spawner: Arc<dyn OverlaySpawner>,
) -> Result<()> {
    let clip_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    run_daemon_internal(
        config,
        lock_path,
        sock_path,
        clipboard_backend,
        None,
        None,
        overlay_mgr,
        clip_mgr,
        overlay_spawner,
        None,
        false,
        false,
        #[cfg(feature = "google-lens")]
        Arc::new(XdgOpenLauncher),
        #[cfg(feature = "local-ocr")]
        Arc::new(SubprocessOcrRunner),
    )
    .await
}

/// Runs the daemon with full dependency injection for deterministic integration tests.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_daemon_for_test(
    config: &Config,
    lock_path: &Path,
    sock_path: &Path,
    clipboard_backend: Arc<dyn ClipboardBackend>,
    history: Option<Arc<ClipboardHistory>>,
    overlay_mgr: Arc<OverlayManager>,
    clip_mgr: Arc<OverlayManager>,
    overlay_spawner: Arc<dyn OverlaySpawner>,
    config_path: Option<PathBuf>,
) -> Result<()> {
    run_daemon_internal(
        config,
        lock_path,
        sock_path,
        clipboard_backend,
        history,
        None,
        overlay_mgr,
        clip_mgr,
        overlay_spawner,
        config_path,
        false,
        false,
        #[cfg(feature = "google-lens")]
        Arc::new(XdgOpenLauncher),
        #[cfg(feature = "local-ocr")]
        Arc::new(SubprocessOcrRunner),
    )
    .await
}

/// Runs the daemon with full dependency injection plus a custom `BrowserLauncher` for tests.
#[cfg(all(test, feature = "google-lens"))]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_daemon_with_launcher_for_test(
    config: &Config,
    lock_path: &Path,
    sock_path: &Path,
    clipboard_backend: Arc<dyn ClipboardBackend>,
    history: Option<Arc<ClipboardHistory>>,
    overlay_mgr: Arc<OverlayManager>,
    clip_mgr: Arc<OverlayManager>,
    overlay_spawner: Arc<dyn OverlaySpawner>,
    config_path: Option<PathBuf>,
    browser_launcher: Arc<dyn BrowserLauncher>,
) -> Result<()> {
    run_daemon_internal(
        config,
        lock_path,
        sock_path,
        clipboard_backend,
        history,
        None,
        overlay_mgr,
        clip_mgr,
        overlay_spawner,
        config_path,
        false,
        false,
        browser_launcher,
        #[cfg(feature = "local-ocr")]
        Arc::new(SubprocessOcrRunner),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_daemon_internal(
    config: &Config,
    lock_path: &Path,
    sock_path: &Path,
    clipboard_backend: Arc<dyn ClipboardBackend>,
    injected_history: Option<Arc<ClipboardHistory>>,
    history_path: Option<PathBuf>,
    overlay_mgr: Arc<OverlayManager>,
    clip_mgr: Arc<OverlayManager>,
    overlay_spawner: Arc<dyn OverlaySpawner>,
    config_path: Option<PathBuf>,
    reload_config_from_disk: bool,
    start_watcher: bool,
    #[cfg(feature = "google-lens")] browser_launcher: Arc<dyn BrowserLauncher>,
    #[cfg(feature = "local-ocr")] ocr_runner: Arc<dyn OcrRunner>,
) -> Result<()> {
    let lang = config.general.resolved_language();
    let messages = get_messages(lang);

    info!(
        version = env!("CARGO_PKG_VERSION"),
        lock_path = ?lock_path,
        sock_path = ?sock_path,
        "{}",
        messages.daemon_initializing
    );

    // 1. Attempt to acquire exclusive flock lock
    let _lock_file = match acquire_daemon_lock(lock_path)? {
        Some(file) => file,
        None => {
            info!("{}", messages.daemon_already_running);
            return Ok(());
        }
    };

    // 2. Bind secure Unix domain socket (mode 0600)
    let listener = bind_secure_socket(sock_path).await?;

    // 3. Daemon runtime state
    let history = injected_history.unwrap_or_else(|| {
        Arc::new(ClipboardHistory::new(
            config.clipboard.clone(),
            history_path,
        ))
    });
    let clipboard = Arc::new(ClipboardManager::with_history(
        clipboard_backend,
        Arc::clone(&history),
    ));
    let watcher = if start_watcher {
        match spawn_clipboard_watcher(history) {
            Ok(handle) => Some(handle),
            Err(err) => {
                warn!(error = %err, "Failed to start background clipboard watcher thread");
                None
            }
        }
    } else {
        None
    };

    let (shutdown_tx, mut shutdown_rx) = broadcast::channel::<()>(1);

    let initial_meta = config_path.as_deref().and_then(read_config_meta);
    let ui_mgr = Arc::new(UiProcessManager::new(
        Arc::clone(&overlay_mgr),
        Arc::clone(&clip_mgr),
    ));
    let state = Arc::new(DaemonState {
        start_time: Instant::now(),
        config: RwLock::new(config.clone()),
        config_path,
        config_reload_lock: AsyncMutex::new(()),
        last_config_meta: Mutex::new(initial_meta),
        clipboard,
        dbus_conn: crate::notify::new_shared_connection(),
        ui_mgr: Arc::clone(&ui_mgr),
        overlay_spawner,
        reload_config_from_disk,
        ipc_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_IPC_CONNECTIONS)),
        crop_semaphore: Arc::new(Semaphore::new(MAX_INFLIGHT_CROP_TASKS)),
        #[cfg(feature = "google-lens")]
        lens_semaphore: Arc::new(Semaphore::new(MAX_INFLIGHT_LENS_SESSIONS)),
        #[cfg(feature = "google-lens")]
        browser_launcher,
        #[cfg(feature = "local-ocr")]
        ocr_semaphore: Arc::new(Semaphore::new(MAX_INFLIGHT_OCR_TASKS)),
        #[cfg(feature = "local-ocr")]
        ocr_runner,
        shutting_down: AtomicBool::new(false),
        shutdown_tx,
    });

    info!(socket = ?sock_path, "{}", messages.daemon_listening);

    // 4. Main accept loop with signal handling
    tokio::select! {
        _ = accept_loop(listener, Arc::clone(&state)) => {},
        _ = wait_for_os_signals() => {
            info!("{}", messages.daemon_signal_shutdown);
        },
        _ = shutdown_rx.recv() => {
            info!("{}", messages.daemon_ipc_shutdown);
        }
    }

    // 5. Signal shutdown to all active background workers (e.g. visual search trampolines),
    // stop watcher, terminate active UI children, drain in-flight crop tasks, and clean up socket.
    state.shutting_down.store(true, Ordering::Release);
    state.ui_mgr.mark_shutting_down();
    let _ = state.shutdown_tx.send(());
    if let Some(handle) = watcher {
        handle.stop();
    }
    let grace_ms = state.current_config().security.overlay_kill_grace_ms;
    ui_mgr.shutdown_active(grace_ms).await;

    let drain_start = Instant::now();
    if tokio::time::timeout(
        SHUTDOWN_DRAIN_TIMEOUT,
        state
            .crop_semaphore
            .acquire_many(MAX_INFLIGHT_CROP_TASKS as u32),
    )
    .await
    .is_err()
    {
        warn!("Timed out waiting for in-flight crop tasks to drain during shutdown");
    }

    #[cfg(feature = "google-lens")]
    {
        let remaining = SHUTDOWN_DRAIN_TIMEOUT.saturating_sub(drain_start.elapsed());
        if tokio::time::timeout(
            remaining,
            state
                .lens_semaphore
                .acquire_many(MAX_INFLIGHT_LENS_SESSIONS as u32),
        )
        .await
        .is_err()
        {
            warn!(
                "Timed out waiting for in-flight visual search sessions to drain during shutdown"
            );
        }
    }
    #[cfg(feature = "local-ocr")]
    {
        let remaining = SHUTDOWN_DRAIN_TIMEOUT.saturating_sub(drain_start.elapsed());
        if tokio::time::timeout(
            remaining,
            state
                .ocr_semaphore
                .acquire_many(MAX_INFLIGHT_OCR_TASKS as u32),
        )
        .await
        .is_err()
        {
            warn!("Timed out waiting for in-flight OCR tasks to drain during shutdown");
        }
    }
    #[cfg(not(any(feature = "google-lens", feature = "local-ocr")))]
    let _ = drain_start;

    if sock_path.exists() {
        let _ = fs::remove_file(sock_path);
        debug!("Removed socket file {:?}", sock_path);
    }

    info!("{}", messages.daemon_stopped);
    Ok(())
}

#[cfg(test)]
#[path = "daemon_test.rs"]
mod tests;
