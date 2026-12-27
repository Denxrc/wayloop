#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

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

#[tokio::test]
async fn test_register_child_rejects_duplicate_and_reaps_it() {
    let flag = Arc::new(AtomicBool::new(false));
    let mgr = OverlayManager::new(flag);

    let first = Command::new("sleep")
        .arg("5")
        .spawn()
        .expect("spawn first sleep");
    assert!(mgr.register_child(first).await);
    assert!(mgr.is_active());

    let duplicate = Command::new("sleep")
        .arg("5")
        .spawn()
        .expect("spawn duplicate sleep");
    assert!(!mgr.register_child(duplicate).await);
    assert!(mgr.is_active());

    assert_eq!(
        mgr.cancel_active(500).await,
        OverlayCancelOutcome::CancelledGracefully
    );
    assert!(!mgr.is_active());
}

#[tokio::test]
async fn test_refresh_active_and_cancel_already_exited_child() {
    let flag = Arc::new(AtomicBool::new(false));
    let mgr = OverlayManager::new(flag);

    let exited_for_cancel = Command::new("true").spawn().expect("spawn true");
    assert!(mgr.register_child(exited_for_cancel).await);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        mgr.cancel_active(200).await,
        OverlayCancelOutcome::AlreadyExited
    );
    assert!(!mgr.is_active());

    let exited_for_refresh = Command::new("true").spawn().expect("spawn true");
    assert!(mgr.register_child(exited_for_refresh).await);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!mgr.refresh_active().await);
    assert!(!mgr.is_active());
}

#[tokio::test]
async fn test_exited_overlay_child_is_reaped_without_status_call() {
    let flag = Arc::new(AtomicBool::new(false));
    let mgr = OverlayManager::new(flag);

    let child = Command::new("true").spawn().expect("spawn true");
    let pid = child.id().expect("child pid");
    assert!(mgr.register_child(child).await);

    // Wait for the background reaper without calling refresh_active() or cancel_active().
    let mut reaped = false;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        if !mgr.is_active() {
            reaped = true;
            break;
        }
    }
    assert!(
        reaped,
        "naturally exited child (pid {pid}) must clear active state without refresh_active()"
    );

    let stat_path = format!("/proc/{pid}/stat");
    if let Ok(stat) = std::fs::read_to_string(&stat_path) {
        assert!(
            !stat.contains(") Z "),
            "exited child must not remain a zombie: {stat}"
        );
    }
}

#[tokio::test]
async fn test_toggle_or_spawn_rejects_spawn_after_shutdown_active() {
    let overlay_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    let clip_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    let ui_mgr = UiProcessManager::new(overlay_mgr, clip_mgr);

    ui_mgr.shutdown_active(100).await;

    let spawn_called = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&spawn_called);
    let outcome = ui_mgr
        .toggle_or_spawn(ActiveUiKind::Overlay, 100, move || {
            flag.store(true, Ordering::Release);
            Ok(Command::new("sleep").arg("5").spawn()?)
        })
        .await;

    assert!(matches!(outcome, UiToggleOutcome::Cancelled));
    assert!(
        !spawn_called.load(Ordering::Acquire),
        "spawn_fn must not run after shutdown_active()"
    );
}
