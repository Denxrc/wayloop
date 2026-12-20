//! Wayloop background daemon: exclusive flock locking, 0600 socket, SO_PEERCRED,
//! persistent Wayland clipboard ownership, and isolated action dispatch.

use crate::notify::Notifier;
use crate::overlay_mgr::{OverlayCancelOutcome, OverlayManager};
use anyhow::{Context, Result};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::process::{Child, Command};
use tokio::sync::{Semaphore, broadcast};
use tracing::{debug, error, info, warn};
use wayloop_clipboard::{ClipboardBackend, ClipboardManager, WlClipboardBackend};
use wayloop_core::{
    CaptureAction, CaptureMode, Config, DaemonStatus, FRAME_HEADER_LEN, IpcMessage, IpcResponse,
    Messages, decode_ipc_payload, default_lock_path, default_socket_path, encode_ipc_frame,
    ensure_default_config_exists, get_messages, is_valid_png_header, save_image_atomically,
};

/// Timeout for reading/writing control IPC frames (seconds).
const CLIENT_IO_TIMEOUT: Duration = Duration::from_secs(5);

/// Timeout for reading binary PNG crop payloads (seconds).
const BINARY_READ_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum number of concurrent IPC client connections accepted by the daemon.
const MAX_CONCURRENT_IPC_CONNECTIONS: usize = 32;

/// Maximum number of concurrent crop action tasks holding PNG payloads in memory.
const MAX_INFLIGHT_CROP_TASKS: usize = 4;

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
}

/// Shared runtime state held by the background daemon across client tasks.
struct DaemonState {
    start_time: Instant,
    config: Config,
    messages: &'static Messages,
    clipboard: Arc<ClipboardManager>,
    notifier: Notifier,
    overlay_mgr: Arc<OverlayManager>,
    overlay_spawner: Arc<dyn OverlaySpawner>,
    max_payload_bytes: u32,
    reload_config_from_disk: bool,
    ipc_semaphore: Arc<Semaphore>,
    crop_semaphore: Arc<Semaphore>,
    shutdown_tx: broadcast::Sender<()>,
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

