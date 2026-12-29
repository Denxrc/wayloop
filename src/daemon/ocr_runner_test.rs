//! Unit tests for `wayloop::daemon::ocr_runner`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::cli::{Cli, Commands};
use clap::Parser;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Instant;
use tokio::io::AsyncWriteExt;

fn arg_strings(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn test_build_worker_args_includes_config_snapshot() {
    let cfg = OcrConfig {
        models_dir: "/tmp/wayloop-test-models".to_string(),
        timeout_secs: 25,
        max_side_len: 1280,
        min_confidence: 0.65,
        fix_homoglyphs: false,
        use_system_certs: true,
        mirror_base_url: String::new(),
    };

    let args = build_worker_args(&cfg, 12_345_678);
    let rendered = arg_strings(&args);
    assert_eq!(
        rendered,
        vec![
            "__ocr",
            "--models-dir",
            "/tmp/wayloop-test-models",
            "--max-side-len",
            "1280",
            "--min-confidence",
            "0.65",
            "--fix-homoglyphs",
            "false",
            "--max-input-bytes",
            "12345678",
        ]
    );

    // Ensure clap parses the exact emitted flags back into OcrWorkerArgs.
    let mut argv = vec!["wayloop".to_string()];
    argv.extend(rendered);
    let parsed = Cli::try_parse_from(argv).expect("clap must parse emitted __ocr flags");
    match parsed.command {
        Commands::OcrWorker(worker) => {
            assert_eq!(
                worker.models_dir,
                Some(PathBuf::from("/tmp/wayloop-test-models"))
            );
            assert_eq!(worker.max_side_len, Some(1280));
            assert_eq!(worker.min_confidence, Some(0.65));
            assert_eq!(worker.fix_homoglyphs, Some(false));
            assert_eq!(worker.max_input_bytes, Some(12_345_678));
        }
        other => panic!("expected Commands::OcrWorker, got {other:?}"),
    }

    // Verify clamping and fix_homoglyphs=true as well.
    let clamped_cfg = OcrConfig {
        models_dir: "/tmp/models-2".to_string(),
        timeout_secs: 999,
        max_side_len: 9999,
        min_confidence: f32::NAN,
        fix_homoglyphs: true,
        use_system_certs: true,
        mirror_base_url: String::new(),
    };
    let clamped = arg_strings(&build_worker_args(&clamped_cfg, 1024));
    assert_eq!(
        clamped,
        vec![
            "__ocr",
            "--models-dir",
            "/tmp/models-2",
            "--max-side-len",
            "4096",
            "--min-confidence",
            "0.5",
            "--fix-homoglyphs",
            "true",
            "--max-input-bytes",
            "1024",
        ]
    );
}

#[tokio::test]
async fn test_drain_stderr_bounded_caps_memory_and_drains_all() {
    let (mut writer, reader) = tokio::io::duplex(4096);
    let producer = tokio::spawn(async move {
        let chunk = vec![b'e'; 8192];
        for _ in 0..32 {
            writer.write_all(&chunk).await.expect("write stderr chunk");
        }
        writer.shutdown().await.expect("close stderr writer");
    });

    let captured = tokio::time::timeout(
        Duration::from_secs(5),
        drain_stderr_bounded(reader, MAX_OCR_STDERR_BYTES),
    )
    .await
    .expect("stderr drain must complete promptly");
    producer.await.expect("producer finished cleanly");
    assert_eq!(captured.len(), MAX_OCR_STDERR_BYTES);
}

#[tokio::test]
async fn test_subprocess_runner_handles_verbose_stderr_without_deadlock() {
    let mut cmd = Command::new("/bin/sh");
    cmd.args([
        "-c",
        r#"yes err | head -c 262144 >&2; printf "%s" "{\"status\":\"empty\"}""#,
    ]);

    let (_shutdown_tx, mut shutdown_rx) = broadcast::channel::<()>(1);
    let start = Instant::now();
    let resp = tokio::time::timeout(
        Duration::from_secs(5),
        run_command_with_pipes(
            cmd,
            b"ignored-png",
            Duration::from_secs(5),
            200,
            &mut shutdown_rx,
        ),
    )
    .await
    .expect("must not deadlock on verbose stderr exceeding pipe buffer");

    assert_eq!(resp, OcrWorkerResponse::Empty);
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "verbose stderr test took too long: {:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn test_subprocess_runner_enforces_timeout_and_shutdown_kill() {
    // 1. Timeout path kills sleeping subprocess promptly.
    let mut timeout_cmd = Command::new("sleep");
    timeout_cmd.arg("30");
    let (_tx1, mut rx1) = broadcast::channel::<()>(1);
    let start = Instant::now();
    let timeout_resp = tokio::time::timeout(
        Duration::from_secs(5),
        run_command_with_pipes(timeout_cmd, &[], Duration::from_millis(150), 100, &mut rx1),
    )
    .await
    .expect("timeout path must finish promptly");
    assert!(start.elapsed() < Duration::from_secs(3));
    assert!(matches!(
        timeout_resp,
        OcrWorkerResponse::Error {
            kind: OcrWorkerErrorKind::InferenceFailed,
            ref detail
        } if detail.starts_with(OCR_TIMEOUT_DETAIL_PREFIX)
    ));

    // 2. Shutdown path cancels sleeping subprocess promptly.
    let mut shutdown_cmd = Command::new("sleep");
    shutdown_cmd.arg("30");
    let (tx2, mut rx2) = broadcast::channel::<()>(1);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let _ = tx2.send(());
    });
    let start = Instant::now();
    let shutdown_resp = tokio::time::timeout(
        Duration::from_secs(5),
        run_command_with_pipes(shutdown_cmd, &[], Duration::from_secs(30), 100, &mut rx2),
    )
    .await
    .expect("shutdown path must cancel subprocess promptly");
    assert!(start.elapsed() < Duration::from_secs(3));
    assert!(matches!(
        shutdown_resp,
        OcrWorkerResponse::Error {
            kind: OcrWorkerErrorKind::InferenceFailed,
            ref detail
        } if detail.contains("shutdown")
    ));
}

#[tokio::test]
async fn test_subprocess_runner_handles_invalid_json_without_leaking_stdout() {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", r#"printf "%s" "SENSITIVE_RECOGNIZED_TEXT_LEAK""#]);
    let (_tx, mut rx) = broadcast::channel::<()>(1);
    let resp = run_command_with_pipes(cmd, &[], Duration::from_secs(5), 100, &mut rx).await;
    match resp {
        OcrWorkerResponse::Error { kind, detail } => {
            assert_eq!(kind, OcrWorkerErrorKind::InferenceFailed);
            assert!(!detail.contains("SENSITIVE_RECOGNIZED_TEXT_LEAK"));
        }
        other => panic!("expected Error for invalid JSON stdout, got {other:?}"),
    }
}

#[tokio::test]
async fn test_subprocess_runner_rejects_stdout_overflow() {
    let mut cmd = Command::new("/bin/sh");
    let script = format!("head -c {} /dev/zero", MAX_OCR_STDOUT_BYTES + 1024);
    cmd.args(["-c", &script]);
    let (_tx, mut rx) = broadcast::channel::<()>(1);
    let resp = tokio::time::timeout(
        Duration::from_secs(5),
        run_command_with_pipes(cmd, &[], Duration::from_secs(5), 100, &mut rx),
    )
    .await
    .expect("stdout overflow must finish promptly");
    assert!(matches!(
        resp,
        OcrWorkerResponse::Error {
            kind: OcrWorkerErrorKind::InferenceFailed,
            ref detail
        } if detail.contains("exceeded")
    ));
}
