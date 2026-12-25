//! Unit tests for `wayloop_providers::browser`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::error::ProviderError;
use std::time::{Duration, Instant};

#[tokio::test]
async fn test_xdg_launcher_missing_binary_fails_immediately() {
    let err = match spawn_program_url(
        "wayloop-definitely-missing-launcher-bin",
        "http://127.0.0.1:1/s/x",
    ) {
        Ok(_) => panic!("missing binary must fail synchronously on spawn"),
        Err(err) => err,
    };
    assert!(matches!(err, ProviderError::BrowserLaunchFailed { .. }));
}

#[tokio::test]
async fn test_spawn_program_url_exit_zero_and_nonzero() {
    let ok_child = spawn_program_url("true", "http://127.0.0.1:1/s/x").expect("spawn true");
    let status = ok_child.wait_exit.await.expect("wait true");
    assert!(status.success());

    let fail_child = spawn_program_url("false", "http://127.0.0.1:1/s/x").expect("spawn false");
    let status = fail_child.wait_exit.await.expect("wait false");
    assert!(!status.success());
}

#[tokio::test]
async fn test_spawn_program_url_does_not_block_on_long_running_child() {
    let start = Instant::now();
    let child = spawn_program_url("sleep", "2").expect("spawn sleep");
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "spawn_program_url must return without waiting for child exit"
    );
    drop(child);
}