    run_daemon_internal(
        &config,
        &lock_path,
        &sock_path,
        clipboard_backend,
        overlay_mgr,
        Arc::new(SelfExeOverlaySpawner),
        true,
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
    run_daemon_internal(
        config,
        lock_path,
        sock_path,
        clipboard_backend,
        overlay_mgr,
        overlay_spawner,
        false,
    )
    .await
}

async fn run_daemon_internal(
    config: &Config,
    lock_path: &Path,
    sock_path: &Path,
    clipboard_backend: Arc<dyn ClipboardBackend>,
    overlay_mgr: Arc<OverlayManager>,
    overlay_spawner: Arc<dyn OverlaySpawner>,
    reload_config_from_disk: bool,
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
    let clipboard = Arc::new(ClipboardManager::new(clipboard_backend));
    let notifier = Notifier::new(config.notifications.clone(), lang);
    let max_payload_bytes = config.security.effective_max_ipc_payload_bytes();

    let (shutdown_tx, mut shutdown_rx) = broadcast::channel::<()>(1);

    let state = Arc::new(DaemonState {
        start_time: Instant::now(),
        config: config.clone(),
        messages,
        clipboard,
        notifier,
        overlay_mgr: Arc::clone(&overlay_mgr),
        overlay_spawner,
        max_payload_bytes,
        reload_config_from_disk,
        ipc_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_IPC_CONNECTIONS)),
        crop_semaphore: Arc::new(Semaphore::new(MAX_INFLIGHT_CROP_TASKS)),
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

    // 5. Terminate any active overlay child, drain in-flight crop tasks, and clean up runtime resources
    overlay_mgr
        .shutdown_active(config.security.overlay_kill_grace_ms)
        .await;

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

    let payload_len = u32::from_be_bytes(header);
    if payload_len > state.max_payload_bytes {
        let localized = format!(
            "{} ({} > {})",
            state.messages.ipc_frame_too_large, payload_len, state.max_payload_bytes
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

    // 4. Dispatch request and build response
    let (response, should_shutdown) = match message {
        IpcMessage::StatusRequest => {
            let overlay_active = state.overlay_mgr.refresh_active().await;
            let status = DaemonStatus {
                pid: std::process::id(),
                overlay_active,
                has_clipboard_data: state.clipboard.has_clipboard_data(),
                uptime_secs: state.start_time.elapsed().as_secs(),
            };
            (IpcResponse::StatusInfo(status), false)
        }
        IpcMessage::StopRequest => {
            info!("{}", state.messages.daemon_ipc_shutdown);
            (
                IpcResponse::Ok {
                    state: "daemon_stopping".to_string(),
                },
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
            match state
                .overlay_mgr
                .cancel_active(state.config.security.overlay_kill_grace_ms)
                .await
            {
                OverlayCancelOutcome::CancelledGracefully | OverlayCancelOutcome::ForceKilled => {
                    info!("{}", state.messages.overlay_cancelled);
                    (
                        IpcResponse::Ok {
                            state: "overlay_cancelled".to_string(),
                        },
                        false,
                    )
                }
                OverlayCancelOutcome::AlreadyExited | OverlayCancelOutcome::NotActive => {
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
                                    state.messages.overlay_started
                                );
                                (
                                    IpcResponse::Ok {
                                        state: "overlay_started".to_string(),
                                    },
                                    false,
                                )
                            } else {
                                info!("{}", state.messages.overlay_cancelled);
                                (
                                    IpcResponse::Ok {
                                        state: "overlay_cancelled".to_string(),
                                    },
                                    false,
                                )
                            }
                        }
                        Err(err) => {
                            error!(error = %err, "{}", state.messages.overlay_spawn_failed);
                            state
                                .notifier
                                .notify_error(state.messages.overlay_spawn_failed)
                                .await;
                            (
                                IpcResponse::Error {
                                    message: state.messages.overlay_spawn_failed.to_string(),
                                },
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
        } => handle_submit_crop(&mut stream, &state, action, width, height, byte_len).await?,
    };

    // 5. Send encoded response back to client
    send_response(&mut stream, &response).await?;

    if should_shutdown {
        let _ = stream.shutdown().await;
        let _ = state.shutdown_tx.send(());
    }

    Ok(())
}

/// Validates SubmitCrop metadata pre-allocation, reads raw PNG bytes, and spawns isolated worker.
async fn handle_submit_crop(
    stream: &mut UnixStream,
    state: &Arc<DaemonState>,
    action: CaptureAction,
    width: u32,
    height: u32,
    byte_len: u32,
) -> Result<(IpcResponse, bool)> {
    // Validate limits strictly BEFORE allocating any buffer for PNG bytes.
    if byte_len > state.max_payload_bytes {
        return Ok((
            IpcResponse::Error {
                message: format!(
                    "{} ({} > {})",
                    state.messages.ipc_payload_too_large_prefix, byte_len, state.max_payload_bytes
                ),
            },
            false,
        ));
    }

    if byte_len == 0 || width == 0 || height == 0 {
        return Ok((
            IpcResponse::Error {
                message: state.messages.crop_invalid_payload.to_string(),
            },
            false,
        ));
    }

    let Ok(crop_permit) = Arc::clone(&state.crop_semaphore).try_acquire_owned() else {
        return Ok((
            IpcResponse::Error {
                message: state.messages.daemon_busy.to_string(),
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
                message: state.messages.crop_invalid_payload.to_string(),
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
        state.messages.crop_accepted_dispatch
    );

    let worker_state = Arc::clone(state);
    tokio::spawn(async move {
        let _permit = crop_permit;
        execute_crop_action(worker_state, action, png_bytes).await;
    });

    Ok((
        IpcResponse::Ok {
            state: "crop_received".to_string(),
        },
        false,
    ))
}

/// Executes a submitted crop action inside an isolated `tokio::spawn` task.
async fn execute_crop_action(state: Arc<DaemonState>, action: CaptureAction, png_bytes: Vec<u8>) {
    let (save_dir, filename_format, notifier, messages) = if state.reload_config_from_disk {
        let fresh = Config::load_or_default();
        let lang = fresh.general.resolved_language();
        (
            fresh.storage.resolved_save_dir(),
            fresh.storage.filename_format,
            Notifier::new(fresh.notifications, lang),
            get_messages(lang),
        )
    } else {
        (
            state.config.storage.resolved_save_dir(),
            state.config.storage.filename_format.clone(),
            state.notifier.clone(),
            state.messages,
        )
    };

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
        CaptureAction::Lens | CaptureAction::Ai => {
            warn!(action = ?action, "{}", messages.notify_action_unsupported);
            notifier
                .notify_error(messages.notify_action_unsupported)
                .await;
        }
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
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use wayloop_core::IpcResponse;

    static TEST_PORT_COUNTER: AtomicU64 = AtomicU64::new(100);

    fn get_test_paths() -> (PathBuf, PathBuf) {
        let counter = TEST_PORT_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "wayloop_daemon_test_{}_{}",
            std::process::id(),
            counter
        ));
        let _ = fs::create_dir_all(&dir);
        (dir.join("test.lock"), dir.join("test.sock"))
    }

    #[test]
    fn test_flock_prevents_duplicate_daemon() {
        let (lock_path, _) = get_test_paths();

        let lock1 = acquire_daemon_lock(&lock_path).expect("First lock must succeed");
        assert!(lock1.is_some());

        let lock2 = acquire_daemon_lock(&lock_path).expect("Check must not fail with IO error");
        assert!(
            lock2.is_none(),
            "Second process must receive None due to busy lock"
        );

        drop(lock1);

        let lock3 = acquire_daemon_lock(&lock_path).expect("Lock must be available again");
        assert!(lock3.is_some());
    }

    #[tokio::test]
    async fn test_secure_socket_creation_and_peercred() {
        let (_, sock_path) = get_test_paths();

        let listener = bind_secure_socket(&sock_path)
            .await
            .expect("Socket binding must succeed");
        assert!(sock_path.exists());

        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(&sock_path).expect("Socket metadata query");
        assert_eq!(meta.mode() & 0o777, 0o600);

        let client_stream = UnixStream::connect(&sock_path)
            .await
            .expect("Client connects successfully");
        let (server_stream, _) = listener.accept().await.expect("Server accepts connection");

        check_peer_credentials(&server_stream)
            .expect("SO_PEERCRED must confirm matching process UID");

        drop(client_stream);
        drop(server_stream);
        let _ = fs::remove_file(&sock_path);
    }

    #[tokio::test]
    async fn test_daemon_status_and_stop_flow() {
        let (lock_path, sock_path) = get_test_paths();
        let config = Config::default();

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();

        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_backend(
                &config,
                &daemon_lock,
                &daemon_sock,
                Arc::new(TestClipboardBackend::default()),
            )
            .await
            .expect("Daemon must run without errors");
        });

        wait_for_socket(&sock_path).await;

        let status_resp = crate::client::send_ipc_request(
            &sock_path,
            &IpcMessage::StatusRequest,
            wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES,
        )
        .await
        .expect("Status request must succeed");

        match status_resp {
            IpcResponse::StatusInfo(status) => {
                assert_eq!(status.pid, std::process::id());
                assert!(!status.overlay_active);
            }
            _ => panic!("Expected StatusInfo response"),
        }

        let stop_resp = crate::client::send_ipc_request(
            &sock_path,
            &IpcMessage::StopRequest,
            wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES,
        )
        .await
        .expect("Stop request must succeed");

        match stop_resp {
            IpcResponse::Ok { state } => {
                assert_eq!(state, "daemon_stopping");
            }
            _ => panic!("Expected Ok response to StopRequest"),
        }

        daemon_handle.await.expect("Daemon joined successfully");
        assert!(!sock_path.exists(), "Socket must be removed upon shutdown");
    }

    #[derive(Default)]
    struct TestClipboardBackend {
        fail_next: AtomicBool,
        panic_next: AtomicBool,
        callbacks: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
    }

    impl std::fmt::Debug for TestClipboardBackend {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("TestClipboardBackend").finish()
        }
    }

    impl wayloop_clipboard::ClipboardBackend for TestClipboardBackend {
        fn copy(
            &self,
            _payload: wayloop_clipboard::ClipboardPayload,
            on_cleared: Box<dyn FnOnce() + Send>,
        ) -> wayloop_clipboard::ClipboardResult<()> {
            if self.panic_next.load(Ordering::SeqCst) {
                panic!("simulated clipboard backend panic");
            }
            if self.fail_next.load(Ordering::SeqCst) {
                return Err(wayloop_clipboard::ClipboardError::UnsupportedProtocol(
                    "mock".to_string(),
                ));
            }
            // Hold callback cleanly until backend drops instead of leaking.
            self.callbacks.lock().expect("mock lock").push(on_cleared);
            Ok(())
        }
    }

    fn minimal_valid_png() -> Vec<u8> {
        let mut data = wayloop_core::PNG_MAGIC.to_vec();
        data.extend_from_slice(&[0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R']);
        data
    }

    async fn wait_for_socket(sock_path: &Path) {
        let mut retries = 0;
        while !sock_path.exists() && retries < 40 {
            tokio::time::sleep(Duration::from_millis(25)).await;
            retries += 1;
        }
        assert!(sock_path.exists(), "Daemon socket must be created");
    }

    #[tokio::test]
    async fn test_submit_crop_rejects_oversized_payload_before_alloc() {
        let (lock_path, sock_path) = get_test_paths();
        let mut config = Config::default();
        config.security.max_ipc_payload_mb = 1;
        let max_bytes = 1024 * 1024;

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();
        let daemon_cfg = config.clone();
        let backend = Arc::new(TestClipboardBackend::default());
        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_backend(&daemon_cfg, &daemon_lock, &daemon_sock, backend)
                .await
                .expect("Daemon runs");
        });
        wait_for_socket(&sock_path).await;

        let oversized_msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Copy,
            width: 100,
            height: 100,
            byte_len: max_bytes + 1,
        };
        let resp = crate::client::send_ipc_request(&sock_path, &oversized_msg, max_bytes)
            .await
            .expect("Daemon must respond with Error instead of dropping/OOM");
        assert!(matches!(resp, IpcResponse::Error { .. }));

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        daemon_handle.await.expect("Daemon joined");
    }

    #[tokio::test]
    async fn test_submit_crop_rejects_zero_byte_len_and_invalid_png() {
        let (lock_path, sock_path) = get_test_paths();
        let config = Config::default();
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();
        let daemon_cfg = config.clone();
        let backend = Arc::new(TestClipboardBackend::default());
        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_backend(&daemon_cfg, &daemon_lock, &daemon_sock, backend)
                .await
                .expect("Daemon runs");
        });
        wait_for_socket(&sock_path).await;

        let zero_msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Copy,
            width: 10,
            height: 10,
            byte_len: 0,
        };
        let zero_resp = crate::client::send_ipc_request(&sock_path, &zero_msg, max_bytes)
            .await
            .expect("Zero byte_len response");
        assert!(matches!(zero_resp, IpcResponse::Error { .. }));

