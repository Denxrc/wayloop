#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn test_capture_error_display() {
    let err = CaptureError::UnsupportedProtocol;
    assert_eq!(
        err.to_string(),
        "Screen capture protocol is not supported by compositor"
    );

    let buf_err = CaptureError::BufferTooSmall {
        expected: 1000,
        actual: 500,
    };
    assert_eq!(
        buf_err.to_string(),
        "Buffer size too small: expected 1000 bytes, got 500 bytes"
    );
}
