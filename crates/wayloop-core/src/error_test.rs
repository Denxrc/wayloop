#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn test_error_display() {
    let err = CoreError::Config("Invalid syntax".to_string());
    assert_eq!(err.to_string(), "Configuration error: Invalid syntax");

    let payload_err = CoreError::PayloadTooLarge {
        size: 60_000_000,
        limit: 50_000_000,
    };
    assert_eq!(
        payload_err.to_string(),
        "IPC payload size (60000000 bytes) exceeds limit (50000000 bytes)"
    );
}
