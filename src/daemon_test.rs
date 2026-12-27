//! Integration and unit tests for `wayloop::daemon`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use anyhow::Context;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use wayloop_core::{
    CaptureAction, CaptureMode, IpcMessage, IpcResponse, ResolvedLanguage, encode_ipc_frame,
    is_valid_png_header,
};

static TEST_PORT_COUNTER: AtomicU64 = AtomicU64::new(100);

pub(super) fn get_test_paths() -> (PathBuf, PathBuf) {
    let counter = TEST_PORT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "wayloop_daemon_test_{}_{}",
        std::process::id(),
        counter
    ));
    let _ = fs::create_dir_all(&dir);
    (dir.join("test.lock"), dir.join("test.sock"))
}

pub(super) fn make_real_png(width: u32, height: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            rgba.extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, 200, 255]);
        }
    }
    wayloop_capture::CapturedFrame {
        width,
        height,
        rgba,
    }
    .to_png()
    .expect("encode test PNG")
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
            assert_eq!(status.clip_history_len, 0);
            assert!(!status.clip_picker_active);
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
pub(super) struct TestClipboardBackend {
    fail_next: AtomicBool,
    panic_next: AtomicBool,
    callbacks: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
    clear_calls: Mutex<usize>,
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
        self.callbacks.lock().expect("mock lock").push(on_cleared);
        Ok(())
    }

    fn clear(&self) -> wayloop_clipboard::ClipboardResult<()> {
        *self.clear_calls.lock().expect("clear lock") += 1;
        Ok(())
    }
}

