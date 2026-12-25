//! Integration tests for `wayloop_providers::VisualSearchProvider`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use image::{ImageFormat, Rgba, RgbaImage};
use std::io::Cursor;
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::broadcast;
use wayloop_core::{GoogleLensConfig, ResolvedLanguage, VisualSearchEngine};

fn make_png(w: u32, h: u32) -> Vec<u8> {
    let img = RgbaImage::from_pixel(w, h, Rgba([20, 140, 220, 255]));
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .expect("encode PNG");
    out
}

enum MockBehavior {
    Pending,
    ExitCode(i32),
    FetchAndAck,
    ExitZeroThenDelayedFetchAndAck {
        delay_ms: u64,
        acked: Arc<AtomicBool>,
        task: Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
    },
}

struct MockLauncher {
    command: String,
    calls: AtomicUsize,
    behavior: MockBehavior,
}

impl MockLauncher {
    fn new(behavior: MockBehavior) -> Self {
        Self::with_command("mock-launcher", behavior)
    }

    fn with_command(command: &str, behavior: MockBehavior) -> Self {
        Self {
            command: command.to_string(),
            calls: AtomicUsize::new(0),
            behavior,
        }
    }
}

impl BrowserLauncher for MockLauncher {
    fn spawn_url(&self, url: &str) -> ProviderResult<LaunchedBrowser> {
        self.calls.fetch_add(1, Ordering::AcqRel);
        let url_owned = url.to_string();
        let wait_exit: BoxFuture<'static, ProviderResult<ExitStatus>> = match &self.behavior {
            MockBehavior::Pending => Box::pin(std::future::pending()),
            MockBehavior::ExitCode(code) => {
                let code = *code;
                Box::pin(async move { Ok(ExitStatus::from_raw(code << 8)) })
            }
            MockBehavior::FetchAndAck => {
                tokio::spawn(async move {
                    let parsed = url::Url::parse(&url_owned).expect("valid loopback URL");
                    let port = parsed.port().expect("loopback port");
                    let token = parsed
                        .path()
                        .strip_prefix("/s/")
                        .expect("/s/<token>")
                        .to_string();

                    for req in [
                        format!("GET /s/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                        format!("GET /i/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                        format!(
                            "POST /ack/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n"
                        ),
                    ] {
                        let mut stream = TcpStream::connect(("127.0.0.1", port))
                            .await
                            .expect("connect");
                        stream.write_all(req.as_bytes()).await.expect("write");
                        let mut buf = Vec::new();
                        stream.read_to_end(&mut buf).await.expect("read");
                    }
                });
                // Stay attached indefinitely to prove /ack/ completes without waiting for xdg-open exit.
                Box::pin(std::future::pending())
            }
            MockBehavior::ExitZeroThenDelayedFetchAndAck {
                delay_ms,
                acked,
                task,
            } => {
                let delay_ms = *delay_ms;
                let acked = Arc::clone(acked);
                let handle = tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    let parsed = url::Url::parse(&url_owned).expect("valid loopback URL");
                    let port = parsed.port().expect("loopback port");
                    let token = parsed
                        .path()
                        .strip_prefix("/s/")
                        .expect("/s/<token>")
                        .to_string();

                    for (expected_status, req) in [
                        (
                            200u16,
                            format!("GET /s/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                        ),
                        (
                            200u16,
                            format!("GET /i/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
                        ),
                        (
                            204u16,
                            format!(
                                "POST /ack/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n"
                            ),
                        ),
                    ] {
                        let mut stream = TcpStream::connect(("127.0.0.1", port))
                            .await
                            .expect("connect after xdg-open exit");
                        stream.write_all(req.as_bytes()).await.expect("write");
                        let mut buf = Vec::new();
                        stream.read_to_end(&mut buf).await.expect("read");
                        let status_line = String::from_utf8_lossy(&buf);
                        let code: u16 = status_line
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .and_then(|c| c.parse().ok())
                            .expect("HTTP status code");
                        assert_eq!(code, expected_status);
                    }
                    acked.store(true, Ordering::Release);
                });
                *task.lock().expect("mock task lock") = Some(handle);
                // Simulate xdg-open handing off to an already-open browser and exiting immediately with 0.
                Box::pin(async { Ok(ExitStatus::from_raw(0)) })
            }
        };
        Ok(LaunchedBrowser {
            command: self.command.clone(),
            wait_exit,
        })
    }
}

#[tokio::test]
async fn test_search_offline_only_blocks_before_launch() {
    let launcher = Arc::new(MockLauncher::new(MockBehavior::Pending));
    let (_tx, rx) = broadcast::channel(1);
    let err = VisualSearchProvider::search(
        make_png(32, 32),
        &GoogleLensConfig::default(),
        true,
        ResolvedLanguage::En,
        launcher.clone(),
        rx,
    )
    .await
    .expect_err("offline_only must block");

    assert!(matches!(err, ProviderError::OfflineModeEnabled));
    assert_eq!(launcher.calls.load(Ordering::Acquire), 0);
}

#[tokio::test]
async fn test_search_disallowed_domain_returns_hint_before_launch() {
    let launcher = Arc::new(MockLauncher::new(MockBehavior::Pending));
    let (_tx, rx) = broadcast::channel(1);
    let cfg = GoogleLensConfig {
        engine: VisualSearchEngine::Google,
        allowed_domains: vec!["google.com".to_string()],
        ..GoogleLensConfig::default()
    };

    let err = VisualSearchProvider::search(
        make_png(32, 32),
        &cfg,
        false,
        ResolvedLanguage::En,
        launcher.clone(),
        rx,
    )
    .await
    .expect_err("bare google.com must be rejected");

    assert!(matches!(
        err,
        ProviderError::DisallowedTargetUrl {
            hint: Some(AllowlistHint::MissingWwwPrefix { .. }),
            ..
        }
    ));
    assert_eq!(launcher.calls.load(Ordering::Acquire), 0);
}

#[tokio::test]
async fn test_search_end_to_end_ack_completes_even_when_xdg_open_stays_alive() {
    let launcher = Arc::new(MockLauncher::new(MockBehavior::FetchAndAck));
    let (_tx, rx) = broadcast::channel(1);
    let start = Instant::now();

    VisualSearchProvider::search(
        make_png(64, 48),
        &GoogleLensConfig::default(),
        false,
        ResolvedLanguage::En,
        launcher.clone(),
        rx,
    )
    .await
    .expect("end-to-end ack must succeed");

    assert_eq!(launcher.calls.load(Ordering::Acquire), 1);
    assert!(start.elapsed() < Duration::from_millis(750));
}

#[tokio::test]
async fn test_search_nonzero_xdg_open_exit_aborts_immediately() {
    let launcher = Arc::new(MockLauncher::with_command(
        "custom-launcher",
        MockBehavior::ExitCode(1),
    ));
    let (_tx, rx) = broadcast::channel(1);
    let start = Instant::now();

    let err = VisualSearchProvider::search(
        make_png(32, 32),
        &GoogleLensConfig {
            timeout_secs: 10,
            ..GoogleLensConfig::default()
        },
        false,
        ResolvedLanguage::En,
        launcher,
        rx,
    )
    .await
    .expect_err("nonzero xdg-open exit must abort");

    match err {
        ProviderError::BrowserLaunchFailed {
            command, exit_code, ..
        } => {
            assert_eq!(command, "custom-launcher");
            assert_eq!(exit_code, Some(1));
        }
        other => panic!("expected BrowserLaunchFailed, got {other:?}"),
    }
    assert!(start.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn test_search_timeout_fires_when_browser_never_fetches() {
    let launcher = Arc::new(MockLauncher::new(MockBehavior::Pending));
    let (_tx, rx) = broadcast::channel(1);
    let cfg = GoogleLensConfig {
        timeout_secs: 1, // clamped to 3s minimum
        ..GoogleLensConfig::default()
    };

    let err = VisualSearchProvider::search(
        make_png(32, 32),
        &cfg,
        false,
        ResolvedLanguage::En,
        launcher,
        rx,
    )
    .await
    .expect_err("must time out");

    assert!(matches!(err, ProviderError::Timeout { timeout_secs: 3 }));
}

#[tokio::test]
async fn test_search_shutdown_cancels_even_when_xdg_open_stays_alive() {
    let launcher = Arc::new(MockLauncher::new(MockBehavior::Pending));
    let (tx, rx) = broadcast::channel(1);
    let cfg = GoogleLensConfig {
        timeout_secs: 30,
        ..GoogleLensConfig::default()
    };

    let handle = tokio::spawn(async move {
        VisualSearchProvider::search(
            make_png(32, 32),
            &cfg,
            false,
            ResolvedLanguage::En,
            launcher,
            rx,
        )
        .await
    });

    tokio::time::sleep(Duration::from_millis(50)).await;
    let start = Instant::now();
    let _ = tx.send(());
    let err = handle
        .await
        .expect("join search task")
        .expect_err("shutdown must cancel");
    assert!(matches!(err, ProviderError::ShutdownCancelled));
    assert!(start.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn test_search_waits_for_browser_handoff_after_xdg_open_exits_zero() {
    let acked = Arc::new(AtomicBool::new(false));
    let task = Arc::new(std::sync::Mutex::new(None));
    let launcher = Arc::new(MockLauncher::new(
        MockBehavior::ExitZeroThenDelayedFetchAndAck {
            delay_ms: 80,
            acked: Arc::clone(&acked),
            task: Arc::clone(&task),
        },
    ));
    let (_tx, rx) = broadcast::channel(1);
    let cfg = GoogleLensConfig {
        timeout_secs: 5,
        ..GoogleLensConfig::default()
    };
    let start = Instant::now();

    VisualSearchProvider::search(
        make_png(32, 32),
        &cfg,
        false,
        ResolvedLanguage::En,
        launcher,
        rx,
    )
    .await
    .expect("search must wait for delayed browser handoff after xdg-open exits 0");

    let elapsed = start.elapsed();
    let mock_task = task
        .lock()
        .expect("mock task lock")
        .take()
        .expect("mock browser task must have been spawned");
    mock_task
        .await
        .expect("mock browser task must finish without panicking");

    assert!(
        acked.load(Ordering::Acquire),
        "browser must have fetched /s/, /i/, and posted /ack/"
    );
    assert!(
        elapsed >= Duration::from_millis(70),
        "search returned too early ({elapsed:?}) before delayed browser handoff"
    );
}
