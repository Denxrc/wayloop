//! Wayloop background daemon: exclusive flock locking, 0600 socket, SO_PEERCRED,
//! persistent Wayland clipboard ownership, and isolated action dispatch.

use crate::notify::Notifier;
use crate::overlay_mgr::{OverlayCancelOutcome, OverlayManager};
use anyhow::{Context, Result};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::process::{Child, Command};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast};
use tracing::{debug, error, info, warn};
use wayloop_clipboard::{
    ClipboardBackend, ClipboardError, ClipboardHistory, ClipboardManager, WlClipboardBackend,
    spawn_clipboard_watcher,
};
use wayloop_core::{
    CaptureAction, CaptureMode, ClipboardConfig, Config, DaemonStatus, FRAME_HEADER_LEN,
    IpcMessage, IpcResponse, Messages, decode_ipc_payload, default_lock_path, default_socket_path,
    encode_ipc_frame, ensure_default_config_exists, get_messages, is_valid_png_header,
    save_image_atomically,
};
#[cfg(feature = "google-lens")]
use wayloop_providers::{
    AllowlistHint, BrowserLauncher, ProviderError, VisualSearchProvider, XdgOpenLauncher,
};

/// Timeout for reading/writing control IPC frames (seconds).
const CLIENT_IO_TIMEOUT: Duration = Duration::from_secs(5);

/// Timeout for reading binary PNG crop payloads (seconds).
const BINARY_READ_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum number of concurrent IPC client connections accepted by the daemon.
const MAX_CONCURRENT_IPC_CONNECTIONS: usize = 32;

/// Maximum number of concurrent crop action tasks holding PNG payloads in memory.
const MAX_INFLIGHT_CROP_TASKS: usize = 4;

/// Maximum number of concurrent visual search trampoline sessions waiting on the browser.
#[cfg(feature = "google-lens")]
const MAX_INFLIGHT_LENS_SESSIONS: usize = 4;

/// Maximum time to wait for in-flight crop tasks to finish during graceful shutdown.
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(3);

/// Abstraction for spawning the short-lived interactive overlay child process.
pub trait OverlaySpawner: Send + Sync + std::fmt::Debug {
    /// Spawns an overlay process forwarding only explicit CLI overrides so `__overlay` reads fresh config defaults.
    fn spawn_overlay(
        &self,
        mode: Option<CaptureMode>,
        action: Option<CaptureAction>,
        show_toolbar: Option<bool>,
    ) -> Result<Child>;

    /// Spawns the short-lived interactive clipboard history picker (`wayloop __clip`).
    fn spawn_clip_picker(&self) -> Result<Child> {
        anyhow::bail!("Clipboard picker spawner is not configured")
    }
}

/// Default spawner invoking the current `wayloop` binary with hidden `__overlay` subcommand.
#[derive(Debug, Default)]
pub struct SelfExeOverlaySpawner;

impl OverlaySpawner for SelfExeOverlaySpawner {
    fn spawn_overlay(
        &self,
        mode: Option<CaptureMode>,
        action: Option<CaptureAction>,
        show_toolbar: Option<bool>,
    ) -> Result<Child> {
        let exe = std::env::current_exe()
            .context("Failed to resolve current executable path for overlay spawn")?;

        let mut cmd = Command::new(exe);
        cmd.arg("__overlay");

        if let Some(mode) = mode {
            let mode_arg = match mode {
                CaptureMode::Rect => "rect",
                CaptureMode::Lasso => "lasso",
                CaptureMode::Smart => "smart",
                CaptureMode::Cutout => "cutout",
                CaptureMode::Ellipse => "ellipse",
                CaptureMode::Rounded => "rounded",
                CaptureMode::Full => "full",
            };
            cmd.arg("--mode").arg(mode_arg);
        }

        if let Some(action) = action {
            let action_arg = match action {
                CaptureAction::Copy => "copy",
                CaptureAction::Save => "save",
                CaptureAction::Both => "both",
                CaptureAction::Lens => "lens",
                CaptureAction::Ai => "ai",
            };
            cmd.arg("--action").arg(action_arg);
        }

        if show_toolbar == Some(false) {
            cmd.arg("--no-toolbar");
        }
        cmd.stdin(Stdio::null());

        cmd.spawn()
            .context("Failed to spawn 'wayloop __overlay' child process")
    }

    fn spawn_clip_picker(&self) -> Result<Child> {
        let exe = std::env::current_exe()
            .context("Failed to resolve current executable path for clip picker spawn")?;

        let mut cmd = Command::new(exe);
        cmd.arg("__clip").stdin(Stdio::null());
        cmd.spawn()
            .context("Failed to spawn 'wayloop __clip' child process")
    }
}

