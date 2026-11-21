//! Wayloop background daemon: exclusive flock locking, 0600 socket, and SO_PEERCRED verification.

use anyhow::{Context, Result};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;
use tracing::{debug, error, info, warn};
use wayloop_core::{
    Config, DaemonStatus, FRAME_HEADER_LEN, IpcMessage, IpcResponse, decode_ipc_frame,
    default_lock_path, default_socket_path, encode_ipc_frame, get_messages,
};

/// Timeout for reading client IPC requests (seconds).
const CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(5);

/// Runs the background daemon process.
pub async fn run_daemon() -> Result<()> {
    let config = Config::load_or_default();
    let lock_path = default_lock_path();
    let sock_path = default_socket_path();

    run_daemon_with_paths(&config, &lock_path, &sock_path).await
}

/// Runs the daemon with explicitly specified paths (useful for tests and custom configs).
pub async fn run_daemon_with_paths(
    config: &Config,
    lock_path: &Path,
    sock_path: &Path,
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
    let listener = bind_secure_socket(sock_path)?;

    // 3. Daemon runtime state
    let start_time = Instant::now();
    let overlay_active = Arc::new(AtomicBool::new(false));
    let has_clipboard_data = Arc::new(AtomicBool::new(false));
    let max_payload_bytes = config.security.max_ipc_payload_mb * 1024 * 1024;

    // Shutdown broadcast channel
    let (shutdown_tx, mut shutdown_rx) = broadcast::channel::<()>(1);

    info!(socket = ?sock_path, "{}", messages.daemon_listening);

    // 4. Main accept loop with signal handling
    let shutdown_signal_tx = shutdown_tx.clone();
    tokio::select! {
        _ = accept_loop(
            listener,
            start_time,
            overlay_active,
            has_clipboard_data,
            max_payload_bytes,
            shutdown_signal_tx,
        ) => {},
        _ = wait_for_os_signals() => {
            info!("{}", messages.daemon_signal_shutdown);
        },
        _ = shutdown_rx.recv() => {
            info!("{}", messages.daemon_ipc_shutdown);
        }
    }

    // 5. Cleanup runtime resources upon exit
    if sock_path.exists() {
        let _ = fs::remove_file(sock_path);
        debug!("Removed socket file {:?}", sock_path);
    }

    info!("{}", messages.daemon_stopped);
    Ok(())
}

