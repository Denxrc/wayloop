//! Unit and integration tests for `wayloop::daemon::actions`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

#[cfg(any(feature = "google-lens", feature = "local-ocr"))]
use super::*;
#[cfg(feature = "google-lens")]
use crate::daemon::tests::{TestClipboardBackend, get_test_paths, make_real_png, wait_for_socket};
#[cfg(feature = "google-lens")]
use crate::daemon::{
    MAX_CONCURRENT_IPC_CONNECTIONS, MAX_INFLIGHT_CROP_TASKS, MAX_INFLIGHT_LENS_SESSIONS,
    SelfExeOverlaySpawner, run_daemon_with_launcher_for_test,
};
#[cfg(feature = "google-lens")]
use crate::overlay_mgr::{OverlayManager, UiProcessManager};
#[cfg(feature = "google-lens")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(feature = "google-lens")]
use std::sync::{Mutex, RwLock};
#[cfg(feature = "google-lens")]
use std::time::{Duration, Instant};
#[cfg(feature = "google-lens")]
use tokio::sync::{Semaphore, broadcast};
#[cfg(feature = "google-lens")]
use wayloop_clipboard::ClipboardManager;
#[cfg(feature = "google-lens")]
use wayloop_core::{IpcMessage, IpcResponse, ResolvedLanguage, get_messages};

