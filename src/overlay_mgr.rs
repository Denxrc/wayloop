//! Overlay child process lifecycle management and SIGTERM-to-SIGKILL toggle watchdog.

use rustix::process::{Pid, Signal, kill_process};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::process::Child;
use tokio::sync::Mutex;
use tracing::{debug, warn};

/// Outcome of attempting to cancel an active overlay session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayCancelOutcome {
    /// Child terminated cleanly after receiving `SIGTERM` within the grace period.
    CancelledGracefully,
    /// Child exceeded the grace period and was terminated with `SIGKILL`.
    ForceKilled,
    /// Child had already exited before cancellation was requested.
    AlreadyExited,
    /// No overlay process was active.
    NotActive,
}

/// Manages active overlay child process state and graceful/forced toggle termination.
#[derive(Debug)]
pub struct OverlayManager {
    active_child: Mutex<Option<Child>>,
    overlay_active: Arc<AtomicBool>,
}

impl OverlayManager {
    /// Creates a new `OverlayManager` sharing the daemon's `overlay_active` flag.
    pub fn new(overlay_active: Arc<AtomicBool>) -> Self {
        Self {
            active_child: Mutex::new(None),
            overlay_active,
        }
    }

    /// Returns whether an overlay process is currently registered as active.
    pub fn is_active(&self) -> bool {
        self.overlay_active.load(Ordering::Acquire)
    }

    /// Refreshes active state by reaping any already-exited child process.
    pub async fn refresh_active(&self) -> bool {
        let mut guard = self.active_child.lock().await;
        if let Some(child) = guard.as_mut() {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => {
                    *guard = None;
                    self.overlay_active.store(false, Ordering::Release);
                    false
                }
                Ok(None) => {
                    self.overlay_active.store(true, Ordering::Release);
                    true
                }
            }
        } else {
            self.overlay_active.store(false, Ordering::Release);
            false
        }
    }

    /// Registers a spawned overlay child process if no other overlay is currently active.
    pub async fn register_child(&self, child: Child) -> bool {
        let mut guard = self.active_child.lock().await;
        if let Some(existing) = guard.as_mut()
            && matches!(existing.try_wait(), Ok(None))
        {
            return false;
        }

        *guard = Some(child);
        self.overlay_active.store(true, Ordering::Release);
        true
    }

    /// Cancels an active overlay child (`SIGTERM` -> wait `grace_ms` -> `SIGKILL` + reap).
    pub async fn cancel_active(&self, grace_ms: u64) -> OverlayCancelOutcome {
        let child_opt = {
            let mut guard = self.active_child.lock().await;
            self.overlay_active.store(false, Ordering::Release);
            guard.take()
        };

        let Some(mut child) = child_opt else {
            return OverlayCancelOutcome::NotActive;
        };

        if matches!(child.try_wait(), Ok(Some(_))) {
            return OverlayCancelOutcome::AlreadyExited;
        }

        if let Some(raw_pid) = child.id().and_then(|id| i32::try_from(id).ok())
            && let Some(pid) = Pid::from_raw(raw_pid)
        {
            debug!(pid = raw_pid, "Sending SIGTERM to active overlay process");
            if let Err(err) = kill_process(pid, Signal::Term) {
                warn!(error = %err, pid = raw_pid, "Failed to send SIGTERM to overlay process");
            }
        }

        let grace = Duration::from_millis(grace_ms);
        match tokio::time::timeout(grace, child.wait()).await {
            Ok(Ok(_status)) => {
                debug!("Overlay process exited gracefully after SIGTERM");
                OverlayCancelOutcome::CancelledGracefully
            }
            Ok(Err(err)) => {
                warn!(error = %err, "Error waiting for overlay process after SIGTERM");
                OverlayCancelOutcome::AlreadyExited
            }
            Err(_) => {
                warn!(
                    grace_ms,
                    "Overlay process did not exit within grace period; escalating to SIGKILL"
                );
                let _ = child.kill().await;
                let _ = child.wait().await;
                OverlayCancelOutcome::ForceKilled
            }
        }
    }

    /// Terminates any active overlay child during daemon shutdown.
    pub async fn shutdown_active(&self, grace_ms: u64) {
        let _ = self.cancel_active(grace_ms).await;
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use tokio::process::Command;

    #[tokio::test]
    async fn test_cancel_active_when_idle_returns_not_active() {
        let flag = Arc::new(AtomicBool::new(false));
        let mgr = OverlayManager::new(flag);

        assert!(!mgr.is_active());
        assert_eq!(
            mgr.cancel_active(200).await,
            OverlayCancelOutcome::NotActive
        );
        assert!(!mgr.is_active());
    }

    #[tokio::test]
    async fn test_cancel_active_graceful_sigterm() {
        let flag = Arc::new(AtomicBool::new(false));
        let mgr = OverlayManager::new(flag);

        let child = Command::new("sleep")
            .arg("5")
            .spawn()
            .expect("spawn sleep child");
        assert!(mgr.register_child(child).await);
        assert!(mgr.is_active());

        let outcome = mgr.cancel_active(500).await;
        assert_eq!(outcome, OverlayCancelOutcome::CancelledGracefully);
        assert!(!mgr.is_active());
    }

    #[tokio::test]
    async fn test_cancel_active_escalates_to_sigkill_after_grace() {
        let flag = Arc::new(AtomicBool::new(false));
        let mgr = OverlayManager::new(flag);

        // Process ignores SIGTERM (SIG_IGN persists across exec) so grace timeout escalates to SIGKILL.
        let child = Command::new("sh")
            .arg("-c")
            .arg("trap '' TERM; exec sleep 5")
            .spawn()
            .expect("spawn term-ignoring child");
        assert!(mgr.register_child(child).await);
        assert!(mgr.is_active());

        // Allow shell to install TERM trap before sending SIGTERM.
        tokio::time::sleep(Duration::from_millis(50)).await;

        let outcome = mgr.cancel_active(80).await;
        assert_eq!(outcome, OverlayCancelOutcome::ForceKilled);
        assert!(!mgr.is_active());
    }
}
