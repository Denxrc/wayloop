//! Integration tests for `wayloop_providers::trampoline`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::error::ProviderError;
use crate::preprocess::PreparedImage;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use wayloop_core::{ResolvedLanguage, VisualSearchEngine};

fn sample_image() -> PreparedImage {
    PreparedImage {
        bytes: vec![
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0xFF, 0xD9,
        ],
        width: 320,
        height: 240,
        mime: "image/jpeg",
        filename: "wayloop.jpg",
    }
}

fn sample_config(engine: VisualSearchEngine, lang: ResolvedLanguage) -> TrampolineConfig {
    let target_url = build_target_url(engine, lang, 1_700_000_000_123);
    TrampolineConfig {
        engine,
        target_url,
        token: "0123456789abcdef0123456789abcdef".to_string(),
        lang,
        image: sample_image(),
    }
}

async fn raw_http(port: u16, request: &str) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect loopback");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.expect("read response");
    let split = resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP header separator");
    let head = String::from_utf8(resp[..split].to_vec()).expect("UTF-8 headers");
    let body = resp[split + 4..].to_vec();
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .expect("HTTP status code");
    (status, head, body)
}

fn has_header_ci(head: &str, expected: &str) -> bool {
    let needle = expected.to_ascii_lowercase();
    head.lines().any(|line| line.to_ascii_lowercase() == needle)
}

#[test]
fn test_build_target_urls_exact_hosts() {
    let g = build_target_url(VisualSearchEngine::Google, ResolvedLanguage::En, 42);
    assert_eq!(g, "https://www.google.com/searchbyimage/upload");

    let v3_ru = build_target_url(
        VisualSearchEngine::GoogleLensV3,
        ResolvedLanguage::Ru,
        12345,
    );
    assert_eq!(
        v3_ru,
        "https://lens.google.com/v3/upload?hl=ru&re=df&st=12345&ep=gsbubb"
    );

    let v3_en = build_target_url(VisualSearchEngine::GoogleLensV3, ResolvedLanguage::En, 99);
    assert_eq!(
        v3_en,
        "https://lens.google.com/v3/upload?hl=en&re=df&st=99&ep=gsbubb"
    );

    let bing = build_target_url(VisualSearchEngine::Bing, ResolvedLanguage::En, 42);
    assert_eq!(
        bing,
        "https://www.bing.com/images/search?view=detailv2&iss=sbiupload&FORM=SBIIDP"
    );
}