/// Shared runtime state held by the background daemon across client tasks.
struct DaemonState {
    start_time: Instant,
    config: RwLock<Config>,
    config_path: Option<PathBuf>,
    clipboard: Arc<ClipboardManager>,
    dbus_conn: crate::notify::SharedDbusConnection,
    overlay_mgr: Arc<OverlayManager>,
    clip_mgr: Arc<OverlayManager>,
    overlay_spawner: Arc<dyn OverlaySpawner>,
    reload_config_from_disk: bool,
    ipc_semaphore: Arc<Semaphore>,
    crop_semaphore: Arc<Semaphore>,
    #[cfg(feature = "google-lens")]
    lens_semaphore: Arc<Semaphore>,
    #[cfg(feature = "google-lens")]
    browser_launcher: Arc<dyn BrowserLauncher>,
    shutting_down: AtomicBool,
    shutdown_tx: broadcast::Sender<()>,
}

impl DaemonState {
    fn current_config(&self) -> Config {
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

    let config = Config::load_or_default();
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
    )
    .await
}

/// Runs the daemon with explicitly specified paths (useful for tests and custom configs).
pub async fn run_daemon_with_paths(
    config: &Config,
    lock_path: &Path,
    sock_path: &Path,
) -> Result<()> {
    let clipboard_backend: Arc<dyn ClipboardBackend> = Arc::new(WlClipboardBackend::new());
    run_daemon_with_backend(config, lock_path, sock_path, clipboard_backend).await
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

    let state = Arc::new(DaemonState {
        start_time: Instant::now(),
        config: RwLock::new(config.clone()),
        config_path,
        clipboard,
        dbus_conn: crate::notify::new_shared_connection(),
        overlay_mgr: Arc::clone(&overlay_mgr),
        clip_mgr: Arc::clone(&clip_mgr),
        overlay_spawner,
        reload_config_from_disk,
        ipc_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_IPC_CONNECTIONS)),
        crop_semaphore: Arc::new(Semaphore::new(MAX_INFLIGHT_CROP_TASKS)),
        #[cfg(feature = "google-lens")]
        lens_semaphore: Arc::new(Semaphore::new(MAX_INFLIGHT_LENS_SESSIONS)),
        #[cfg(feature = "google-lens")]
        browser_launcher,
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
    let _ = state.shutdown_tx.send(());
    if let Some(handle) = watcher {
        handle.stop();
    }
    let grace_ms = state.current_config().security.overlay_kill_grace_ms;
    overlay_mgr.shutdown_active(grace_ms).await;
    clip_mgr.shutdown_active(grace_ms).await;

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

    if sock_path.exists() {
        let _ = fs::remove_file(sock_path);
        debug!("Removed socket file {:?}", sock_path);
    }

    info!("{}", messages.daemon_stopped);
    Ok(())
}