pub(super) fn minimal_valid_png() -> Vec<u8> {
    let mut data = wayloop_core::PNG_MAGIC.to_vec();
    data.extend_from_slice(&[0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R']);
    data
}

pub(super) async fn wait_for_socket(sock_path: &Path) {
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

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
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

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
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
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes).await
            && info.has_clipboard_data
            && info.clip_history_len == 1
        {
            has_clip = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        has_clip,
        "StatusInfo must report active clipboard data and history length"
    );

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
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

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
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

    let status = crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
        .await
        .expect("Daemon still alive after task panic");
    assert!(matches!(status, IpcResponse::StatusInfo(_)));

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
    daemon_handle.await.expect("Daemon joined");
}

type SpawnCall = (Option<CaptureMode>, Option<CaptureAction>, Option<bool>);

#[derive(Debug, Default)]
pub(super) struct MockOverlaySpawner {
    fail_next: AtomicBool,
    last_call: Mutex<Option<SpawnCall>>,
    clip_spawns: Mutex<usize>,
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

    fn spawn_clip_picker(&self) -> Result<Child> {
        *self.clip_spawns.lock().unwrap() += 1;
        if self.fail_next.load(Ordering::SeqCst) {
            anyhow::bail!("simulated clip picker spawn failure");
        }
        Command::new("sleep")
            .arg("5")
            .spawn()
            .context("spawn mock clip picker")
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

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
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
        clip_spawns: Mutex::new(0),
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

    let status = crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
        .await
        .expect("Daemon still alive after spawn error");
    assert!(matches!(
        status,
        IpcResponse::StatusInfo(s) if !s.overlay_active
    ));

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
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

    let status = crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
        .await
        .expect("Daemon alive after truncated stream");
    assert!(matches!(status, IpcResponse::StatusInfo(_)));

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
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

    let status = crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
        .await
        .expect("Daemon alive after clipboard backend error");
    match status {
        IpcResponse::StatusInfo(info) => assert!(!info.has_clipboard_data),
        _ => panic!("Expected StatusInfo"),
    }

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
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

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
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

    let status = crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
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

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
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

#[tokio::test]
async fn test_clip_history_ipc_crud_pin_select_and_clear() {
    let (lock_path, sock_path) = get_test_paths();
    let hist_path = lock_path.parent().expect("parent").join("history.bin");
    let config = Config::default();
    let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

    let backend = Arc::new(TestClipboardBackend::default());
    let backend_ref = Arc::clone(&backend);
    let history = Arc::new(ClipboardHistory::new(
        config.clipboard.clone(),
        Some(hist_path.clone()),
    ));
    let text_id = history
        .record(wayloop_clipboard::ClipboardPayload::Text(
            "copied snippet".to_string(),
        ))
        .expect("seed text");

    let overlay_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    let clip_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    let spawner = Arc::new(MockOverlaySpawner::default());

    let daemon_lock = lock_path.clone();
    let daemon_sock = sock_path.clone();
    let daemon_cfg = config.clone();
    let daemon_handle = tokio::spawn(async move {
        run_daemon_for_test(
            &daemon_cfg,
            &daemon_lock,
            &daemon_sock,
            backend,
            Some(history),
            overlay_mgr,
            clip_mgr,
            spawner,
            None,
        )
        .await
        .expect("Daemon runs");
    });
    wait_for_socket(&sock_path).await;

    // Submit a PNG crop so history has both text and image.
    let png = minimal_valid_png();
    let crop_msg = IpcMessage::SubmitCrop {
        action: CaptureAction::Copy,
        width: 8,
        height: 8,
        byte_len: png.len() as u32,
    };
    let crop_resp = crate::client::send_ipc_crop(&sock_path, &crop_msg, &png, max_bytes)
        .await
        .expect("crop copy");
    assert!(matches!(crop_resp, IpcResponse::Ok { ref state } if state == "crop_received"));

    // Wait for async copy worker to record PNG.
    let mut img_id = None;
    for _ in 0..30 {
        if let Ok(IpcResponse::ClipList { entries, .. }) = crate::client::send_ipc_request(
            &sock_path,
            &IpcMessage::ClipList { limit: None },
            max_bytes,
        )
        .await
            && entries.len() == 2
        {
            img_id = Some(entries[0].id);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let img_id = img_id.expect("image entry must appear in history");

    // Pin text entry and select it to promote above image.
    let pin_resp = crate::client::send_ipc_request(
        &sock_path,
        &IpcMessage::ClipSetPin {
            id: text_id,
            pinned: true,
        },
        max_bytes,
    )
    .await
    .expect("pin resp");
    assert!(matches!(pin_resp, IpcResponse::Ok { ref state } if state == "clip_pinned"));

    let sel_resp = crate::client::send_ipc_request(
        &sock_path,
        &IpcMessage::ClipSelect { id: text_id },
        max_bytes,
    )
    .await
    .expect("select resp");
    assert!(matches!(sel_resp, IpcResponse::Ok { ref state } if state == "clip_selected"));

    let miss_resp = crate::client::send_ipc_request(
        &sock_path,
        &IpcMessage::ClipSelect { id: 9999 },
        max_bytes,
    )
    .await
    .expect("missing select resp");
    assert!(matches!(miss_resp, IpcResponse::Error { .. }));

    // Clear unpinned removes image, preserves pinned text.
    let clear_unpinned = crate::client::send_ipc_request(
        &sock_path,
        &IpcMessage::ClipClear {
            include_pinned: false,
        },
        max_bytes,
    )
    .await
    .expect("clear unpinned");
    assert!(matches!(clear_unpinned, IpcResponse::Ok { ref state } if state == "clip_cleared"));

    let list_after = crate::client::send_ipc_request(
        &sock_path,
        &IpcMessage::ClipList { limit: None },
        max_bytes,
    )
    .await
    .expect("list after clear");
    match list_after {
        IpcResponse::ClipList { entries, .. } => {
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].id, text_id);
        }
        other => panic!("Expected ClipList, got {other:?}"),
    }

    // Deleting already-removed image returns Error.
    let del_missing = crate::client::send_ipc_request(
        &sock_path,
        &IpcMessage::ClipDelete { id: img_id },
        max_bytes,
    )
    .await
    .expect("del missing");
    assert!(matches!(del_missing, IpcResponse::Error { .. }));

    // Clear all removes pinned entry and clears active clipboard.
    let clear_all = crate::client::send_ipc_request(
        &sock_path,
        &IpcMessage::ClipClear {
            include_pinned: true,
        },
        max_bytes,
    )
    .await
    .expect("clear all");
    assert!(matches!(clear_all, IpcResponse::Ok { ref state } if state == "clip_cleared"));
    assert_eq!(*backend_ref.clear_calls.lock().expect("clear lock"), 1);

    let status = crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
        .await
        .expect("status");
    assert!(matches!(
        status,
        IpcResponse::StatusInfo(s) if !s.has_clipboard_data && s.clip_history_len == 0
    ));

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
    daemon_handle.await.expect("Daemon joined");
    let _ = fs::remove_dir_all(lock_path.parent().expect("parent"));
}

#[tokio::test]
async fn test_clip_get_preview_ipc_returns_valid_png_and_handles_errors() {
    let (lock_path, sock_path) = get_test_paths();
    let config = Config::default();
    let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

    let history = Arc::new(ClipboardHistory::new(config.clipboard.clone(), None));
    let text_id = history
        .record(wayloop_clipboard::ClipboardPayload::Text(
            "text".to_string(),
        ))
        .expect("seed text");
    let png_id = history
        .record(wayloop_clipboard::ClipboardPayload::Png(Arc::from(
            make_real_png(120, 60),
        )))
        .expect("seed png");

    let backend = Arc::new(TestClipboardBackend::default());
    let overlay_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    let clip_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    let spawner = Arc::new(MockOverlaySpawner::default());

    let daemon_lock = lock_path.clone();
    let daemon_sock = sock_path.clone();
    let daemon_cfg = config.clone();
    let daemon_handle = tokio::spawn(async move {
        run_daemon_for_test(
            &daemon_cfg,
            &daemon_lock,
            &daemon_sock,
            backend,
            Some(history),
            overlay_mgr,
            clip_mgr,
            spawner,
            None,
        )
        .await
        .expect("Daemon runs");
    });
    wait_for_socket(&sock_path).await;

    let (w, h, bytes) = crate::client::fetch_clip_preview(&sock_path, png_id, 64, max_bytes)
        .await
        .expect("preview fetch succeeds");
    assert_eq!((w, h), (64, 32));
    assert!(is_valid_png_header(&bytes));

    assert!(
        crate::client::fetch_clip_preview(&sock_path, text_id, 64, max_bytes)
            .await
            .is_err()
    );
    assert!(
        crate::client::fetch_clip_preview(&sock_path, 4242, 64, max_bytes)
            .await
            .is_err()
    );

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
    daemon_handle.await.expect("Daemon joined");
    let _ = fs::remove_dir_all(lock_path.parent().expect("parent"));
}

#[tokio::test]
async fn test_open_clip_picker_toggle_and_mutual_exclusion_with_overlay() {
    let (lock_path, sock_path) = get_test_paths();
    let config = Config::default();
    let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

    let backend = Arc::new(TestClipboardBackend::default());
    let overlay_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    let clip_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    let spawner = Arc::new(MockOverlaySpawner::default());

    let daemon_lock = lock_path.clone();
    let daemon_sock = sock_path.clone();
    let daemon_cfg = config.clone();
    let daemon_handle = tokio::spawn(async move {
        run_daemon_for_test(
            &daemon_cfg,
            &daemon_lock,
            &daemon_sock,
            backend,
            None,
            overlay_mgr,
            clip_mgr,
            spawner,
            None,
        )
        .await
        .expect("Daemon runs");
    });
    wait_for_socket(&sock_path).await;

    // 1. Open clipboard picker.
    let open1 =
        crate::client::send_ipc_request(&sock_path, &IpcMessage::OpenClipboardPicker, max_bytes)
            .await
            .expect("open picker");
    assert!(matches!(open1, IpcResponse::Ok { ref state } if state == "clip_picker_started"));

    let st = crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
        .await
        .expect("status");
    assert!(matches!(
        st,
        IpcResponse::StatusInfo(s) if s.clip_picker_active && !s.overlay_active
    ));

    // 2. TriggerCapture closes picker and starts overlay.
    let trigger = IpcMessage::TriggerCapture {
        mode: None,
        action: None,
        show_toolbar: None,
    };
    let cap_resp = crate::client::send_ipc_request(&sock_path, &trigger, max_bytes)
        .await
        .expect("trigger overlay");
    assert!(matches!(cap_resp, IpcResponse::Ok { ref state } if state == "overlay_started"));

    let st2 = crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
        .await
        .expect("status 2");
    assert!(matches!(
        st2,
        IpcResponse::StatusInfo(s) if !s.clip_picker_active && s.overlay_active
    ));

    // 3. OpenClipboardPicker closes overlay and opens picker.
    let open2 =
        crate::client::send_ipc_request(&sock_path, &IpcMessage::OpenClipboardPicker, max_bytes)
            .await
            .expect("reopen picker");
    assert!(matches!(open2, IpcResponse::Ok { ref state } if state == "clip_picker_started"));

    let st3 = crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
        .await
        .expect("status 3");
    assert!(matches!(
        st3,
        IpcResponse::StatusInfo(s) if s.clip_picker_active && !s.overlay_active
    ));

    // 4. OpenClipboardPicker again toggles picker closed.
    let close =
        crate::client::send_ipc_request(&sock_path, &IpcMessage::OpenClipboardPicker, max_bytes)
            .await
            .expect("toggle close picker");
    assert!(matches!(close, IpcResponse::Ok { ref state } if state == "clip_picker_cancelled"));

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
    daemon_handle.await.expect("Daemon joined");
    let _ = fs::remove_dir_all(lock_path.parent().expect("parent"));
}

#[tokio::test]
async fn test_concurrent_trigger_and_clip_picker_mutual_exclusion() {
    let (lock_path, sock_path) = get_test_paths();
    let config = Config::default();
    let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;
    let backend = Arc::new(TestClipboardBackend::default());
    let overlay_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    let clip_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    let spawner = Arc::new(MockOverlaySpawner::default());

    let daemon_lock = lock_path.clone();
    let daemon_sock = sock_path.clone();
    let daemon_cfg = config.clone();
    let om = Arc::clone(&overlay_mgr);
    let cm = Arc::clone(&clip_mgr);
    let sp = Arc::clone(&spawner);
    let daemon_handle = tokio::spawn(async move {
        run_daemon_for_test(
            &daemon_cfg,
            &daemon_lock,
            &daemon_sock,
            backend,
            None,
            om,
            cm,
            sp,
            None,
        )
        .await
        .expect("Daemon runs");
    });
    wait_for_socket(&sock_path).await;

    for _ in 0..8 {
        let s1 = sock_path.clone();
        let s2 = sock_path.clone();
        let t1 = tokio::spawn(async move {
            crate::client::send_ipc_request(
                &s1,
                &IpcMessage::TriggerCapture {
                    mode: None,
                    action: None,
                    show_toolbar: None,
                },
                max_bytes,
            )
            .await
            .expect("trigger ok")
        });
        let t2 = tokio::spawn(async move {
            crate::client::send_ipc_request(&s2, &IpcMessage::OpenClipboardPicker, max_bytes)
                .await
                .expect("clip picker ok")
        });
        let (r1, r2) = tokio::join!(t1, t2);
        assert!(matches!(r1.expect("j1"), IpcResponse::Ok { .. }));
        assert!(matches!(r2.expect("j2"), IpcResponse::Ok { .. }));
        let st = crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
            .await
            .expect("status ok");
        match st {
            IpcResponse::StatusInfo(info) => {
                assert!(
                    !(info.overlay_active && info.clip_picker_active),
                    "overlay and clip picker must NEVER both be active simultaneously: {info:?}"
                );
            }
            other => panic!("unexpected status: {other:?}"),
        }
    }

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
    daemon_handle.await.expect("Daemon joined");
    let _ = fs::remove_dir_all(lock_path.parent().expect("parent"));
}

#[tokio::test]
async fn test_reload_config_updates_clipboard_settings_and_rejects_malformed_toml() {
    let (lock_path, sock_path) = get_test_paths();
    let cfg_path = lock_path.parent().expect("parent").join("config.toml");
    let mut config = Config::default();
    config.general.language = wayloop_core::LanguagePreference::En;
    config.clipboard.persist = false;
    config.clipboard.max_memory_mb = 32;
    config.save_to_path(&cfg_path).expect("write initial cfg");

    let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;
    let backend = Arc::new(TestClipboardBackend::default());
    let overlay_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    let clip_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
    let spawner = Arc::new(MockOverlaySpawner::default());

    let daemon_lock = lock_path.clone();
    let daemon_sock = sock_path.clone();
    let daemon_cfg = config.clone();
    let daemon_cfg_path = cfg_path.clone();
    let daemon_handle = tokio::spawn(async move {
        run_daemon_for_test(
            &daemon_cfg,
            &daemon_lock,
            &daemon_sock,
            backend,
            None,
            overlay_mgr,
            clip_mgr,
            spawner,
            Some(daemon_cfg_path),
        )
        .await
        .expect("Daemon runs");
    });
    wait_for_socket(&sock_path).await;

    // Update config on disk: enable persist and increase memory limit to 128 MB.
    let mut updated = config.clone();
    updated.clipboard.persist = true;
    updated.clipboard.max_memory_mb = 128;
    updated.save_to_path(&cfg_path).expect("write updated cfg");

    let reload_resp =
        crate::client::send_ipc_request(&sock_path, &IpcMessage::ReloadConfig, max_bytes)
            .await
            .expect("reload resp");
    assert!(matches!(reload_resp, IpcResponse::Ok { ref state } if state == "config_reloaded"));

    let list_resp = crate::client::send_ipc_request(
        &sock_path,
        &IpcMessage::ClipList { limit: None },
        max_bytes,
    )
    .await
    .expect("list resp");
    match list_resp {
        IpcResponse::ClipList {
            persist,
            max_memory_bytes,
            ..
        } => {
            assert!(persist);
            assert_eq!(max_memory_bytes, 128 * 1024 * 1024);
        }
        other => panic!("Expected ClipList, got {other:?}"),
    }

    // Corrupt config must return Error and keep previous valid state untouched.
    fs::write(&cfg_path, "[clipboard\npersist = \"nope\"").expect("write broken cfg");
    let bad_reload =
        crate::client::send_ipc_request(&sock_path, &IpcMessage::ReloadConfig, max_bytes)
            .await
            .expect("bad reload resp");
    assert!(matches!(bad_reload, IpcResponse::Error { .. }));

    let list_still = crate::client::send_ipc_request(
        &sock_path,
        &IpcMessage::ClipList { limit: None },
        max_bytes,
    )
    .await
    .expect("list still valid");
    match list_still {
        IpcResponse::ClipList {
            persist,
            max_memory_bytes,
            ..
        } => {
            assert!(persist);
            assert_eq!(max_memory_bytes, 128 * 1024 * 1024);
        }
        other => panic!("Expected ClipList, got {other:?}"),
    }

    // Also verify messages resolution helper keeps valid language.
    let _ = get_messages(ResolvedLanguage::En);

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
    daemon_handle.await.expect("Daemon joined");
    let _ = fs::remove_dir_all(lock_path.parent().expect("parent"));
}

#[tokio::test]
async fn test_submit_crop_both_copies_and_saves_atomically() {
    let (lock_path, sock_path) = get_test_paths();
    let save_dir = std::env::temp_dir().join(format!(
        "wayloop_both_save_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&save_dir);
    let mut config = Config::default();
    config.storage.save_dir = save_dir.to_string_lossy().to_string();
    config.notifications.on_save = false;
    config.notifications.on_copy = false;
    let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

    let daemon_lock = lock_path.clone();
    let daemon_sock = sock_path.clone();
    let daemon_cfg = config.clone();
    let backend = Arc::new(TestClipboardBackend::default());
    let backend_check = Arc::clone(&backend);
    let daemon_handle = tokio::spawn(async move {
        run_daemon_with_backend(&daemon_cfg, &daemon_lock, &daemon_sock, backend)
            .await
            .expect("Daemon runs");
    });
    wait_for_socket(&sock_path).await;

    let png = minimal_valid_png();
    let msg = IpcMessage::SubmitCrop {
        action: CaptureAction::Both,
        width: 10,
        height: 10,
        byte_len: png.len() as u32,
    };
    let resp = crate::client::send_ipc_crop(&sock_path, &msg, &png, max_bytes)
        .await
        .expect("SubmitCrop both succeeds");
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

    for _ in 0..30 {
        if !backend_check
            .callbacks
            .lock()
            .expect("mock lock")
            .is_empty()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(backend_check.callbacks.lock().expect("mock lock").len(), 1);

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
    daemon_handle.await.expect("Daemon joined");
    let _ = fs::remove_dir_all(&save_dir);
}

#[tokio::test]
async fn test_submit_crop_both_partial_failure_still_saves_on_clipboard_error() {
    let (lock_path, sock_path) = get_test_paths();
    let save_dir = std::env::temp_dir().join(format!(
        "wayloop_both_partial_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&save_dir);
    let mut config = Config::default();
    config.storage.save_dir = save_dir.to_string_lossy().to_string();
    config.notifications.on_save = false;
    config.notifications.on_copy = false;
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
        action: CaptureAction::Both,
        width: 10,
        height: 10,
        byte_len: png.len() as u32,
    };
    let resp = crate::client::send_ipc_crop(&sock_path, &msg, &png, max_bytes)
        .await
        .expect("SubmitCrop both accepted");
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
    let path = saved_file.expect("File must still be saved even when clipboard fails");
    assert_eq!(fs::read(&path).expect("read saved"), png);

    let status = crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
        .await
        .expect("Daemon still responds after partial failure");
    assert!(matches!(status, IpcResponse::StatusInfo(_)));

    let _ = crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
    daemon_handle.await.expect("Daemon joined");
    let _ = fs::remove_dir_all(&save_dir);
}