        let fake_png = b"NOT_A_PNG_PAYLOAD";
        let bad_msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Copy,
            width: 10,
            height: 10,
            byte_len: fake_png.len() as u32,
        };
        let bad_resp = crate::client::send_ipc_crop(&sock_path, &bad_msg, fake_png, max_bytes)
            .await
            .expect("Invalid PNG response");
        assert!(matches!(bad_resp, IpcResponse::Error { .. }));

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        daemon_handle.await.expect("Daemon joined");
    }

    #[tokio::test]
    async fn test_submit_crop_copy_updates_status_and_allows_prompt_stop() {
        let (lock_path, sock_path) = get_test_paths();
        let mut config = Config::default();
        config.notifications.on_copy = false;
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();
        let daemon_cfg = config.clone();
        let backend = Arc::new(TestClipboardBackend::default());
        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_backend(&daemon_cfg, &daemon_lock, &daemon_sock, backend)
                .await
                .expect("Daemon runs");
        });
        wait_for_socket(&sock_path).await;

        let png = minimal_valid_png();
        let msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Copy,
            width: 10,
            height: 10,
            byte_len: png.len() as u32,
        };
        let resp = crate::client::send_ipc_crop(&sock_path, &msg, &png, max_bytes)
            .await
            .expect("SubmitCrop copy succeeds");
        assert!(matches!(resp, IpcResponse::Ok { ref state } if state == "crop_received"));

        let mut has_clip = false;
        for _ in 0..20 {
            if let Ok(IpcResponse::StatusInfo(info)) =
                crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
                    .await
                && info.has_clipboard_data
            {
                has_clip = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(has_clip, "StatusInfo must report active clipboard data");

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        tokio::time::timeout(Duration::from_secs(1), daemon_handle)
            .await
            .expect("Daemon must stop promptly even while clipboard holds data")
            .expect("Daemon join");
    }

    #[tokio::test]
    async fn test_submit_crop_save_writes_atomic_file_0600() {
        let (lock_path, sock_path) = get_test_paths();
        let save_dir = lock_path
            .parent()
            .expect("parent dir")
            .join("saved_screenshots");
        let mut config = Config::default();
        config.storage.save_dir = save_dir.to_string_lossy().to_string();
        config.storage.filename_format = "crop_%Y.png".to_string();
        config.notifications.on_save = false;
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();
        let daemon_cfg = config.clone();
        let backend = Arc::new(TestClipboardBackend::default());
        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_backend(&daemon_cfg, &daemon_lock, &daemon_sock, backend)
                .await
                .expect("Daemon runs");
        });
        wait_for_socket(&sock_path).await;

        let png = minimal_valid_png();
        let msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Save,
            width: 10,
            height: 10,
            byte_len: png.len() as u32,
        };
        let resp = crate::client::send_ipc_crop(&sock_path, &msg, &png, max_bytes)
            .await
            .expect("SubmitCrop save succeeds");
        assert!(matches!(resp, IpcResponse::Ok { ref state } if state == "crop_received"));

        let mut saved_file = None;
        for _ in 0..30 {
            if let Ok(mut entries) = fs::read_dir(&save_dir)
                && let Some(Ok(entry)) = entries.next()
            {
                saved_file = Some(entry.path());
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let path = saved_file.expect("Saved file must exist");
        assert_eq!(fs::read(&path).expect("read saved"), png);

        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(&path).expect("meta").mode() & 0o777, 0o600);

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        daemon_handle.await.expect("Daemon joined");
        let _ = fs::remove_dir_all(&save_dir);
    }

    #[tokio::test]
    async fn test_spawned_action_failure_does_not_crash_daemon() {
        let (lock_path, sock_path) = get_test_paths();
        let mut config = Config::default();
        config.notifications.on_error = false;
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();
        let daemon_cfg = config.clone();
        let backend = Arc::new(TestClipboardBackend::default());
        backend.panic_next.store(true, Ordering::SeqCst);

        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_backend(&daemon_cfg, &daemon_lock, &daemon_sock, backend)
                .await
                .expect("Daemon runs");
        });
        wait_for_socket(&sock_path).await;

        let png = minimal_valid_png();
        let msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Copy,
            width: 10,
            height: 10,
            byte_len: png.len() as u32,
        };
        let crop_resp = crate::client::send_ipc_crop(&sock_path, &msg, &png, max_bytes)
            .await
            .expect("Daemon accepts crop before spawned panic");
        assert!(matches!(crop_resp, IpcResponse::Ok { ref state } if state == "crop_received"));
        tokio::time::sleep(Duration::from_millis(50)).await;

        let status =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
                .await
                .expect("Daemon still alive after task panic");
        assert!(matches!(status, IpcResponse::StatusInfo(_)));

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        daemon_handle.await.expect("Daemon joined");
    }

    type SpawnCall = (Option<CaptureMode>, Option<CaptureAction>, Option<bool>);

    #[derive(Debug, Default)]
    struct MockOverlaySpawner {
        fail_next: AtomicBool,
        last_call: Mutex<Option<SpawnCall>>,
    }

    impl OverlaySpawner for MockOverlaySpawner {
        fn spawn_overlay(
            &self,
            mode: Option<CaptureMode>,
            action: Option<CaptureAction>,
            show_toolbar: Option<bool>,
        ) -> Result<Child> {
            *self.last_call.lock().unwrap() = Some((mode, action, show_toolbar));
            if self.fail_next.load(Ordering::SeqCst) {
                anyhow::bail!("simulated overlay spawn failure");
            }
            Command::new("sleep")
                .arg("5")
                .spawn()
                .context("spawn mock overlay")
        }
    }

    #[tokio::test]
    async fn test_trigger_capture_spawns_and_toggles_overlay() {
        let (lock_path, sock_path) = get_test_paths();
        let config = Config::default();
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();
        let daemon_cfg = config.clone();
        let overlay_active = Arc::new(AtomicBool::new(false));
        let overlay_mgr = Arc::new(OverlayManager::new(Arc::clone(&overlay_active)));
        let daemon_mgr = Arc::clone(&overlay_mgr);
        let spawner = Arc::new(MockOverlaySpawner::default());
        let spawner_ref = Arc::clone(&spawner);
        let backend = Arc::new(TestClipboardBackend::default());
        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_spawner(
                &daemon_cfg,
                &daemon_lock,
                &daemon_sock,
                backend,
                daemon_mgr,
                spawner,
            )
            .await
            .expect("Daemon runs");
        });
        wait_for_socket(&sock_path).await;

        let trigger = IpcMessage::TriggerCapture {
            mode: Some(CaptureMode::Rect),
            action: Some(CaptureAction::Copy),
            show_toolbar: Some(false),
        };
        let start_resp = crate::client::send_ipc_request(&sock_path, &trigger, max_bytes)
            .await
            .expect("First TriggerCapture starts overlay");
        assert!(matches!(
            start_resp,
            IpcResponse::Ok { ref state } if state == "overlay_started"
        ));
        assert_eq!(
            *spawner_ref.last_call.lock().unwrap(),
            Some((
                Some(CaptureMode::Rect),
                Some(CaptureAction::Copy),
                Some(false)
            ))
        );

        let status_active =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
                .await
                .expect("Status while active");
        assert!(matches!(
            status_active,
            IpcResponse::StatusInfo(s) if s.overlay_active
        ));

        let toggle_resp = crate::client::send_ipc_request(&sock_path, &trigger, max_bytes)
            .await
            .expect("Second TriggerCapture cancels overlay");
        assert!(matches!(
            toggle_resp,
            IpcResponse::Ok { ref state } if state == "overlay_cancelled"
        ));

        let status_after =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
                .await
                .expect("Status after cancel");
        assert!(matches!(
            status_after,
            IpcResponse::StatusInfo(s) if !s.overlay_active
        ));

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        daemon_handle.await.expect("Daemon joined");
    }

    #[tokio::test]
    async fn test_trigger_capture_spawn_failure_returns_error() {
        let (lock_path, sock_path) = get_test_paths();
        let mut config = Config::default();
        config.notifications.on_error = false;
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();
        let daemon_cfg = config.clone();
        let overlay_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
        let spawner = Arc::new(MockOverlaySpawner {
            fail_next: AtomicBool::new(true),
            last_call: Mutex::new(None),
        });
        let spawner_ref = Arc::clone(&spawner);
        let backend = Arc::new(TestClipboardBackend::default());
        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_spawner(
                &daemon_cfg,
                &daemon_lock,
                &daemon_sock,
                backend,
                overlay_mgr,
                spawner,
            )
            .await
            .expect("Daemon runs");
        });
        wait_for_socket(&sock_path).await;

        let trigger = IpcMessage::TriggerCapture {
            mode: None,
            action: None,
            show_toolbar: None,
        };
        let resp = crate::client::send_ipc_request(&sock_path, &trigger, max_bytes)
            .await
            .expect("Trigger error response");
        assert!(matches!(resp, IpcResponse::Error { .. }));
        assert_eq!(
            *spawner_ref.last_call.lock().unwrap(),
            Some((None, None, None)),
            "Omitted CLI overrides must stay None so __overlay reloads fresh config.toml"
        );

        let status =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
                .await
                .expect("Daemon still alive after spawn error");
        assert!(matches!(
            status,
            IpcResponse::StatusInfo(s) if !s.overlay_active
        ));

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        daemon_handle.await.expect("Daemon joined");
    }

    #[tokio::test]
    async fn test_submit_crop_rejects_zero_dimensions_and_truncated_stream() {
        let (lock_path, sock_path) = get_test_paths();
        let config = Config::default();
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();
        let daemon_cfg = config.clone();
        let backend = Arc::new(TestClipboardBackend::default());
        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_backend(&daemon_cfg, &daemon_lock, &daemon_sock, backend)
                .await
                .expect("Daemon runs");
        });
        wait_for_socket(&sock_path).await;

        let zero_dim_msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Copy,
            width: 0,
            height: 10,
            byte_len: 12,
        };
        let dim_resp = crate::client::send_ipc_request(&sock_path, &zero_dim_msg, max_bytes)
            .await
            .expect("Zero width must return Error response");
        assert!(matches!(dim_resp, IpcResponse::Error { .. }));

        let mut raw_stream = UnixStream::connect(&sock_path)
            .await
            .expect("Connect raw stream");
        let hdr_msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Copy,
            width: 10,
            height: 10,
            byte_len: 100,
        };
        let encoded = encode_ipc_frame(&hdr_msg).expect("Encode frame");
        raw_stream.write_all(&encoded).await.expect("Write frame");
        raw_stream
            .write_all(&[0x89, b'P', b'N', b'G'])
            .await
            .expect("Write partial body");
        drop(raw_stream);
        tokio::time::sleep(Duration::from_millis(50)).await;

        let status =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
                .await
                .expect("Daemon alive after truncated stream");
        assert!(matches!(status, IpcResponse::StatusInfo(_)));

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        daemon_handle.await.expect("Daemon joined");
    }

    #[tokio::test]
    async fn test_spawned_clipboard_error_does_not_crash_daemon() {
        let (lock_path, sock_path) = get_test_paths();
        let mut config = Config::default();
        config.notifications.on_error = false;
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();
        let daemon_cfg = config.clone();
        let backend = Arc::new(TestClipboardBackend::default());
        backend.fail_next.store(true, Ordering::SeqCst);

        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_backend(&daemon_cfg, &daemon_lock, &daemon_sock, backend)
                .await
                .expect("Daemon runs");
        });
        wait_for_socket(&sock_path).await;

        let png = minimal_valid_png();
        let msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Copy,
            width: 10,
            height: 10,
            byte_len: png.len() as u32,
        };
        let resp = crate::client::send_ipc_crop(&sock_path, &msg, &png, max_bytes)
            .await
            .expect("SubmitCrop accepted");
        assert!(matches!(resp, IpcResponse::Ok { ref state } if state == "crop_received"));
        tokio::time::sleep(Duration::from_millis(50)).await;

        let status =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
                .await
                .expect("Daemon alive after clipboard backend error");
        match status {
            IpcResponse::StatusInfo(info) => assert!(!info.has_clipboard_data),
            _ => panic!("Expected StatusInfo"),
        }

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        daemon_handle.await.expect("Daemon joined");
    }

    #[tokio::test]
    async fn test_trigger_capture_cancels_active_registered_overlay() {
        let overlay_active = Arc::new(AtomicBool::new(false));
        let overlay_mgr = Arc::new(OverlayManager::new(Arc::clone(&overlay_active)));
        let child = tokio::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .expect("spawn dummy overlay child");
        assert!(overlay_mgr.register_child(child).await);

        let (lock_path, sock_path) = get_test_paths();
        let config = Config::default();
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();
        let daemon_cfg = config.clone();
        let daemon_mgr = Arc::clone(&overlay_mgr);
        let backend = Arc::new(TestClipboardBackend::default());
        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_parts(&daemon_cfg, &daemon_lock, &daemon_sock, backend, daemon_mgr)
                .await
                .expect("Daemon runs");
        });
        wait_for_socket(&sock_path).await;

        let status_before =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
                .await
                .expect("Status before toggle");
        assert!(matches!(
            status_before,
            IpcResponse::StatusInfo(s) if s.overlay_active
        ));

        let trigger = IpcMessage::TriggerCapture {
            mode: None,
            action: None,
            show_toolbar: None,
        };
        let resp = crate::client::send_ipc_request(&sock_path, &trigger, max_bytes)
            .await
            .expect("Trigger toggle cancels overlay");
        assert!(matches!(resp, IpcResponse::Ok { ref state } if state == "overlay_cancelled"));
        assert!(!overlay_mgr.is_active());

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        daemon_handle.await.expect("Daemon joined");
    }

    #[tokio::test]
    async fn test_max_ipc_payload_zero_does_not_lock_out_status_and_stop() {
        let (lock_path, sock_path) = get_test_paths();
        let mut config = Config::default();
        config.security.max_ipc_payload_mb = 0;
        let max_bytes = config.security.effective_max_ipc_payload_bytes();

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();
        let daemon_cfg = config.clone();
        let backend = Arc::new(TestClipboardBackend::default());
        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_backend(&daemon_cfg, &daemon_lock, &daemon_sock, backend)
                .await
                .expect("Daemon runs with 1 MB floor");
        });
        wait_for_socket(&sock_path).await;

        let status =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
                .await
                .expect("StatusRequest must succeed even when max_ipc_payload_mb = 0");
        assert!(matches!(status, IpcResponse::StatusInfo(_)));

        let stop = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes)
            .await
            .expect("StopRequest must succeed even when max_ipc_payload_mb = 0");
        assert!(matches!(stop, IpcResponse::Ok { ref state } if state == "daemon_stopping"));

        daemon_handle.await.expect("Daemon joined cleanly");
    }

    #[tokio::test]
    async fn test_bind_secure_socket_refuses_regular_file() {
        let (_, sock_path) = get_test_paths();
        fs::write(&sock_path, b"do_not_delete").expect("create regular file");

        let res = bind_secure_socket(&sock_path).await;
        assert!(
            res.is_err(),
            "bind_secure_socket must refuse to overwrite a regular file"
        );
        assert_eq!(
            fs::read(&sock_path).expect("file must remain intact"),
            b"do_not_delete"
        );

        let _ = fs::remove_file(&sock_path);
    }

    #[tokio::test]
    async fn test_concurrent_submit_crop_save_does_not_overwrite() {
        let (lock_path, sock_path) = get_test_paths();
        let save_dir = lock_path
            .parent()
            .expect("parent dir")
            .join("concurrent_saved");
        let mut config = Config::default();
        config.storage.save_dir = save_dir.to_string_lossy().to_string();
        config.storage.filename_format = "same_second.png".to_string();
        config.notifications.on_save = false;
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();
        let daemon_cfg = config.clone();
        let backend = Arc::new(TestClipboardBackend::default());
        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_backend(&daemon_cfg, &daemon_lock, &daemon_sock, backend)
                .await
                .expect("Daemon runs");
        });
        wait_for_socket(&sock_path).await;

        let total = 4usize;
        let mut handles = Vec::with_capacity(total);
        for i in 0..total {
            let sock = sock_path.clone();
            handles.push(tokio::spawn(async move {
                let mut png = minimal_valid_png();
                png.push(i as u8);
                let msg = IpcMessage::SubmitCrop {
                    action: CaptureAction::Save,
                    width: 10,
                    height: 10,
                    byte_len: png.len() as u32,
                };
                crate::client::send_ipc_crop(&sock, &msg, &png, max_bytes)
                    .await
                    .expect("SubmitCrop save succeeds")
            }));
        }

        for h in handles {
            let resp = h.await.expect("client join");
            assert!(matches!(resp, IpcResponse::Ok { ref state } if state == "crop_received"));
        }

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        daemon_handle
            .await
            .expect("Daemon joined after draining in-flight crop tasks");

        let count = fs::read_dir(&save_dir)
            .expect("read saved dir")
            .filter_map(|e| e.ok())
            .count();
        assert_eq!(
            count, total,
            "All concurrent crop saves must remain distinct"
        );

        let _ = fs::remove_dir_all(&save_dir);
    }
}