/// Loop accepting incoming client connections on the Unix domain socket.
async fn accept_loop(listener: UnixListener, state: Arc<DaemonState>) {
    loop {
        let Ok(conn_permit) = Arc::clone(&state.ipc_semaphore).acquire_owned().await else {
            break;
        };

        match listener.accept().await {
            Ok((stream, _)) => {
                let conn_state = Arc::clone(&state);
                tokio::spawn(async move {
                    let _permit = conn_permit;
                    if let Err(err) = handle_client(stream, conn_state).await {
                        warn!(error = %err, "Error processing IPC client connection");
                    }
                });
            }
            Err(err) => {
                drop(conn_permit);
                error!(error = %err, "Error accepting connection on daemon Unix socket");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// Handles a single IPC client connection with SO_PEERCRED authentication.
async fn handle_client(mut stream: UnixStream, state: Arc<DaemonState>) -> Result<()> {
    // 1. Verify caller UID via SO_PEERCRED syscall (rustix)
    check_peer_credentials(&stream)?;

    // 2. Read 4-byte frame length header with timeout
    let mut header = [0u8; FRAME_HEADER_LEN];
    tokio::time::timeout(CLIENT_IO_TIMEOUT, stream.read_exact(&mut header))
        .await
        .context("Client IPC request timed out")?
        .context("Failed to read IPC frame header")?;

    let cfg = state.current_config();
    let max_payload_bytes = cfg.security.effective_max_ipc_payload_bytes();
    let grace_ms = cfg.security.overlay_kill_grace_ms;
    let (notifier, messages) = state.notifier_and_messages();

    let payload_len = u32::from_be_bytes(header);
    if payload_len > max_payload_bytes {
        let localized = format!(
            "{} ({} > {})",
            messages.ipc_frame_too_large, payload_len, max_payload_bytes
        );
        send_response(
            &mut stream,
            &IpcResponse::Error {
                message: localized.clone(),
            },
        )
        .await?;
        anyhow::bail!(localized);
    }

    // 3. Read JSON frame body
    let mut payload = vec![0u8; payload_len as usize];
    tokio::time::timeout(CLIENT_IO_TIMEOUT, stream.read_exact(&mut payload))
        .await
        .context("Timeout reading IPC message body")?
        .context("Failed to read IPC message body")?;

    let message: IpcMessage =
        decode_ipc_payload(&payload).context("Failed to decode IPC message")?;

    debug!(message = ?message, "Received IPC message");

    // 4. Dispatch request and build response (+ optional binary tail for ClipPreview)
    let (response, binary_tail, should_shutdown) = match message {
        IpcMessage::StatusRequest => {
            let overlay_active = state.overlay_mgr.refresh_active().await;
            let clip_picker_active = state.clip_mgr.refresh_active().await;
            let status = DaemonStatus {
                pid: std::process::id(),
                overlay_active,
                has_clipboard_data: state.clipboard.has_clipboard_data(),
                uptime_secs: state.start_time.elapsed().as_secs(),
                clip_history_len: state.clipboard.history().len(),
                clip_picker_active,
            };
            (IpcResponse::StatusInfo(status), None, false)
        }
        IpcMessage::StopRequest => {
            info!("{}", messages.daemon_ipc_shutdown);
            (
                IpcResponse::Ok {
                    state: "daemon_stopping".to_string(),
                },
                None,
                true,
            )
        }
        IpcMessage::TriggerCapture {
            mode,
            action,
            show_toolbar,
        } => {
            debug!(
                mode = ?mode,
                action = ?action,
                show_toolbar = ?show_toolbar,
                "Processing capture trigger request"
            );
            match state.overlay_mgr.cancel_active(grace_ms).await {
                OverlayCancelOutcome::CancelledGracefully | OverlayCancelOutcome::ForceKilled => {
                    info!("{}", messages.overlay_cancelled);
                    (
                        IpcResponse::Ok {
                            state: "overlay_cancelled".to_string(),
                        },
                        None,
                        false,
                    )
                }
                OverlayCancelOutcome::AlreadyExited | OverlayCancelOutcome::NotActive => {
                    // Ensure clipboard picker is closed before mapping an exclusive overlay surface.
                    let _ = state.clip_mgr.cancel_active(grace_ms).await;
                    match state
                        .overlay_spawner
                        .spawn_overlay(mode, action, show_toolbar)
                    {
                        Ok(child) => {
                            if state.overlay_mgr.register_child(child).await {
                                info!(
                                    mode = ?mode,
                                    action = ?action,
                                    show_toolbar = ?show_toolbar,
                                    "{}",
                                    messages.overlay_started
                                );
                                (
                                    IpcResponse::Ok {
                                        state: "overlay_started".to_string(),
                                    },
                                    None,
                                    false,
                                )
                            } else {
                                info!("{}", messages.overlay_cancelled);
                                (
                                    IpcResponse::Ok {
                                        state: "overlay_cancelled".to_string(),
                                    },
                                    None,
                                    false,
                                )
                            }
                        }
                        Err(err) => {
                            error!(error = %err, "{}", messages.overlay_spawn_failed);
                            notifier.notify_error(messages.overlay_spawn_failed).await;
                            (
                                IpcResponse::Error {
                                    message: messages.overlay_spawn_failed.to_string(),
                                },
                                None,
                                false,
                            )
                        }
                    }
                }
            }
        }
        IpcMessage::SubmitCrop {
            action,
            width,
            height,
            byte_len,
        } => {
            let (resp, shutdown) = handle_submit_crop(
                &mut stream,
                &state,
                max_payload_bytes,
                messages,
                action,
                width,
                height,
                byte_len,
            )
            .await?;
            (resp, None, shutdown)
        }
        IpcMessage::OpenClipboardPicker => match state.clip_mgr.cancel_active(grace_ms).await {
            OverlayCancelOutcome::CancelledGracefully | OverlayCancelOutcome::ForceKilled => {
                info!("{}", messages.clip_picker_cancelled);
                (
                    IpcResponse::Ok {
                        state: "clip_picker_cancelled".to_string(),
                    },
                    None,
                    false,
                )
            }
            OverlayCancelOutcome::AlreadyExited | OverlayCancelOutcome::NotActive => {
                let _ = state.overlay_mgr.cancel_active(grace_ms).await;
                match state.overlay_spawner.spawn_clip_picker() {
                    Ok(child) => {
                        if state.clip_mgr.register_child(child).await {
                            info!("{}", messages.clip_picker_started);
                            (
                                IpcResponse::Ok {
                                    state: "clip_picker_started".to_string(),
                                },
                                None,
                                false,
                            )
                        } else {
                            info!("{}", messages.clip_picker_cancelled);
                            (
                                IpcResponse::Ok {
                                    state: "clip_picker_cancelled".to_string(),
                                },
                                None,
                                false,
                            )
                        }
                    }
                    Err(err) => {
                        error!(error = %err, "{}", messages.clip_picker_spawn_failed);
                        notifier
                            .notify_error(messages.clip_picker_spawn_failed)
                            .await;
                        (
                            IpcResponse::Error {
                                message: messages.clip_picker_spawn_failed.to_string(),
                            },
                            None,
                            false,
                        )
                    }
                }
            }
        },
        IpcMessage::ClipList { limit } => {
            let snap = state.clipboard.history().list(limit);
            (
                IpcResponse::ClipList {
                    entries: snap.entries,
                    total_bytes: snap.total_bytes,
                    max_memory_bytes: snap.max_memory_bytes,
                    persist: snap.persist,
                    enabled: snap.enabled,
                },
                None,
                false,
            )
        }
        IpcMessage::ClipGetPreview { id, max_dim } => {
            let history = state.clipboard.history();
            let res =
                tokio::task::spawn_blocking(move || history.get_preview_png(id, max_dim)).await;
            match res {
                Ok(Ok((width, height, bytes))) => match u32::try_from(bytes.len()) {
                    Ok(byte_len) if byte_len > 0 && byte_len <= max_payload_bytes => (
                        IpcResponse::ClipPreview {
                            id,
                            width,
                            height,
                            byte_len,
                        },
                        Some(bytes),
                        false,
                    ),
                    _ => (
                        IpcResponse::Error {
                            message: messages.ipc_payload_too_large_prefix.to_string(),
                        },
                        None,
                        false,
                    ),
                },
                Ok(Err(ClipboardError::EntryNotFound(_))) => (
                    IpcResponse::Error {
                        message: messages.clip_not_found.to_string(),
                    },
                    None,
                    false,
                ),
                Ok(Err(err)) => (
                    IpcResponse::Error {
                        message: err.to_string(),
                    },
                    None,
                    false,
                ),
                Err(err) => (
                    IpcResponse::Error {
                        message: format!("{}: {}", messages.notify_internal_task_error, err),
                    },
                    None,
                    false,
                ),
            }
        }
        IpcMessage::ClipSelect { id } => {
            let clipboard = Arc::clone(&state.clipboard);
            let res = tokio::task::spawn_blocking(move || clipboard.select_from_history(id)).await;
            match res {
                Ok(Ok(())) => (
                    IpcResponse::Ok {
                        state: "clip_selected".to_string(),
                    },
                    None,
                    false,
                ),
                Ok(Err(ClipboardError::EntryNotFound(_))) => (
                    IpcResponse::Error {
                        message: messages.clip_not_found.to_string(),
                    },
                    None,
                    false,
                ),
                Ok(Err(err)) => (
                    IpcResponse::Error {
                        message: err.to_string(),
                    },
                    None,
                    false,
                ),
                Err(err) => (
                    IpcResponse::Error {
                        message: format!("{}: {}", messages.notify_internal_task_error, err),
                    },
                    None,
                    false,
                ),
            }
        }
        IpcMessage::ClipDelete { id } => {
            let history = Arc::clone(&state.clipboard.history());
            match tokio::task::spawn_blocking(move || history.delete(id)).await {
                Ok(true) => (
                    IpcResponse::Ok {
                        state: "clip_deleted".to_string(),
                    },
                    None,
                    false,
                ),
                Ok(false) => (
                    IpcResponse::Error {
                        message: messages.clip_not_found.to_string(),
                    },
                    None,
                    false,
                ),
                Err(err) => (
                    IpcResponse::Error {
                        message: format!("{}: {}", messages.notify_internal_task_error, err),
                    },
                    None,
                    false,
                ),
            }
        }
        IpcMessage::ClipSetPin { id, pinned } => {
            let history = Arc::clone(&state.clipboard.history());
            match tokio::task::spawn_blocking(move || history.set_pin(id, pinned)).await {
                Ok(true) => {
                    let state_str = if pinned {
                        "clip_pinned"
                    } else {
                        "clip_unpinned"
                    };
                    (
                        IpcResponse::Ok {
                            state: state_str.to_string(),
                        },
                        None,
                        false,
                    )
                }
                Ok(false) => (
                    IpcResponse::Error {
                        message: messages.clip_not_found.to_string(),
                    },
                    None,
                    false,
                ),
                Err(err) => (
                    IpcResponse::Error {
                        message: format!("{}: {}", messages.notify_internal_task_error, err),
                    },
                    None,
                    false,
                ),
            }
        }
        IpcMessage::ClipClear { include_pinned } => {
            let clipboard = Arc::clone(&state.clipboard);
            match tokio::task::spawn_blocking(move || {
                let removed = clipboard.history().clear(include_pinned);
                let clear_err = if include_pinned {
                    clipboard.clear_clipboard().err()
                } else {
                    None
                };
                (removed, clear_err)
            })
            .await
            {
                Ok((removed, clear_err)) => {
                    debug!(removed, include_pinned, "Cleared clipboard history");
                    if let Some(err) = clear_err {
                        warn!(error = %err, "Failed clearing active Wayland selection during clip clear");
                    }
                    (
                        IpcResponse::Ok {
                            state: "clip_cleared".to_string(),
                        },
                        None,
                        false,
                    )
                }
                Err(err) => {
                    warn!(error = %err, "Clipboard clear worker failed");
                    (
                        IpcResponse::Error {
                            message: format!("{}: {}", messages.notify_internal_task_error, err),
                        },
                        None,
                        false,
                    )
                }
            }
        }
        IpcMessage::ReloadConfig => {
            let config_path = state.config_path.clone();
            let reload_from_disk = state.reload_config_from_disk;
            let fallback_cfg = if config_path.is_none() && !reload_from_disk {
                Some(state.current_config())
            } else {
                None
            };
            let history = Arc::clone(&state.clipboard.history());

            match tokio::task::spawn_blocking(move || -> wayloop_core::CoreResult<Config> {
                let fresh = if let Some(path) = config_path {
                    if path.exists() {
                        Config::load_from_path(&path)?
                    } else {
                        Config::default()
                    }
                } else if reload_from_disk {
                    Config::load()?
                } else {
                    fallback_cfg.unwrap_or_default()
                };
                history.update_config(fresh.clipboard.clone());
                Ok(fresh)
            })
            .await
            {
                Ok(Ok(fresh)) => {
                    let next_lang = fresh.general.resolved_language();
                    state.set_config(fresh);
                    info!("{}", get_messages(next_lang).config_reloaded);
                    (
                        IpcResponse::Ok {
                            state: "config_reloaded".to_string(),
                        },
                        None,
                        false,
                    )
                }
                Ok(Err(err)) => {
                    error!(error = %err, "{}", messages.config_load_error);
                    (
                        IpcResponse::Error {
                            message: format!("{}: {}", messages.config_load_error, err),
                        },
                        None,
                        false,
                    )
                }
                Err(err) => {
                    error!(error = %err, "{}", messages.notify_internal_task_error);
                    (
                        IpcResponse::Error {
                            message: format!("{}: {}", messages.notify_internal_task_error, err),
                        },
                        None,
                        false,
                    )
                }
            }
        }
    };

    // 5. Send encoded response (+ optional PNG preview tail) back to client
    send_response(&mut stream, &response).await?;
    if let Some(tail) = binary_tail {
        tokio::time::timeout(BINARY_READ_TIMEOUT, stream.write_all(&tail))
            .await
            .context("Timeout writing ClipPreview PNG payload")?
            .context("Failed to write ClipPreview PNG payload")?;
    }

    if should_shutdown {
        let _ = stream.shutdown().await;
        state.shutting_down.store(true, Ordering::Release);
        let _ = state.shutdown_tx.send(());
    }

    Ok(())
}

/// Validates SubmitCrop metadata pre-allocation, reads raw PNG bytes, and spawns isolated worker.
#[allow(clippy::too_many_arguments)]
async fn handle_submit_crop(
    stream: &mut UnixStream,
    state: &Arc<DaemonState>,
    max_payload_bytes: u32,
    messages: &'static Messages,
    action: CaptureAction,
    width: u32,
    height: u32,
    byte_len: u32,
) -> Result<(IpcResponse, bool)> {
    // Validate limits strictly BEFORE allocating any buffer for PNG bytes.
    if byte_len > max_payload_bytes {
        return Ok((
            IpcResponse::Error {
                message: format!(
                    "{} ({} > {})",
                    messages.ipc_payload_too_large_prefix, byte_len, max_payload_bytes
                ),
            },
            false,
        ));
    }

    if byte_len == 0 || width == 0 || height == 0 {
        return Ok((
            IpcResponse::Error {
                message: messages.crop_invalid_payload.to_string(),
            },
            false,
        ));
    }

    let Ok(crop_permit) = Arc::clone(&state.crop_semaphore).try_acquire_owned() else {
        return Ok((
            IpcResponse::Error {
                message: messages.daemon_busy.to_string(),
            },
            false,
        ));
    };

    let mut png_bytes = vec![0u8; byte_len as usize];
    tokio::time::timeout(BINARY_READ_TIMEOUT, stream.read_exact(&mut png_bytes))
        .await
        .context("Timeout reading binary PNG crop payload")?
        .context("Failed to read binary PNG crop payload")?;

    if !is_valid_png_header(&png_bytes) {
        return Ok((
            IpcResponse::Error {
                message: messages.crop_invalid_payload.to_string(),
            },
            false,
        ));
    }

    info!(
        action = ?action,
        width,
        height,
        byte_len,
        "{}",
        messages.crop_accepted_dispatch
    );

    let worker_state = Arc::clone(state);
    tokio::spawn(async move {
        execute_crop_action(worker_state, action, png_bytes, Some(crop_permit)).await;
    });

    Ok((
        IpcResponse::Ok {
            state: "crop_received".to_string(),
        },
        false,
    ))
}

/// Executes a submitted crop action inside an isolated `tokio::spawn` task.
async fn execute_crop_action(
    state: Arc<DaemonState>,
    action: CaptureAction,
    png_bytes: Vec<u8>,
    crop_permit: Option<OwnedSemaphorePermit>,
) {
    let _crop_permit = crop_permit;
    let cfg = if state.reload_config_from_disk {
        let history = Arc::clone(&state.clipboard.history());
        match tokio::task::spawn_blocking(move || {
            let fresh = Config::load_or_default();
            history.update_config(fresh.clipboard.clone());
            fresh
        })
        .await
        {
            Ok(fresh) => {
                state.set_config(fresh.clone());
                fresh
            }
            Err(err) => {
                warn!(error = %err, "Failed to reload config in blocking worker; using cached config");
                state.current_config()
            }
        }
    } else {
        state.current_config()
    };
    let lang = cfg.general.resolved_language();
    let save_dir = cfg.storage.resolved_save_dir();
    let filename_format = cfg.storage.filename_format;
    let notifier =
        Notifier::with_shared_connection(cfg.notifications, lang, state.dbus_conn.clone());
    let messages = get_messages(lang);

    match action {
        CaptureAction::Copy => {
            let clipboard = Arc::clone(&state.clipboard);
            let copy_res = tokio::task::spawn_blocking(move || clipboard.copy_png(png_bytes)).await;
            match copy_res {
                Ok(Ok(())) => {
                    info!("{}", messages.crop_copied_log);
                    notifier.notify_copied().await;
                }
                Ok(Err(err)) => {
                    error!(error = %err, "{}", messages.notify_clipboard_failed);
                    notifier
                        .notify_error(messages.notify_clipboard_failed)
                        .await;
                }
                Err(join_err) => {
                    error!(error = %join_err, "{}", messages.notify_internal_task_error);
                    notifier
                        .notify_error(messages.notify_internal_task_error)
                        .await;
                }
            }
        }
        CaptureAction::Save => {
            let save_result = tokio::task::spawn_blocking(move || {
                save_image_atomically(&save_dir, &filename_format, &png_bytes)
            })
            .await;

            match save_result {
                Ok(Ok(saved_path)) => {
                    info!(path = ?saved_path, "{}", messages.capture_saved);
                    notifier.notify_saved(&saved_path).await;
                }
                Ok(Err(err)) => {
                    error!(error = %err, "{}", messages.notify_save_failed);
                    notifier.notify_error(messages.notify_save_failed).await;
                }
                Err(join_err) => {
                    error!(error = %join_err, "{}", messages.notify_internal_task_error);
                    notifier
                        .notify_error(messages.notify_internal_task_error)
                        .await;
                }
            }
        }
        CaptureAction::Both => {
            let clipboard = Arc::clone(&state.clipboard);
            let both_res = tokio::task::spawn_blocking(move || {
                // Save by slice first so the owned Vec<u8> moves directly into copy_png without cloning.
                let save_res = save_image_atomically(&save_dir, &filename_format, &png_bytes);
                let copy_res = clipboard.copy_png(png_bytes);
                (save_res, copy_res)
            })
            .await;

            match both_res {
                Ok((Ok(saved_path), Ok(()))) => {
                    info!(path = ?saved_path, "{}", messages.capture_saved);
                    info!("{}", messages.crop_copied_log);
                    notifier.notify_both(&saved_path).await;
                }
                Ok((Ok(saved_path), Err(copy_err))) => {
                    info!(path = ?saved_path, "{}", messages.capture_saved);
                    error!(error = %copy_err, "{}", messages.notify_clipboard_failed);
                    notifier.notify_saved(&saved_path).await;
                    notifier
                        .notify_error(messages.notify_clipboard_failed)
                        .await;
                }
                Ok((Err(save_err), Ok(()))) => {
                    error!(error = %save_err, "{}", messages.notify_save_failed);
                    info!("{}", messages.crop_copied_log);
                    notifier.notify_copied().await;
                    notifier.notify_error(messages.notify_save_failed).await;
                }
                Ok((Err(save_err), Err(copy_err))) => {
                    error!(error = %save_err, "{}", messages.notify_save_failed);
                    error!(error = %copy_err, "{}", messages.notify_clipboard_failed);
                    let detail = format!(
                        "{}; {}",
                        messages.notify_save_failed, messages.notify_clipboard_failed
                    );
                    notifier.notify_error(&detail).await;
                }
                Err(join_err) => {
                    error!(error = %join_err, "{}", messages.notify_internal_task_error);
                    notifier
                        .notify_error(messages.notify_internal_task_error)
                        .await;
                }
            }
        }
        CaptureAction::Lens => {
            #[cfg(feature = "google-lens")]
            {
                let mut shutdown_rx = state.shutdown_tx.subscribe();
                if state.shutting_down.load(Ordering::Acquire) {
                    debug!("Skipping visual search launch because daemon is shutting down");
                    return;
                }

                let lens_cfg = cfg.providers.google_lens;
                let offline_only = cfg.security.offline_only;
                let target_url =
                    match VisualSearchProvider::validate_request(&lens_cfg, offline_only, lang) {
                        Ok(url) => url,
                        Err(err) => {
                            let detail = format_provider_error(&err, messages);
                            error!(error = %err, "{detail}");
                            notifier.notify_error(&detail).await;
                            return;
                        }
                    };

                let prep_cfg = lens_cfg.clone();
                let prepared = match tokio::task::spawn_blocking(move || {
                    VisualSearchProvider::prepare_image(&png_bytes, &prep_cfg)
                })
                .await
                {
                    Ok(Ok(img)) => img,
                    Ok(Err(err)) => {
                        let detail = format_provider_error(&err, messages);
                        error!(error = %err, "{detail}");
                        notifier.notify_error(&detail).await;
                        return;
                    }
                    Err(join_err) => {
                        error!(error = %join_err, "{}", messages.notify_internal_task_error);
                        notifier
                            .notify_error(messages.notify_internal_task_error)
                            .await;
                        return;
                    }
                };

                // Release the shared crop slot before waiting on the browser so slow launches
                // cannot block normal copy/save/both captures.
                drop(_crop_permit);

                if state.shutting_down.load(Ordering::Acquire) || shutdown_rx.try_recv().is_ok() {
                    debug!("Visual search session cancelled before launch during daemon shutdown");
                    return;
                }

                let Ok(_lens_permit) = Arc::clone(&state.lens_semaphore).try_acquire_owned() else {
                    warn!("{}", messages.daemon_busy);
                    notifier.notify_error(messages.daemon_busy).await;
                    return;
                };

                match VisualSearchProvider::launch_prepared(
                    prepared,
                    target_url,
                    &lens_cfg,
                    lang,
                    Arc::clone(&state.browser_launcher),
                    shutdown_rx,
                )
                .await
                {
                    Ok(()) => {
                        info!("{}", messages.lens_opened);
                    }
                    Err(ProviderError::ShutdownCancelled) => {
                        debug!("Visual search session cancelled during daemon shutdown");
                    }
                    Err(err) => {
                        let detail = format_provider_error(&err, messages);
                        error!(error = %err, "{detail}");
                        notifier.notify_error(&detail).await;
                    }
                }
            }
            #[cfg(not(feature = "google-lens"))]
            {
                warn!(action = ?action, "{}", messages.notify_action_unsupported);
                notifier
                    .notify_error(messages.notify_action_unsupported)
                    .await;
            }
        }
        CaptureAction::Ai => {
            warn!(action = ?action, "{}", messages.notify_action_unsupported);
            notifier
                .notify_error(messages.notify_action_unsupported)
                .await;
        }
    }
}

/// Formats a `ProviderError` into a localized EN/RU user-facing message with allowlist hints.
#[cfg(feature = "google-lens")]
pub(crate) fn format_provider_error(err: &ProviderError, messages: &Messages) -> String {
    match err {
        ProviderError::OfflineModeEnabled => messages.lens_offline_blocked.to_string(),
        ProviderError::DisallowedTargetUrl { reason, hint, .. } => match hint {
            Some(AllowlistHint::BareHostnameRequired {
                offending_entry,
                expected_host,
            }) => format!(
                "{}. {} ({}: \"{offending_entry}\", {}: \"{expected_host}\")",
                messages.lens_disallowed_domain,
                messages.lens_hint_bare_host,
                messages.lens_hint_found,
                messages.lens_hint_expected
            ),
            Some(AllowlistHint::MissingWwwPrefix { expected_host }) => format!(
                "{}. {} ({}: \"{expected_host}\")",
                messages.lens_disallowed_domain,
                messages.lens_hint_missing_www,
                messages.lens_hint_expected
            ),
            Some(AllowlistHint::AddExactHost { expected_host }) => format!(
                "{}. {}: \"{expected_host}\"",
                messages.lens_disallowed_domain, messages.lens_hint_add_host
            ),
            None => format!("{}: {reason}", messages.lens_disallowed_domain),
        },
        ProviderError::InvalidImage(detail) | ProviderError::ImageEncode(detail) => {
            format!("{}: {detail}", messages.lens_image_failed)
        }
        ProviderError::BrowserLaunchFailed {
            command,
            exit_code,
            reason,
        } => {
            if let Some(code) = exit_code {
                format!(
                    "{}: {command} ({} {code})",
                    messages.lens_browser_failed, messages.lens_exit_code
                )
            } else {
                format!("{}: {command} ({reason})", messages.lens_browser_failed)
            }
        }
        ProviderError::Timeout { timeout_secs } => {
            format!(
                "{} ({timeout_secs}{})",
                messages.lens_timeout, messages.lens_seconds_short
            )
        }
        ProviderError::ClientReportedFailure(_) => messages.lens_client_failed.to_string(),
        ProviderError::TokenGeneration(detail) | ProviderError::BindFailed(detail) => {
            format!("{}: {detail}", messages.notify_internal_task_error)
        }
        ProviderError::ServerIo(detail) => {
            format!("{}: {detail}", messages.lens_browser_failed)
        }
        ProviderError::ShutdownCancelled => messages.daemon_stopped.to_string(),
    }
}

async fn send_response(stream: &mut UnixStream, response: &IpcResponse) -> Result<()> {
    let resp_frame = encode_ipc_frame(response).context("Failed to encode IPC response")?;
    tokio::time::timeout(CLIENT_IO_TIMEOUT, stream.write_all(&resp_frame))
        .await
        .context("Timeout writing response to client socket")?
        .context("Failed to write response to client socket")?;
    Ok(())
}

/// Acquires an exclusive non-blocking advisory file lock on `wayloop.lock`.
pub fn acquire_daemon_lock(lock_path: &Path) -> Result<Option<File>> {
    if let Some(parent) = lock_path.parent().filter(|p| !p.exists()) {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create directory for lock file {:?}", parent))?;
    }

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(lock_path)
        .with_context(|| format!("Failed to open lock file {:?}", lock_path))?;

    match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(file)),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(err) => Err(anyhow::anyhow!(
            "flock syscall error on {:?}: {}",
            lock_path,
            err
        )),
    }
}

/// Verifies caller UID against daemon UID using the `SO_PEERCRED` syscall.
pub fn check_peer_credentials(stream: &UnixStream) -> Result<()> {
    let cred = rustix::net::sockopt::socket_peercred(stream)
        .context("Failed to read client credentials via SO_PEERCRED")?;

    let my_uid = rustix::process::getuid();
    if cred.uid != my_uid {
        anyhow::bail!(
            "Permission denied: client UID ({:?}) does not match daemon UID ({:?})",
            cred.uid,
            my_uid
        );
    }

    Ok(())
}

/// Creates and binds a Unix domain socket with `0600` permissions, cleaning up stale sockets.
pub async fn bind_secure_socket(sock_path: &Path) -> Result<UnixListener> {
    if let Some(parent) = sock_path.parent().filter(|p| !p.exists()) {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create directory for socket {:?}", parent))?;
    }

    match fs::symlink_metadata(sock_path) {
        Ok(meta) => {
            if !meta.file_type().is_socket() {
                anyhow::bail!(
                    "Refusing to overwrite non-socket path {:?} when binding daemon socket",
                    sock_path
                );
            }
            // Probe asynchronously whether the existing socket is alive
            match tokio::time::timeout(Duration::from_millis(500), UnixStream::connect(sock_path))
                .await
            {
                Ok(Ok(_)) => {
                    anyhow::bail!(
                        "Socket {:?} is already in use by an active process",
                        sock_path
                    );
                }
                Ok(Err(_)) | Err(_) => {
                    debug!("Detected stale socket {:?}, removing...", sock_path);
                    let _ = fs::remove_file(sock_path);
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(err)
                .with_context(|| format!("Failed to inspect socket path {:?}", sock_path));
        }
    }

    let listener = UnixListener::bind(sock_path)
        .with_context(|| format!("Failed to bind Unix socket to {:?}", sock_path))?;

    // Enforce 0600 permissions (read/write only by owner)
    fs::set_permissions(sock_path, fs::Permissions::from_mode(0o600))
        .with_context(|| format!("Failed to set 0600 permissions on socket {:?}", sock_path))?;

    Ok(listener)
}

/// Listens for operating system termination signals (SIGINT, SIGTERM).
async fn wait_for_os_signals() {
    let ctrl_c = tokio::signal::ctrl_c();

    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut sigterm) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = ctrl_c => {},
                _ = sigterm.recv() => {},
            }
            return;
        }
    }

    let _ = ctrl_c.await;
}

#[cfg(test)]
#[path = "daemon_test.rs"]
mod tests;
