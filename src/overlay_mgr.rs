//! Overlay and clipboard picker child process lifecycle management with prompt reaping
//! and a unified transition lock to prevent TOCTOU races between exclusive layer-shell UIs.

use anyhow::Result;
use rustix::process::{Pid, Signal, kill_process};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::process::Child;
use tokio::sync::{Mutex, oneshot};
use tracing::{debug, warn};

/// Mutually exclusive interactive layer-shell UI process kinds managed by the daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveUiKind {
    /// Fullscreen capture selection overlay (`wayloop __overlay`).
    Overlay,
    /// Clipboard history picker popup (`wayloop __clip`).
    ClipPicker,
}

/// Outcome of attempting to cancel an active UI child process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayCancelOutcome {
    /// Child terminated cleanly after receiving `SIGTERM` within the grace period.
    CancelledGracefully,
    /// Child exceeded the grace period and was terminated with `SIGKILL`.
    ForceKilled,
    /// Child had already exited before cancellation was requested.
    AlreadyExited,
    /// No child process was active.
    NotActive,
}

/// Result of an atomic toggle-or-spawn transition under [`UiProcessManager`].
#[derive(Debug)]
pub enum UiToggleOutcome {
    /// The requested UI kind was already running and was cancelled.
    Cancelled,
    /// A new child process for the requested UI kind was spawned and registered.
    Started,
    /// Spawning the new child process failed.
    SpawnFailed(anyhow::Error),
}

type CancelRequest = (u64, oneshot::Sender<OverlayCancelOutcome>);

enum Slot {
    Empty,
    Running {
        generation: u64,
        cancel_tx: oneshot::Sender<CancelRequest>,
    },
    Exited,
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("Empty"),
            Self::Running { generation, .. } => f
                .debug_struct("Running")
                .field("generation", generation)
                .finish(),
            Self::Exited => f.write_str("Exited"),
        }
    }
}

/// Manages one UI child process slot with a background reaper task so naturally exited
/// children are reaped promptly without waiting for a subsequent IPC call (no `<defunct>` zombies).
#[derive(Debug)]
pub struct OverlayManager {
    lifecycle_lock: Mutex<()>,
    slot: Arc<StdMutex<Slot>>,
    next_generation: AtomicU64,
    overlay_active: Arc<AtomicBool>,
}

impl OverlayManager {
    /// Creates a new `OverlayManager` sharing the daemon's active flag.
    pub fn new(overlay_active: Arc<AtomicBool>) -> Self {
        Self {
            lifecycle_lock: Mutex::new(()),
            slot: Arc::new(StdMutex::new(Slot::Empty)),
            next_generation: AtomicU64::new(1),
            overlay_active,
        }
    }

