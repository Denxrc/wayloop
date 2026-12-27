//! Exclusive flock daemon locking, secure 0600 Unix socket binding, peer credential checks, and OS signals.

use anyhow::{Context, Result};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;
use tokio::net::{UnixListener, UnixStream};
use tracing::debug;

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
pub(super) async fn wait_for_os_signals() {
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
#[path = "socket_test.rs"]
mod tests;
