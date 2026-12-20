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
    /// If another overlay is already active, the rejected child is killed and reaped to avoid leaks.
    pub async fn register_child(&self, mut child: Child) -> bool {
        let mut guard = self.active_child.lock().await;
        if let Some(existing) = guard.as_mut()
            && matches!(existing.try_wait(), Ok(None))
        {
            warn!("Rejecting duplicate overlay child because another overlay is already active");
            let _ = child.kill().await;
            let _ = child.wait().await;
            return false;
        }

        *guard = Some(child);
        self.overlay_active.store(true, Ordering::Release);
        true
    }

    /// Cancels an active overlay child (`SIGTERM` -> wait `grace_ms` -> `SIGKILL` + reap).
    /// Holds the lock across termination so a concurrent `register_child` cannot spawn over a dying overlay.
    pub async fn cancel_active(&self, grace_ms: u64) -> OverlayCancelOutcome {
        let mut guard = self.active_child.lock().await;
        let Some(child) = guard.as_mut() else {
            self.overlay_active.store(false, Ordering::Release);
            return OverlayCancelOutcome::NotActive;
        };

        if matches!(child.try_wait(), Ok(Some(_))) {
            *guard = None;
            self.overlay_active.store(false, Ordering::Release);
            return OverlayCancelOutcome::AlreadyExited;
        }

        if let Some(raw_pid) = child.id().and_then(|id| i32::try_from(id).ok())
            && let Some(pid) = Pid::from_raw(raw_pid)
        {
            debug!(pid = raw_pid, "Sending SIGTERM to active overlay process");
            if let Err(err) = kill_process(pid, Signal::TERM) {
                warn!(error = %err, pid = raw_pid, "Failed to send SIGTERM to overlay process");
            }
        }

        let grace = Duration::from_millis(grace_ms);
        let outcome = match tokio::time::timeout(grace, child.wait()).await {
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
        };

        *guard = None;
        self.overlay_active.store(false, Ordering::Release);
        outcome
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

    #[tokio::test]
    async fn test_register_child_waits_for_cancel_active_completion() {
        let flag = Arc::new(AtomicBool::new(false));
        let mgr = Arc::new(OverlayManager::new(flag));

        let child1 = Command::new("sh")
            .arg("-c")
            .arg("trap '' TERM; exec sleep 5")
            .spawn()
            .expect("spawn term-ignoring child");
        assert!(mgr.register_child(child1).await);
        tokio::time::sleep(Duration::from_millis(50)).await;

        let mgr_cancel = Arc::clone(&mgr);
        let cancel_handle = tokio::spawn(async move { mgr_cancel.cancel_active(120).await });

        // Give cancel_active a moment to acquire the lock and enter the grace period
        tokio::time::sleep(Duration::from_millis(30)).await;

        let child2 = Command::new("sleep")
            .arg("5")
            .spawn()
            .expect("spawn replacement child");
        let start = std::time::Instant::now();
        assert!(mgr.register_child(child2).await);
        let waited = start.elapsed();

        let cancel_outcome = cancel_handle.await.expect("cancel join");
        assert_eq!(cancel_outcome, OverlayCancelOutcome::ForceKilled);
        assert!(
            waited >= Duration::from_millis(70),
            "register_child must wait until previous overlay is reaped (waited {:?})",
            waited
        );

        assert_eq!(
            mgr.cancel_active(500).await,
            OverlayCancelOutcome::CancelledGracefully
        );
    }
}