    fn lock_slot(&self) -> std::sync::MutexGuard<'_, Slot> {
        match self.slot.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                warn!("Recovering poisoned UI child slot mutex");
                poisoned.into_inner()
            }
        }
    }

    /// Returns whether a child process is currently alive (updated immediately on exit by the reaper).
    pub fn is_active(&self) -> bool {
        self.overlay_active.load(Ordering::Acquire)
    }

    /// Synchronizes slot state after checking whether the registered child has exited.
    pub async fn refresh_active(&self) -> bool {
        let _guard = self.lifecycle_lock.lock().await;
        let mut slot = self.lock_slot();
        match *slot {
            Slot::Running { .. } => {
                self.overlay_active.store(true, Ordering::Release);
                true
            }
            Slot::Exited => {
                *slot = Slot::Empty;
                self.overlay_active.store(false, Ordering::Release);
                false
            }
            Slot::Empty => {
                self.overlay_active.store(false, Ordering::Release);
                false
            }
        }
    }

    /// Registers a spawned child process if no other child is currently running in this slot.
    /// Spawns a background reaper task that immediately calls `child.wait()` upon exit or cancel.
    pub async fn register_child(&self, mut child: Child) -> bool {
        let _guard = self.lifecycle_lock.lock().await;
        let already_running = matches!(*self.lock_slot(), Slot::Running { .. });
        if already_running {
            warn!("Rejecting duplicate overlay child because another overlay is already active");
            let _ = child.kill().await;
            let _ = child.wait().await;
            return false;
        }

        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        let (cancel_tx, cancel_rx) = oneshot::channel::<CancelRequest>();
        {
            let mut slot = self.lock_slot();
            *slot = Slot::Running {
                generation,
                cancel_tx,
            };
        }
        self.overlay_active.store(true, Ordering::Release);

        let slot_ref = Arc::clone(&self.slot);
        let active_flag = Arc::clone(&self.overlay_active);
        tokio::spawn(reap_child_task(
            child,
            generation,
            cancel_rx,
            slot_ref,
            active_flag,
        ));
        true
    }

    /// Cancels an active child (`SIGTERM` -> wait `grace_ms` -> `SIGKILL` + reap).
    /// Holds `lifecycle_lock` across termination so a concurrent `register_child` waits for reaping.
    pub async fn cancel_active(&self, grace_ms: u64) -> OverlayCancelOutcome {
        let _guard = self.lifecycle_lock.lock().await;
        let cancel_tx = {
            let mut slot = self.lock_slot();
            match std::mem::replace(&mut *slot, Slot::Empty) {
                Slot::Empty => {
                    self.overlay_active.store(false, Ordering::Release);
                    return OverlayCancelOutcome::NotActive;
                }
                Slot::Exited => {
                    self.overlay_active.store(false, Ordering::Release);
                    return OverlayCancelOutcome::AlreadyExited;
                }
                Slot::Running { cancel_tx, .. } => cancel_tx,
            }
        };

        let (reply_tx, reply_rx) = oneshot::channel();
        if cancel_tx.send((grace_ms, reply_tx)).is_err() {
            self.overlay_active.store(false, Ordering::Release);
            return OverlayCancelOutcome::AlreadyExited;
        }

        let outcome = reply_rx
            .await
            .unwrap_or(OverlayCancelOutcome::AlreadyExited);
        self.overlay_active.store(false, Ordering::Release);
        outcome
    }

    /// Terminates any active child during daemon shutdown.
    pub async fn shutdown_active(&self, grace_ms: u64) {
        let _ = self.cancel_active(grace_ms).await;
    }
}

async fn reap_child_task(
    mut child: Child,
    generation: u64,
    cancel_rx: oneshot::Receiver<CancelRequest>,
    slot: Arc<StdMutex<Slot>>,
    active_flag: Arc<AtomicBool>,
) {
    tokio::select! {
        wait_res = child.wait() => {
            if let Err(err) = wait_res {
                warn!(error = %err, "Error waiting on naturally exited UI child");
            }
            let mut guard = match slot.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            if matches!(*guard, Slot::Running { generation: cur, .. } if cur == generation) {
                *guard = Slot::Exited;
                active_flag.store(false, Ordering::Release);
            }
        }
        cancel_msg = cancel_rx => {
            let Ok((grace_ms, reply_tx)) = cancel_msg else {
                // Slot dropped unexpectedly; ensure child is reaped rather than leaked.
                let _ = child.kill().await;
                let _ = child.wait().await;
                active_flag.store(false, Ordering::Release);
                return;
            };

            let outcome = terminate_and_reap(&mut child, grace_ms).await;
            active_flag.store(false, Ordering::Release);
            let _ = reply_tx.send(outcome);
        }
    }
}

async fn terminate_and_reap(child: &mut Child, grace_ms: u64) -> OverlayCancelOutcome {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return OverlayCancelOutcome::AlreadyExited;
    }

    if let Some(raw_pid) = child.id().and_then(|id| i32::try_from(id).ok())
        && let Some(pid) = Pid::from_raw(raw_pid)
    {
        debug!(pid = raw_pid, "Sending SIGTERM to active UI child process");
        if let Err(err) = kill_process(pid, Signal::TERM) {
            warn!(error = %err, pid = raw_pid, "Failed to send SIGTERM to UI child process");
        }
    }

    let grace = Duration::from_millis(grace_ms);
    match tokio::time::timeout(grace, child.wait()).await {
        Ok(Ok(_status)) => {
            debug!("UI child process exited gracefully after SIGTERM");
            OverlayCancelOutcome::CancelledGracefully
        }
        Ok(Err(err)) => {
            warn!(error = %err, "Error waiting for UI child process after SIGTERM");
            OverlayCancelOutcome::AlreadyExited
        }
        Err(_) => {
            warn!(
                grace_ms,
                "UI child process did not exit within grace period; escalating to SIGKILL"
            );
            let _ = child.kill().await;
            let _ = child.wait().await;
            OverlayCancelOutcome::ForceKilled
        }
    }
}