#[tokio::test]
async fn test_html_responses_per_engine_and_language() {
    for (engine, lang) in [
        (VisualSearchEngine::Google, ResolvedLanguage::En),
        (VisualSearchEngine::GoogleLensV3, ResolvedLanguage::Ru),
        (VisualSearchEngine::Bing, ResolvedLanguage::Ru),
    ] {
        let cfg = sample_config(engine, lang);
        let token = cfg.token.clone();
        let handle = start_trampoline(cfg).await.expect("start trampoline");
        let (status, _head, body) = raw_http(
            handle.port(),
            &format!("GET /s/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
        )
        .await;
        assert_eq!(status, 200);
        let html = String::from_utf8(body).expect("UTF-8 HTML");
        assert!(html.contains("<noscript>"));
        match engine {
            VisualSearchEngine::Google => {
                assert!(html.contains("name=\"encoded_image\""));
                assert!(html.contains("DataTransfer"));
                assert!(html.contains("https://www.google.com/searchbyimage/upload"));
            }
            VisualSearchEngine::GoogleLensV3 => {
                assert!(html.contains("name=\"encoded_image\""));
                assert!(html.contains("name=\"processed_image_dimensions\""));
                assert!(html.contains("value=\"320,240\""));
                assert!(html.contains("Поиск…"));
            }
            VisualSearchEngine::Bing => {
                assert!(html.contains("name=\"cbir\""));
                assert!(html.contains("name=\"imageBin\""));
                assert!(html.contains("FileReader"));
                assert!(html.contains("readAsDataURL"));
                assert!(!html.contains("btoa("));
                assert!(html.contains("Поиск…"));
            }
        }
        handle.abort();
    }
}

#[tokio::test]
async fn test_every_response_includes_connection_close_and_security_headers() {
    let cfg = sample_config(VisualSearchEngine::Google, ResolvedLanguage::En);
    let token = cfg.token.clone();
    let handle = start_trampoline(cfg).await.expect("start");
    let port = handle.port();

    let (s, h, _) = raw_http(
        port,
        &format!("GET /s/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 200);
    assert!(has_header_ci(&h, "Connection: close"));
    assert!(has_header_ci(&h, "Referrer-Policy: no-referrer"));
    assert!(has_header_ci(&h, "Cache-Control: no-store"));
    assert!(has_header_ci(&h, "X-Content-Type-Options: nosniff"));
    assert!(h.contains("form-action https:"));

    let (s, h, _) = raw_http(port, "GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
    assert_eq!(s, 204);
    assert!(has_header_ci(&h, "Connection: close"));

    let (s, h, _) = raw_http(port, "GET /bad HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
    assert_eq!(s, 404);
    assert!(has_header_ci(&h, "Connection: close"));

    let big_hdr = "X-Pad: ".to_string() + &"a".repeat(9000);
    let (s, h, _) = raw_http(
        port,
        &format!("GET /s/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n{big_hdr}\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 431);
    assert!(has_header_ci(&h, "Connection: close"));

    let (s, h, _) = raw_http(
        port,
        &format!("GET /i/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 200);
    assert!(has_header_ci(&h, "Connection: close"));
    assert!(has_header_ci(&h, "Cache-Control: no-store"));
    assert!(has_header_ci(&h, "X-Content-Type-Options: nosniff"));

    let (s, h, _) = raw_http(
        port,
        &format!("GET /s/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 410);
    assert!(has_header_ci(&h, "Connection: close"));

    let (s, h, _) = raw_http(
        port,
        &format!("POST /ack/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 204);
    assert!(has_header_ci(&h, "Connection: close"));
    handle.abort();
}

#[tokio::test]
async fn test_fail_response_includes_connection_close() {
    let cfg = sample_config(VisualSearchEngine::Google, ResolvedLanguage::En);
    let token = cfg.token.clone();
    let mut handle = start_trampoline(cfg).await.expect("start");
    let (s, h, _) = raw_http(
        handle.port(),
        &format!("POST /fail/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 204);
    assert!(has_header_ci(&h, "Connection: close"));
    assert!(matches!(
        handle.wait_completion().await,
        Err(ProviderError::ClientReportedFailure(_))
    ));
}

#[tokio::test]
async fn test_s_route_repeatable_and_i_route_single_use() {
    let cfg = sample_config(VisualSearchEngine::Google, ResolvedLanguage::En);
    let expected_bytes = cfg.image.bytes.clone();
    let token = cfg.token.clone();
    let handle = start_trampoline(cfg).await.expect("start");
    let port = handle.port();

    for _ in 0..2 {
        let (s, _, _) = raw_http(
            port,
            &format!("GET /s/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
        )
        .await;
        assert_eq!(s, 200);
    }

    let (s, _, body) = raw_http(
        port,
        &format!("GET /i/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(body, expected_bytes);

    let (s, _, _) = raw_http(
        port,
        &format!("GET /i/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 410);

    let (s, _, _) = raw_http(
        port,
        &format!("GET /s/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 410);
    handle.abort();
}

#[tokio::test]
async fn test_favicon_does_not_exhaust_rejection_cap() {
    let cfg = sample_config(VisualSearchEngine::Google, ResolvedLanguage::En);
    let token = cfg.token.clone();
    let handle = start_trampoline(cfg).await.expect("start");
    let port = handle.port();

    for _ in 0..40 {
        let (s, _, _) =
            raw_http(port, "GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
        assert_eq!(s, 204);
    }

    let (s, _, _) = raw_http(
        port,
        &format!("GET /s/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 200);
    handle.abort();
}

#[tokio::test]
async fn test_rejection_cap_closes_session() {
    let cfg = sample_config(VisualSearchEngine::Google, ResolvedLanguage::En);
    let mut handle = start_trampoline(cfg).await.expect("start");
    let port = handle.port();

    for _ in 0..MAX_REJECTED_REQUESTS {
        let (s, _, _) = raw_http(
            port,
            "GET /s/wrongtokenwrongtokenwrongtoken00 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        )
        .await;
        assert_eq!(s, 404);
    }

    let res = tokio::time::timeout(Duration::from_secs(1), handle.wait_completion())
        .await
        .expect("session must close after rejection cap");
    assert!(matches!(res, Err(ProviderError::ServerIo(_))));
}

#[tokio::test]
async fn test_ack_after_image_resolves_ok_immediately() {
    let cfg = sample_config(VisualSearchEngine::Google, ResolvedLanguage::En);
    let token = cfg.token.clone();
    let mut handle = start_trampoline(cfg).await.expect("start");
    let port = handle.port();

    let (s, _, _) = raw_http(
        port,
        &format!("GET /i/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 200);

    let start = Instant::now();
    let (s, _, _) = raw_http(
        port,
        &format!("POST /ack/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 204);
    handle.wait_completion().await.expect("ack resolves Ok");
    assert!(start.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn test_ack_before_image_returns_404() {
    let cfg = sample_config(VisualSearchEngine::Google, ResolvedLanguage::En);
    let token = cfg.token.clone();
    let handle = start_trampoline(cfg).await.expect("start");

    let (s, _, _) = raw_http(
        handle.port(),
        &format!("POST /ack/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 404);
    handle.abort();
}

#[tokio::test]
async fn test_fail_after_image_within_grace_window_returns_client_error() {
    let cfg = sample_config(VisualSearchEngine::Google, ResolvedLanguage::En);
    let token = cfg.token.clone();
    let mut handle = start_trampoline(cfg).await.expect("start");
    let port = handle.port();

    let (s, _, _) = raw_http(
        port,
        &format!("GET /i/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 200);

    let (s, _, _) = raw_http(
        port,
        &format!("POST /fail/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 204);

    let res = tokio::time::timeout(Duration::from_secs(1), handle.wait_completion())
        .await
        .expect("fail must finish quickly");
    assert!(matches!(res, Err(ProviderError::ClientReportedFailure(_))));
}

#[tokio::test]
async fn test_post_image_grace_expiry_resolves_ok() {
    let cfg = sample_config(VisualSearchEngine::Google, ResolvedLanguage::En);
    let token = cfg.token.clone();
    let mut handle = start_trampoline(cfg).await.expect("start");
    let port = handle.port();

    let (s, _, _) = raw_http(
        port,
        &format!("GET /i/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 200);

    let start = Instant::now();
    let res = tokio::time::timeout(Duration::from_secs(4), handle.wait_completion())
        .await
        .expect("grace window must expire cleanly");
    assert!(res.is_ok());
    assert!(start.elapsed() >= Duration::from_millis(1800));
}

#[tokio::test]
async fn test_dropping_trampoline_handle_closes_port() {
    let cfg = sample_config(VisualSearchEngine::Google, ResolvedLanguage::En);
    let handle = start_trampoline(cfg).await.expect("start");
    let port = handle.port();

    drop(handle);
    tokio::time::sleep(Duration::from_millis(40)).await;

    let connect_res = TcpStream::connect(("127.0.0.1", port)).await;
    assert!(
        connect_res.is_err(),
        "dropping TrampolineHandle must abort server task and close port"
    );
}

#[tokio::test]
async fn test_request_head_limit_ignores_body_bytes_after_crlf() {
    let cfg = sample_config(VisualSearchEngine::Google, ResolvedLanguage::En);
    let token = cfg.token.clone();
    let mut handle = start_trampoline(cfg).await.expect("start");

    let prefix = format!("POST /fail/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Pad: ");
    let suffix = "\r\nContent-Length: 500\r\n\r\n";
    let pad_len = 8100usize.saturating_sub(prefix.len() + suffix.len());
    let head = format!("{prefix}{}{suffix}", "a".repeat(pad_len));
    assert!(head.len() <= MAX_REQUEST_HEAD_BYTES);
    let body = "b".repeat(500);
    assert!(head.len() + body.len() > MAX_REQUEST_HEAD_BYTES);

    let (status, headers, _) = raw_http(handle.port(), &format!("{head}{body}")).await;
    assert_eq!(status, 204);
    assert!(has_header_ci(&headers, "Connection: close"));
    assert!(matches!(
        handle.wait_completion().await,
        Err(ProviderError::ClientReportedFailure(_))
    ));
}

#[tokio::test]
async fn test_http_version_accepts_1_0_and_rejects_invalid_versions() {
    let cfg = sample_config(VisualSearchEngine::Google, ResolvedLanguage::En);
    let token = cfg.token.clone();
    let handle = start_trampoline(cfg).await.expect("start");
    let port = handle.port();

    let (s, h, _) = raw_http(
        port,
        &format!("GET /s/{token} HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 200);
    assert!(has_header_ci(&h, "Connection: close"));

    for bad_version in ["HTTP/1.9", "HTTP/1.foo", "HTTP/2.0"] {
        let (s, h, _) = raw_http(
            port,
            &format!("GET /s/{token} {bad_version}\r\nHost: 127.0.0.1\r\n\r\n"),
        )
        .await;
        assert_eq!(s, 400, "version {bad_version} must be rejected");
        assert!(has_header_ci(&h, "Connection: close"));
    }

    handle.abort();
}

#[tokio::test]
async fn test_wait_completion_is_cancel_safe() {
    let cfg = sample_config(VisualSearchEngine::Google, ResolvedLanguage::En);
    let token = cfg.token.clone();
    let mut handle = start_trampoline(cfg).await.expect("start");
    let port = handle.port();

    tokio::select! {
        res = handle.wait_completion() => {
            panic!("wait_completion must not finish before client connects, got {res:?}");
        }
        _ = tokio::time::sleep(Duration::from_millis(10)) => {}
    }

    let still_pending = tokio::time::timeout(Duration::from_millis(50), handle.wait_completion())
        .await
        .is_err();
    assert!(
        still_pending,
        "wait_completion must remain pending after being cancelled in select!"
    );

    let (s, _, _) = raw_http(
        port,
        &format!("GET /s/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 200);

    let (s, _, _) = raw_http(
        port,
        &format!("GET /i/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 200);

    let (s, _, _) = raw_http(
        port,
        &format!("POST /ack/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n"),
    )
    .await;
    assert_eq!(s, 204);

    handle
        .wait_completion()
        .await
        .expect("ack must complete trampoline cleanly");
}