#[cfg(feature = "google-lens")]
mod lens_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use wayloop_providers::{
        AllowlistHint, BoxFuture, BrowserLauncher, LaunchedBrowser, ProviderError, ProviderResult,
    };

    struct TestBrowserLauncher {
        calls: Arc<AtomicUsize>,
        seen_url: Arc<Mutex<Option<String>>>,
        fetch_and_ack: bool,
    }

    impl BrowserLauncher for TestBrowserLauncher {
        fn spawn_url(&self, url: &str) -> ProviderResult<LaunchedBrowser> {
            self.calls.fetch_add(1, Ordering::AcqRel);
            *self.seen_url.lock().expect("seen_url lock") = Some(url.to_string());
            if self.fetch_and_ack {
                let owned = url.to_string();
                tokio::spawn(async move {
                    let rest = owned
                        .strip_prefix("http://127.0.0.1:")
                        .expect("loopback prefix");
                    let (port_str, path) = rest.split_once('/').expect("port/path");
                    let port: u16 = port_str.parse().expect("port");
                    let token = path.strip_prefix("s/").expect("token");
                    for req in [
                        format!("GET /s/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                        format!("GET /i/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                        format!(
                            "POST /ack/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n"
                        ),
                    ] {
                        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)).await {
                            let _ = s.write_all(req.as_bytes()).await;
                            let mut buf = Vec::new();
                            let _ = s.read_to_end(&mut buf).await;
                        }
                    }
                });
            }
            let wait_exit: BoxFuture<'static, ProviderResult<std::process::ExitStatus>> =
                Box::pin(std::future::pending());
            Ok(LaunchedBrowser {
                command: "test-browser".to_string(),
                wait_exit,
            })
        }
    }

    fn silent_config() -> Config {
        let mut cfg = Config::default();
        cfg.notifications.on_save = false;
        cfg.notifications.on_copy = false;
        cfg.notifications.on_error = false;
        cfg
    }

    #[tokio::test]
    async fn test_daemon_lens_action_dispatches_and_completes() {
        let (lock_path, sock_path) = get_test_paths();
        let cfg = silent_config();
        let calls = Arc::new(AtomicUsize::new(0));
        let seen_url = Arc::new(Mutex::new(None));
        let launcher = Arc::new(TestBrowserLauncher {
            calls: Arc::clone(&calls),
            seen_url: Arc::clone(&seen_url),
            fetch_and_ack: true,
        });
        let overlay_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
        let clip_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_handle = tokio::spawn({
            let cfg = cfg.clone();
            let lock_path = lock_path.clone();
            let sock_path = sock_path.clone();
            async move {
                run_daemon_with_launcher_for_test(
                    &cfg,
                    &lock_path,
                    &sock_path,
                    Arc::new(TestClipboardBackend::default()),
                    None,
                    overlay_mgr,
                    clip_mgr,
                    Arc::new(SelfExeOverlaySpawner),
                    None,
                    launcher,
                )
                .await
                .expect("daemon runs");
            }
        });
        wait_for_socket(&sock_path).await;

        let png = make_real_png(32, 32);
        let msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Lens,
            width: 32,
            height: 32,
            byte_len: png.len() as u32,
        };
        let resp = crate::client::send_ipc_crop(&sock_path, &msg, &png, max_bytes)
            .await
            .expect("submit lens");
        assert!(matches!(resp, IpcResponse::Ok { ref state } if state == "crop_received"));

        for _ in 0..50 {
            if calls.load(Ordering::Acquire) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(calls.load(Ordering::Acquire), 1);
        let url = seen_url
            .lock()
            .expect("seen_url lock")
            .clone()
            .expect("URL recorded");
        assert!(url.starts_with("http://127.0.0.1:"));

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        daemon_handle.await.expect("daemon joined");
    }

    #[tokio::test]
    async fn test_daemon_lens_offline_only_blocks() {
        let (lock_path, sock_path) = get_test_paths();
        let mut cfg = silent_config();
        cfg.security.offline_only = true;
        let calls = Arc::new(AtomicUsize::new(0));
        let launcher = Arc::new(TestBrowserLauncher {
            calls: Arc::clone(&calls),
            seen_url: Arc::new(Mutex::new(None)),
            fetch_and_ack: false,
        });
        let overlay_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
        let clip_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_handle = tokio::spawn({
            let cfg = cfg.clone();
            let lock_path = lock_path.clone();
            let sock_path = sock_path.clone();
            async move {
                run_daemon_with_launcher_for_test(
                    &cfg,
                    &lock_path,
                    &sock_path,
                    Arc::new(TestClipboardBackend::default()),
                    None,
                    overlay_mgr,
                    clip_mgr,
                    Arc::new(SelfExeOverlaySpawner),
                    None,
                    launcher,
                )
                .await
                .expect("daemon runs");
            }
        });
        wait_for_socket(&sock_path).await;

        let png = make_real_png(24, 24);
        let msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Lens,
            width: 24,
            height: 24,
            byte_len: png.len() as u32,
        };
        let _ = crate::client::send_ipc_crop(&sock_path, &msg, &png, max_bytes)
            .await
            .expect("ipc succeeds");
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(calls.load(Ordering::Acquire), 0);

        let status =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_bytes)
                .await
                .expect("daemon remains healthy");
        assert!(matches!(status, IpcResponse::StatusInfo(_)));

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        daemon_handle.await.expect("daemon joined");
    }

    #[test]
    fn test_daemon_lens_format_provider_error_includes_hints() {
        let en = get_messages(ResolvedLanguage::En);
        let ru = get_messages(ResolvedLanguage::Ru);

        let bare = ProviderError::DisallowedTargetUrl {
            url: "https://www.google.com/searchbyimage/upload".to_string(),
            reason: "not allowed".to_string(),
            hint: Some(AllowlistHint::BareHostnameRequired {
                offending_entry: "https://www.google.com/searchbyimage/upload".to_string(),
                expected_host: "www.google.com".to_string(),
            }),
        };
        let bare_en = format_provider_error(&bare, en);
        let bare_ru = format_provider_error(&bare, ru);
        assert!(bare_en.contains("www.google.com"));
        assert!(bare_en.contains(en.lens_hint_bare_host));
        assert!(bare_ru.contains(ru.lens_hint_bare_host));
        assert!(bare_ru.contains("найдено"));
        assert!(bare_ru.contains("ожидается"));
        assert!(!bare_ru.contains("found "));
        assert!(!bare_ru.contains("expected "));

        let www = ProviderError::DisallowedTargetUrl {
            url: "https://www.bing.com/images/search".to_string(),
            reason: "not allowed".to_string(),
            hint: Some(AllowlistHint::MissingWwwPrefix {
                expected_host: "www.bing.com".to_string(),
            }),
        };
        let www_en = format_provider_error(&www, en);
        let www_ru = format_provider_error(&www, ru);
        assert!(www_en.contains("www.bing.com"));
        assert!(www_en.contains(en.lens_hint_missing_www));
        assert!(www_ru.contains(ru.lens_hint_missing_www));
        assert!(www_ru.contains("ожидается"));
        assert!(!www_ru.contains("expected "));

        let add = ProviderError::DisallowedTargetUrl {
            url: "https://www.bing.com/images/search".to_string(),
            reason: "not allowed".to_string(),
            hint: Some(AllowlistHint::AddExactHost {
                expected_host: "www.bing.com".to_string(),
            }),
        };
        assert!(format_provider_error(&add, en).contains("www.bing.com"));
        assert!(format_provider_error(&add, en).contains(en.lens_hint_add_host));
        assert!(format_provider_error(&add, ru).contains(ru.lens_hint_add_host));

        let launch = ProviderError::BrowserLaunchFailed {
            command: "my-opener".to_string(),
            exit_code: Some(4),
            reason: "exited with exit status: 4".to_string(),
        };
        let launch_en = format_provider_error(&launch, en);
        let launch_ru = format_provider_error(&launch, ru);
        assert!(launch_en.contains("my-opener"));
        assert!(launch_en.contains("exit code 4"));
        assert!(launch_ru.contains("my-opener"));
        assert!(launch_ru.contains("код выхода 4"));
        assert!(!launch_ru.contains("exited with"));

        let timeout = ProviderError::Timeout { timeout_secs: 15 };
        assert!(format_provider_error(&timeout, en).contains("(15s)"));
        assert!(format_provider_error(&timeout, ru).contains("(15с)"));

        let client = ProviderError::ClientReportedFailure(
            "trampoline script reported upload error".to_string(),
        );
        let client_ru = format_provider_error(&client, ru);
        assert_eq!(client_ru, ru.lens_client_failed);
        assert!(!client_ru.contains("trampoline script"));
    }

    #[tokio::test]
    async fn test_daemon_hung_lens_sessions_do_not_block_copy() {
        let (lock_path, sock_path) = get_test_paths();
        let mut cfg = silent_config();
        cfg.providers.google_lens.timeout_secs = 30;
        let calls = Arc::new(AtomicUsize::new(0));
        let launcher = Arc::new(TestBrowserLauncher {
            calls: Arc::clone(&calls),
            seen_url: Arc::new(Mutex::new(None)),
            fetch_and_ack: false,
        });
        let backend = Arc::new(TestClipboardBackend::default());
        let overlay_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
        let clip_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_handle = tokio::spawn({
            let cfg = cfg.clone();
            let lock_path = lock_path.clone();
            let sock_path = sock_path.clone();
            let backend = Arc::clone(&backend);
            async move {
                run_daemon_with_launcher_for_test(
                    &cfg,
                    &lock_path,
                    &sock_path,
                    backend,
                    None,
                    overlay_mgr,
                    clip_mgr,
                    Arc::new(SelfExeOverlaySpawner),
                    None,
                    launcher,
                )
                .await
                .expect("daemon runs");
            }
        });
        wait_for_socket(&sock_path).await;

        let png = make_real_png(24, 24);
        for _ in 0..4 {
            let msg = IpcMessage::SubmitCrop {
                action: CaptureAction::Lens,
                width: 24,
                height: 24,
                byte_len: png.len() as u32,
            };
            let resp = crate::client::send_ipc_crop(&sock_path, &msg, &png, max_bytes)
                .await
                .expect("lens accepted");
            assert!(matches!(resp, IpcResponse::Ok { .. }));
        }

        for _ in 0..50 {
            if calls.load(Ordering::Acquire) == 4 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(calls.load(Ordering::Acquire), 4);

        let copy_msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Copy,
            width: 24,
            height: 24,
            byte_len: png.len() as u32,
        };
        let copy_resp = crate::client::send_ipc_crop(&sock_path, &copy_msg, &png, max_bytes)
            .await
            .expect("copy must not be blocked by hung lens sessions");
        assert!(matches!(copy_resp, IpcResponse::Ok { ref state } if state == "crop_received"));

        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        tokio::time::timeout(Duration::from_secs(2), daemon_handle)
            .await
            .expect("daemon must shut down promptly")
            .expect("daemon joined");
    }

    #[tokio::test]
    async fn test_daemon_stop_cancels_active_lens_session() {
        let (lock_path, sock_path) = get_test_paths();
        let mut cfg = silent_config();
        cfg.providers.google_lens.timeout_secs = 60;
        let calls = Arc::new(AtomicUsize::new(0));
        let launcher = Arc::new(TestBrowserLauncher {
            calls: Arc::clone(&calls),
            seen_url: Arc::new(Mutex::new(None)),
            fetch_and_ack: false,
        });
        let overlay_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
        let clip_mgr = Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false))));
        let max_bytes = wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES;

        let daemon_handle = tokio::spawn({
            let cfg = cfg.clone();
            let lock_path = lock_path.clone();
            let sock_path = sock_path.clone();
            async move {
                run_daemon_with_launcher_for_test(
                    &cfg,
                    &lock_path,
                    &sock_path,
                    Arc::new(TestClipboardBackend::default()),
                    None,
                    overlay_mgr,
                    clip_mgr,
                    Arc::new(SelfExeOverlaySpawner),
                    None,
                    launcher,
                )
                .await
                .expect("daemon runs");
            }
        });
        wait_for_socket(&sock_path).await;

        let png = make_real_png(24, 24);
        let msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Lens,
            width: 24,
            height: 24,
            byte_len: png.len() as u32,
        };
        let _ = crate::client::send_ipc_crop(&sock_path, &msg, &png, max_bytes)
            .await
            .expect("lens submitted");

        for _ in 0..50 {
            if calls.load(Ordering::Acquire) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let start = Instant::now();
        let _ =
            crate::client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_bytes).await;
        tokio::time::timeout(Duration::from_secs(2), daemon_handle)
            .await
            .expect("stop must cancel active lens session promptly")
            .expect("daemon joined");
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn test_daemon_lens_skips_launch_if_shutdown_fired_before_launch() {
        let cfg = silent_config();
        let calls = Arc::new(AtomicUsize::new(0));
        let launcher = Arc::new(TestBrowserLauncher {
            calls: Arc::clone(&calls),
            seen_url: Arc::new(Mutex::new(None)),
            fetch_and_ack: false,
        });
        let (shutdown_tx, _) = broadcast::channel::<()>(1);
        let state = Arc::new(DaemonState {
            start_time: Instant::now(),
            config: RwLock::new(cfg.clone()),
            config_path: None,
            config_reload_lock: tokio::sync::Mutex::new(()),
            last_config_meta: Mutex::new(None),
            clipboard: Arc::new(ClipboardManager::new(Arc::new(
                TestClipboardBackend::default(),
            ))),
            dbus_conn: crate::notify::new_shared_connection(),
            ui_mgr: Arc::new(UiProcessManager::new(
                Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false)))),
                Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false)))),
            )),
            overlay_spawner: Arc::new(SelfExeOverlaySpawner),
            reload_config_from_disk: false,
            ipc_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_IPC_CONNECTIONS)),
            crop_semaphore: Arc::new(Semaphore::new(MAX_INFLIGHT_CROP_TASKS)),
            lens_semaphore: Arc::new(Semaphore::new(MAX_INFLIGHT_LENS_SESSIONS)),
            browser_launcher: launcher,
            #[cfg(feature = "local-ocr")]
            ocr_semaphore: Arc::new(Semaphore::new(crate::daemon::MAX_INFLIGHT_OCR_TASKS)),
            #[cfg(feature = "local-ocr")]
            ocr_runner: Arc::new(crate::daemon::SubprocessOcrRunner),
            shutting_down: AtomicBool::new(true),
            shutdown_tx: shutdown_tx.clone(),
        });

        let png = make_real_png(32, 32);
        let _ = shutdown_tx.send(());
        execute_crop_action(state, CaptureAction::Lens, png, None).await;
        assert_eq!(
            calls.load(Ordering::Acquire),
            0,
            "shutdown fired before launch must not spawn browser"
        );
    }

    #[tokio::test]
    async fn test_malformed_config_preserves_offline_only_during_crop() {
        let dir =
            std::env::temp_dir().join(format!("wayloop_malformed_offline_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let cfg_path = dir.join("config.toml");

        let mut cfg = silent_config();
        cfg.security.offline_only = true;
        cfg.save_to_path(&cfg_path).expect("save valid offline cfg");
        // Overwrite with malformed TOML while daemon holds offline_only = true in memory.
        std::fs::write(&cfg_path, "[security\noffline_only = invalid").expect("corrupt config");

        let calls = Arc::new(AtomicUsize::new(0));
        let launcher = Arc::new(TestBrowserLauncher {
            calls: Arc::clone(&calls),
            seen_url: Arc::new(Mutex::new(None)),
            fetch_and_ack: false,
        });
        let (shutdown_tx, _) = broadcast::channel::<()>(1);
        let state = Arc::new(DaemonState {
            start_time: Instant::now(),
            config: RwLock::new(cfg.clone()),
            config_path: Some(cfg_path),
            config_reload_lock: tokio::sync::Mutex::new(()),
            last_config_meta: Mutex::new(None),
            clipboard: Arc::new(ClipboardManager::new(Arc::new(
                TestClipboardBackend::default(),
            ))),
            dbus_conn: crate::notify::new_shared_connection(),
            ui_mgr: Arc::new(UiProcessManager::new(
                Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false)))),
                Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false)))),
            )),
            overlay_spawner: Arc::new(SelfExeOverlaySpawner),
            reload_config_from_disk: true,
            ipc_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_IPC_CONNECTIONS)),
            crop_semaphore: Arc::new(Semaphore::new(MAX_INFLIGHT_CROP_TASKS)),
            lens_semaphore: Arc::new(Semaphore::new(MAX_INFLIGHT_LENS_SESSIONS)),
            browser_launcher: launcher,
            #[cfg(feature = "local-ocr")]
            ocr_semaphore: Arc::new(Semaphore::new(crate::daemon::MAX_INFLIGHT_OCR_TASKS)),
            #[cfg(feature = "local-ocr")]
            ocr_runner: Arc::new(crate::daemon::SubprocessOcrRunner),
            shutting_down: AtomicBool::new(false),
            shutdown_tx,
        });

        let png = make_real_png(24, 24);
        execute_crop_action(state, CaptureAction::Lens, png, None).await;
        assert_eq!(
            calls.load(Ordering::Acquire),
            0,
            "malformed config reload must NOT fall back to Config::default() and disable offline_only"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(feature = "local-ocr")]
