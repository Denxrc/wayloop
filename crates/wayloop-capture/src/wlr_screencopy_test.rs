#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use wayland_client::WEnum;

#[test]
fn test_v3_buffer_negotiation_picks_supported_format_before_buffer_done() {
    let mut state = FrameCaptureState::default();

    // First buffer advertised is unsupported HDR format (10-bit)
    state.on_buffer(WEnum::Value(WlFormat::Xbgr2101010), 1920, 1080, 7680);
    assert!(!state.is_buffer_negotiation_complete(true));

    // Second buffer is supported Xrgb8888
    state.on_buffer(WEnum::Value(WlFormat::Xrgb8888), 1920, 1080, 7680);
    assert!(!state.is_buffer_negotiation_complete(true));

    state.buffer_done = true;
    assert!(state.is_buffer_negotiation_complete(true));

    let resolved = state.resolve_buffer().expect("supported buffer selected");
    assert_eq!(resolved, (WlFormat::Xrgb8888, 1920, 1080, 7680));
}

#[test]
fn test_unknown_format_does_not_hang_v2_or_v3() {
    // v2: completes immediately on saw_buffer and reports UnsupportedFormat
    let mut v2 = FrameCaptureState::default();
    v2.on_buffer(WEnum::Unknown(0x3033_4258), 1920, 1080, 7680);
    assert!(v2.is_buffer_negotiation_complete(false));
    assert!(matches!(
        v2.resolve_buffer(),
        Err(CaptureError::UnsupportedFormat(_))
    ));

    // v3: waits for buffer_done, then reports UnsupportedFormat
    let mut v3 = FrameCaptureState::default();
    v3.on_buffer(WEnum::Unknown(0x3033_4258), 1920, 1080, 7680);
    assert!(!v3.is_buffer_negotiation_complete(true));
    v3.buffer_done = true;
    assert!(v3.is_buffer_negotiation_complete(true));
    assert!(matches!(
        v3.resolve_buffer(),
        Err(CaptureError::UnsupportedFormat(_))
    ));
}

#[test]
fn test_validate_shm_params_rejects_zero_and_i32_overflow() {
    assert!(matches!(
        validate_shm_params(0, 1080, 4),
        Err(CaptureError::WaylandProtocol(_))
    ));
    assert!(matches!(
        validate_shm_params(1920, 0, 7680),
        Err(CaptureError::WaylandProtocol(_))
    ));
    assert!(matches!(
        validate_shm_params(1920, 1080, 0),
        Err(CaptureError::WaylandProtocol(_))
    ));
    assert!(matches!(
        validate_shm_params(100_000, 100_000, 400_000),
        Err(CaptureError::WaylandProtocol(_))
    ));

    let valid = validate_shm_params(1920, 1080, 7680).expect("1080p params must be valid");
    assert_eq!(valid, (1920 * 1080 * 4, 1920 * 1080 * 4, 1920, 1080, 7680));
}