/// Serializes transitions between mutually exclusive interactive UI processes (`__overlay`, `__clip`).
#[derive(Debug)]
pub struct UiProcessManager {
    transition_lock: Mutex<()>,
    shutting_down: AtomicBool,
    overlay: Arc<OverlayManager>,
    clip: Arc<OverlayManager>,
}

impl UiProcessManager {
    /// Creates a unified manager coordinating the overlay and clipboard picker child slots.
    pub fn new(overlay: Arc<OverlayManager>, clip: Arc<OverlayManager>) -> Self {
        Self {
            transition_lock: Mutex::new(()),
            shutting_down: AtomicBool::new(false),
            overlay,
            clip,
        }
    }

    /// Marks the manager as shutting down so queued `toggle_or_spawn` calls cannot spawn orphans.
    pub fn mark_shutting_down(&self) {
        self.shutting_down.store(true, Ordering::Release);
    }

    /// Returns which UI kind is currently active, if any.
    pub fn active_kind(&self) -> Option<ActiveUiKind> {
        if self.overlay.is_active() {
            Some(ActiveUiKind::Overlay)
        } else if self.clip.is_active() {
            Some(ActiveUiKind::ClipPicker)
        } else {
            None
        }
    }

    /// Refreshes both UI child slots and returns `(overlay_active, clip_picker_active)`.
    pub async fn refresh_all(&self) -> (bool, bool) {
        let _guard = self.transition_lock.lock().await;
        let overlay_active = self.overlay.refresh_active().await;
        let clip_active = self.clip.refresh_active().await;
        (overlay_active, clip_active)
    }

    /// Atomically toggles `kind` (cancelling if already running, otherwise closing the opposite UI,
    /// spawning a replacement via `spawn_fn`, and registering it under one lock).
    pub async fn toggle_or_spawn<F>(
        &self,
        kind: ActiveUiKind,
        grace_ms: u64,
        spawn_fn: F,
    ) -> UiToggleOutcome
    where
        F: FnOnce() -> Result<Child>,
    {
        let _guard = self.transition_lock.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return UiToggleOutcome::Cancelled;
        }
        let (target, other) = match kind {
            ActiveUiKind::Overlay => (&self.overlay, &self.clip),
            ActiveUiKind::ClipPicker => (&self.clip, &self.overlay),
        };

        match target.cancel_active(grace_ms).await {
            OverlayCancelOutcome::CancelledGracefully | OverlayCancelOutcome::ForceKilled => {
                UiToggleOutcome::Cancelled
            }
            OverlayCancelOutcome::AlreadyExited | OverlayCancelOutcome::NotActive => {
                // Ensure the opposite exclusive layer-shell UI is fully reaped before spawning.
                let _ = other.cancel_active(grace_ms).await;
                match spawn_fn() {
                    Ok(child) => {
                        if target.register_child(child).await {
                            UiToggleOutcome::Started
                        } else {
                            UiToggleOutcome::Cancelled
                        }
                    }
                    Err(err) => UiToggleOutcome::SpawnFailed(err),
                }
            }
        }
    }

    /// Terminates any active UI child processes during daemon shutdown.
    pub async fn shutdown_active(&self, grace_ms: u64) {
        let _guard = self.transition_lock.lock().await;
        self.shutting_down.store(true, Ordering::Release);
        self.overlay.shutdown_active(grace_ms).await;
        self.clip.shutdown_active(grace_ms).await;
    }
}

#[cfg(test)]
#[path = "overlay_mgr_test.rs"]
mod tests;