mod ocr_tests {
    use super::*;
    use crate::daemon::ocr_runner::{
        BoxFuture, MAX_INFLIGHT_OCR_TASKS, OCR_TIMEOUT_DETAIL_PREFIX, OcrRunner,
    };
    use crate::daemon::{
        MAX_CONCURRENT_IPC_CONNECTIONS, MAX_INFLIGHT_CROP_TASKS, SelfExeOverlaySpawner,
    };
    use crate::overlay_mgr::{OverlayManager, UiProcessManager};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Mutex, RwLock};
    use std::time::Instant;
    use tokio::sync::{Semaphore, broadcast};
    use wayloop_clipboard::{
        ClipboardBackend, ClipboardManager, ClipboardPayload, ClipboardResult,
    };
    use wayloop_core::{OcrConfig, ResolvedLanguage, get_messages};

    #[derive(Debug, Default)]
    struct RecordingClipboardBackend {
        copied: Arc<Mutex<Vec<ClipboardPayload>>>,
    }

    impl ClipboardBackend for RecordingClipboardBackend {
        fn copy(
            &self,
            payload: ClipboardPayload,
            _on_cleared: Box<dyn FnOnce() + Send>,
        ) -> ClipboardResult<()> {
            self.copied.lock().expect("copied lock").push(payload);
            Ok(())
        }
    }

    #[derive(Debug)]
    struct MockOcrRunner {
        response: OcrWorkerResponse,
        calls: Arc<AtomicUsize>,
    }

    impl OcrRunner for MockOcrRunner {
        fn recognize<'a>(
            &'a self,
            _png_bytes: &'a [u8],
            _cfg: &'a OcrConfig,
            _max_input_bytes: usize,
            _kill_grace_ms: u64,
            _shutdown_rx: &'a mut broadcast::Receiver<()>,
        ) -> BoxFuture<'a, OcrWorkerResponse> {
            self.calls.fetch_add(1, Ordering::AcqRel);
            let resp = self.response.clone();
            Box::pin(async move { resp })
        }
    }

    fn silent_ocr_config() -> Config {
        let mut cfg = Config::default();
        cfg.notifications.on_save = false;
        cfg.notifications.on_copy = false;
        cfg.notifications.on_error = false;
        cfg.notifications.on_ocr = false;
        cfg
    }

    fn make_ocr_state(
        cfg: Config,
        runner: Arc<dyn OcrRunner>,
        shutting_down: bool,
    ) -> (
        Arc<DaemonState>,
        Arc<Mutex<Vec<ClipboardPayload>>>,
        broadcast::Sender<()>,
    ) {
        let backend = Arc::new(RecordingClipboardBackend::default());
        let copied = Arc::clone(&backend.copied);
        let (shutdown_tx, _) = broadcast::channel::<()>(1);
        let state = Arc::new(DaemonState {
            start_time: Instant::now(),
            config: RwLock::new(cfg),
            config_path: None,
            config_reload_lock: tokio::sync::Mutex::new(()),
            last_config_meta: Mutex::new(None),
            clipboard: Arc::new(ClipboardManager::new(backend)),
            dbus_conn: crate::notify::new_shared_connection(),
            ui_mgr: Arc::new(UiProcessManager::new(
                Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false)))),
                Arc::new(OverlayManager::new(Arc::new(AtomicBool::new(false)))),
            )),
            overlay_spawner: Arc::new(SelfExeOverlaySpawner),
            reload_config_from_disk: false,
            ipc_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_IPC_CONNECTIONS)),
            crop_semaphore: Arc::new(Semaphore::new(MAX_INFLIGHT_CROP_TASKS)),
            #[cfg(feature = "google-lens")]
            lens_semaphore: Arc::new(Semaphore::new(crate::daemon::MAX_INFLIGHT_LENS_SESSIONS)),
            #[cfg(feature = "google-lens")]
            browser_launcher: Arc::new(wayloop_providers::XdgOpenLauncher),
            ocr_semaphore: Arc::new(Semaphore::new(MAX_INFLIGHT_OCR_TASKS)),
            ocr_runner: runner,
            shutting_down: AtomicBool::new(shutting_down),
            shutdown_tx: shutdown_tx.clone(),
        });
        (state, copied, shutdown_tx)
    }

    #[tokio::test]
    async fn test_daemon_ocr_action_copies_text_on_ok() {
        let calls = Arc::new(AtomicUsize::new(0));
        let runner = Arc::new(MockOcrRunner {
            response: OcrWorkerResponse::Ok {
                text: "Привет Wayloop".to_string(),
                line_count: 1,
                mean_confidence: 0.98,
            },
            calls: Arc::clone(&calls),
        });
        let (state, copied, _tx) = make_ocr_state(silent_ocr_config(), runner, false);

        execute_crop_action(
            state,
            CaptureAction::Ocr,
            vec![0x89, b'P', b'N', b'G'],
            None,
        )
        .await;

        assert_eq!(calls.load(Ordering::Acquire), 1);
        let items = copied.lock().expect("copied lock");
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0],
            ClipboardPayload::Text("Привет Wayloop".to_string())
        );
    }

    #[tokio::test]
    async fn test_daemon_ocr_action_empty_does_not_overwrite_clipboard() {
        let calls = Arc::new(AtomicUsize::new(0));
        let runner = Arc::new(MockOcrRunner {
            response: OcrWorkerResponse::Empty,
            calls: Arc::clone(&calls),
        });
        let (state, copied, _tx) = make_ocr_state(silent_ocr_config(), runner, false);

        execute_crop_action(
            Arc::clone(&state),
            CaptureAction::Ocr,
            vec![0x89, b'P', b'N', b'G'],
            None,
        )
        .await;

        assert_eq!(calls.load(Ordering::Acquire), 1);
        assert!(copied.lock().expect("copied lock").is_empty());
        assert_eq!(state.clipboard.history().len(), 0);
    }

    #[tokio::test]
    async fn test_daemon_ocr_action_models_missing_skips_clipboard_and_formats_error() {
        let calls = Arc::new(AtomicUsize::new(0));
        let runner = Arc::new(MockOcrRunner {
            response: OcrWorkerResponse::Error {
                kind: OcrWorkerErrorKind::ModelsMissing,
                detail: "missing det/inference.onnx".to_string(),
            },
            calls: Arc::clone(&calls),
        });
        let (state, copied, _tx) = make_ocr_state(silent_ocr_config(), runner, false);

        execute_crop_action(
            Arc::clone(&state),
            CaptureAction::Ocr,
            vec![0x89, b'P', b'N', b'G'],
            None,
        )
        .await;

        assert_eq!(calls.load(Ordering::Acquire), 1);
        assert!(copied.lock().expect("copied lock").is_empty());
        assert_eq!(state.clipboard.history().len(), 0);

        let en = get_messages(ResolvedLanguage::En);
        let ru = get_messages(ResolvedLanguage::Ru);
        assert_eq!(
            format_ocr_error(OcrWorkerErrorKind::ModelsMissing, "missing", en),
            en.ocr_models_missing
        );
        assert_eq!(
            format_ocr_error(OcrWorkerErrorKind::ModelsMissing, "missing", ru),
            ru.ocr_models_missing
        );
        assert_eq!(
            format_ocr_error(
                OcrWorkerErrorKind::InferenceFailed,
                &format!("{OCR_TIMEOUT_DETAIL_PREFIX}15s"),
                en
            ),
            en.ocr_timeout
        );
        assert_eq!(
            format_ocr_error(OcrWorkerErrorKind::InvalidImage, "bad png", ru),
            ru.ocr_invalid_image
        );
        assert_eq!(
            format_ocr_error(OcrWorkerErrorKind::PayloadTooLarge, "too large", en),
            en.ipc_payload_too_large_prefix
        );
        assert_eq!(
            format_ocr_error(OcrWorkerErrorKind::ModelLoad, "corrupt", ru),
            ru.ocr_failed
        );
        assert_eq!(
            format_ocr_error(OcrWorkerErrorKind::InferenceFailed, "boom", en),
            en.ocr_failed
        );
    }

    #[tokio::test]
    async fn test_daemon_ocr_action_skips_spawn_when_shutting_down() {
        let calls = Arc::new(AtomicUsize::new(0));
        let runner = Arc::new(MockOcrRunner {
            response: OcrWorkerResponse::Ok {
                text: "should not run".to_string(),
                line_count: 1,
                mean_confidence: 1.0,
            },
            calls: Arc::clone(&calls),
        });
        let (state, copied, shutdown_tx) = make_ocr_state(silent_ocr_config(), runner, true);
        let _ = shutdown_tx.send(());

        execute_crop_action(
            state,
            CaptureAction::Ocr,
            vec![0x89, b'P', b'N', b'G'],
            None,
        )
        .await;

        assert_eq!(calls.load(Ordering::Acquire), 0);
        assert!(copied.lock().expect("copied lock").is_empty());
    }

    #[tokio::test]
    async fn test_daemon_ocr_action_skips_when_ocr_semaphore_full() {
        let calls = Arc::new(AtomicUsize::new(0));
        let runner = Arc::new(MockOcrRunner {
            response: OcrWorkerResponse::Empty,
            calls: Arc::clone(&calls),
        });
        let (state, copied, _tx) = make_ocr_state(silent_ocr_config(), runner, false);
        let _held = Arc::clone(&state.ocr_semaphore)
            .acquire_many_owned(MAX_INFLIGHT_OCR_TASKS as u32)
            .await
            .expect("saturate ocr semaphore");

        execute_crop_action(
            state,
            CaptureAction::Ocr,
            vec![0x89, b'P', b'N', b'G'],
            None,
        )
        .await;

        assert_eq!(calls.load(Ordering::Acquire), 0);
        assert!(copied.lock().expect("copied lock").is_empty());
    }
}