/// Loop accepting incoming client connections on the Unix domain socket.
async fn accept_loop(
    listener: UnixListener,
    start_time: Instant,
    overlay_active: Arc<AtomicBool>,
    has_clipboard_data: Arc<AtomicBool>,
    max_payload_bytes: u32,
    shutdown_tx: broadcast::Sender<()>,
) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let overlay_active = overlay_active.clone();
                let has_clipboard = has_clipboard_data.clone();
                let shutdown_tx = shutdown_tx.clone();

                tokio::spawn(async move {
                    if let Err(err) = handle_client(
                        stream,
                        start_time,
                        overlay_active,
                        has_clipboard,
                        max_payload_bytes,
                        shutdown_tx,
                    )
                    .await
                    {
                        warn!(error = %err, "Error processing IPC client connection");
                    }
                });
            }
            Err(err) => {
                error!(error = %err, "Error accepting connection on daemon Unix socket");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// Handles a single IPC client connection with SO_PEERCRED authentication.
async fn handle_client(
    mut stream: UnixStream,
    start_time: Instant,
    overlay_active: Arc<AtomicBool>,
    has_clipboard_data: Arc<AtomicBool>,
    max_payload_bytes: u32,
    shutdown_tx: broadcast::Sender<()>,
) -> Result<()> {
    // 1. Verify caller UID via SO_PEERCRED syscall (rustix)
    check_peer_credentials(&stream)?;

    // 2. Read 4-byte frame length header with timeout
    let mut header = [0u8; FRAME_HEADER_LEN];
    tokio::time::timeout(CLIENT_READ_TIMEOUT, stream.read_exact(&mut header))
        .await
        .context("Client IPC request timed out")?
        .context("Failed to read IPC frame header")?;

    let payload_len = u32::from_be_bytes(header);
    if payload_len > max_payload_bytes {
        anyhow::bail!(
            "Client payload size ({} bytes) exceeds maximum limit ({} bytes)",
            payload_len,
            max_payload_bytes
        );
    }

    // 3. Read message body
    let mut payload = vec![0u8; payload_len as usize];
    tokio::time::timeout(CLIENT_READ_TIMEOUT, stream.read_exact(&mut payload))
        .await
        .context("Timeout reading IPC message body")?
        .context("Failed to read IPC message body")?;

    let mut full_frame = Vec::with_capacity(FRAME_HEADER_LEN + payload.len());
    full_frame.extend_from_slice(&header);
    full_frame.extend_from_slice(&payload);

    let message: IpcMessage =
        decode_ipc_frame(&full_frame, max_payload_bytes).context("Failed to decode IPC message")?;

    debug!(message = ?message, "Received IPC message");

    // 4. Dispatch request and build response
    let (response, should_shutdown) = match message {
        IpcMessage::StatusRequest => {
            let status = DaemonStatus {
                pid: std::process::id(),
                overlay_active: overlay_active.load(Ordering::Relaxed),
                has_clipboard_data: has_clipboard_data.load(Ordering::Relaxed),
                uptime_secs: start_time.elapsed().as_secs(),
            };
            (IpcResponse::StatusInfo(status), false)
        }
        IpcMessage::StopRequest => {
            info!("Received daemon stop request from trusted client");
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
            info!(
                mode = ?mode,
                action = ?action,
                show_toolbar = ?show_toolbar,
                "Received capture trigger request"
            );
            (
                IpcResponse::Ok {
                    state: "capture_scheduled".to_string(),
                },
                false,
            )
        }
        IpcMessage::SubmitCrop {
            action,
            width,
            height,
            byte_len,
        } => {
            info!(
                action = ?action,
                width, height, byte_len,
                "Received crop metadata from overlay"
            );
            (
                IpcResponse::Ok {
                    state: "crop_received".to_string(),
                },
                false,
            )
        }
    };

    // 5. Send encoded response back to client
    let resp_frame = encode_ipc_frame(&response).context("Failed to encode IPC response")?;
    stream
        .write_all(&resp_frame)
        .await
        .context("Failed to write response to client socket")?;

    if should_shutdown {
        let _ = shutdown_tx.send(());
    }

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
    let cred = rustix::net::sockopt::get_socket_peercred(stream)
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
pub fn bind_secure_socket(sock_path: &Path) -> Result<UnixListener> {
    if let Some(parent) = sock_path.parent().filter(|p| !p.exists()) {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create directory for socket {:?}", parent))?;
    }

    if sock_path.exists() {
        // Probe whether the existing socket is alive
        match std::os::unix::net::UnixStream::connect(sock_path) {
            Ok(_) => {
                anyhow::bail!(
                    "Socket {:?} is already in use by an active process",
                    sock_path
                );
            }
            Err(_) => {
                debug!("Detected stale socket {:?}, removing...", sock_path);
                let _ = fs::remove_file(sock_path);
            }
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
    use std::sync::atomic::AtomicU64;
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

        // First process acquires lock
        let lock1 = acquire_daemon_lock(&lock_path).expect("First lock must succeed");
        assert!(lock1.is_some());

        // Second process attempts to acquire the same lock
        let lock2 = acquire_daemon_lock(&lock_path).expect("Check must not fail with IO error");
        assert!(
            lock2.is_none(),
            "Second process must receive None due to busy lock"
        );

        // Release first lock (drop)
        drop(lock1);

        // Lock must now become available again
        let lock3 = acquire_daemon_lock(&lock_path).expect("Lock must be available again");
        assert!(lock3.is_some());
    }

    #[tokio::test]
    async fn test_secure_socket_creation_and_peercred() {
        let (_, sock_path) = get_test_paths();

        let listener = bind_secure_socket(&sock_path).expect("Socket binding must succeed");
        assert!(sock_path.exists());

        // Verify mode 0600
        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(&sock_path).expect("Socket metadata query");
        assert_eq!(meta.mode() & 0o777, 0o600);

        // Client connects
        let client_stream = UnixStream::connect(&sock_path)
            .await
            .expect("Client connects successfully");
        let (server_stream, _) = listener.accept().await.expect("Server accepts connection");

        // Verify peercred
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

        // Spawn daemon in background tokio task
        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_paths(&config, &daemon_lock, &daemon_sock)
                .await
                .expect("Daemon must run without errors");
        });

        // Wait for socket to be created
        let mut retries = 0;
        while !sock_path.exists() && retries < 20 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            retries += 1;
        }
        assert!(sock_path.exists(), "Daemon socket must be created");

        // 1. Send StatusRequest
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

        // 2. Send StopRequest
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

        // Daemon must shut down gracefully
        daemon_handle.await.expect("Daemon joined successfully");
        assert!(!sock_path.exists(), "Socket must be removed upon shutdown");
    }
}
