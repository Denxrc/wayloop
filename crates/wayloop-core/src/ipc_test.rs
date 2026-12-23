//! Unit tests for `wayloop_core::ipc`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn test_ipc_trigger_encode_decode() {
    let msg = IpcMessage::TriggerCapture {
        mode: Some(CaptureMode::Lasso),
        action: Some(CaptureAction::Lens),
        show_toolbar: Some(false),
    };

    let encoded = encode_ipc_frame(&msg).expect("Encoding frame must succeed");
    assert!(encoded.len() > FRAME_HEADER_LEN);

    let decoded: IpcMessage = decode_ipc_frame(&encoded, DEFAULT_MAX_IPC_PAYLOAD_BYTES)
        .expect("Decoding frame must succeed");

    assert_eq!(msg, decoded);
}

#[test]
fn test_ipc_submit_crop_encode_decode() {
    let msg = IpcMessage::SubmitCrop {
        action: CaptureAction::Save,
        width: 1920,
        height: 1080,
        byte_len: 2048500,
    };

    let encoded = encode_ipc_frame(&msg).expect("Encoding SubmitCrop");
    let decoded: IpcMessage =
        decode_ipc_frame(&encoded, DEFAULT_MAX_IPC_PAYLOAD_BYTES).expect("Decoding SubmitCrop");

    assert_eq!(msg, decoded);
}

#[test]
fn test_ipc_response_encode_decode() {
    let resp = IpcResponse::StatusInfo(DaemonStatus {
        pid: 12345,
        overlay_active: false,
        has_clipboard_data: true,
        uptime_secs: 3600,
        clip_history_len: 12,
        clip_picker_active: true,
    });

    let encoded = encode_ipc_frame(&resp).expect("Encoding response");
    let decoded: IpcResponse =
        decode_ipc_frame(&encoded, DEFAULT_MAX_IPC_PAYLOAD_BYTES).expect("Decoding response");

    assert_eq!(resp, decoded);
}

#[test]
fn test_ipc_payload_limit_enforced() {
    let msg = IpcMessage::StatusRequest;
    let encoded = encode_ipc_frame(&msg).expect("Encoding frame");

    // Set limit smaller than actual payload
    let small_limit = 5;
    let result: Result<IpcMessage, _> = decode_ipc_frame(&encoded, small_limit);

    match result {
        Err(CoreError::PayloadTooLarge { size, limit }) => {
            assert!(size > 5);
            assert_eq!(limit, 5);
        }
        _ => panic!("Expected CoreError::PayloadTooLarge"),
    }
}

#[test]
fn test_runtime_paths() {
    let dir = get_runtime_dir();
    assert!(dir.is_absolute());

    let lock = default_lock_path();
    assert_eq!(lock, dir.join("wayloop.lock"));

    let sock = default_socket_path();
    assert_eq!(sock, dir.join("wayloop.sock"));
}

#[test]
fn test_png_header_validation() {
    assert!(is_valid_png_header(&[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00
    ]));
    assert!(!is_valid_png_header(&[]));
    assert!(!is_valid_png_header(&[0x89, b'P', b'N', b'G']));
    assert!(!is_valid_png_header(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0, 0, 0]));
    assert!(!is_valid_png_header(b"not_a_png_file"));
}

#[test]
fn test_decode_ipc_payload_direct() {
    let msg = IpcMessage::StatusRequest;
    let frame = encode_ipc_frame(&msg).expect("Encoding frame");
    let decoded: IpcMessage =
        decode_ipc_payload(&frame[FRAME_HEADER_LEN..]).expect("Direct payload decode");
    assert_eq!(decoded, msg);

    assert!(matches!(
        decode_ipc_payload::<IpcMessage>(b"{invalid"),
        Err(CoreError::Serialization(_))
    ));
}

#[test]
fn test_ipc_clipboard_messages_roundtrip() {
    let messages = [
        IpcMessage::OpenClipboardPicker,
        IpcMessage::ClipList { limit: None },
        IpcMessage::ClipList { limit: Some(25) },
        IpcMessage::ClipGetPreview {
            id: 42,
            max_dim: 128,
        },
        IpcMessage::ClipSelect { id: 7 },
        IpcMessage::ClipDelete { id: 8 },
        IpcMessage::ClipSetPin {
            id: 9,
            pinned: true,
        },
        IpcMessage::ClipClear {
            include_pinned: false,
        },
        IpcMessage::ClipClear {
            include_pinned: true,
        },
        IpcMessage::ReloadConfig,
    ];

    for msg in messages {
        let encoded = encode_ipc_frame(&msg).expect("Encoding clipboard IPC message");
        let decoded: IpcMessage = decode_ipc_frame(&encoded, DEFAULT_MAX_IPC_PAYLOAD_BYTES)
            .expect("Decoding clipboard IPC message");
        assert_eq!(decoded, msg);
    }
}

#[test]
fn test_ipc_clipboard_responses_roundtrip() {
    let list_resp = IpcResponse::ClipList {
        entries: vec![
            ClipEntryMeta {
                id: 1,
                kind: ClipEntryKind::Text,
                preview: "hello world".to_string(),
                byte_len: 11,
                width: None,
                height: None,
                created_at_unix: 1_700_000_000,
                pinned: true,
            },
            ClipEntryMeta {
                id: 2,
                kind: ClipEntryKind::Image,
                preview: "1920x1080 PNG".to_string(),
                byte_len: 102_400,
                width: Some(1920),
                height: Some(1080),
                created_at_unix: 1_700_000_010,
                pinned: false,
            },
        ],
        total_bytes: 102_411,
        max_memory_bytes: 64 * 1024 * 1024,
        persist: false,
        enabled: true,
    };

    let encoded_list = encode_ipc_frame(&list_resp).expect("Encoding ClipList response");
    let decoded_list: IpcResponse = decode_ipc_frame(&encoded_list, DEFAULT_MAX_IPC_PAYLOAD_BYTES)
        .expect("Decoding ClipList response");
    assert_eq!(decoded_list, list_resp);

    let preview_resp = IpcResponse::ClipPreview {
        id: 2,
        width: 128,
        height: 72,
        byte_len: 4096,
    };
    let encoded_preview = encode_ipc_frame(&preview_resp).expect("Encoding ClipPreview response");
    let decoded_preview: IpcResponse =
        decode_ipc_frame(&encoded_preview, DEFAULT_MAX_IPC_PAYLOAD_BYTES)
            .expect("Decoding ClipPreview response");
    assert_eq!(decoded_preview, preview_resp);
}

#[test]
fn test_daemon_status_backwards_compatible_deserialization() {
    let legacy_json = br#"{
        "pid": 4242,
        "overlay_active": true,
        "has_clipboard_data": false,
        "uptime_secs": 120
    }"#;
    let status: DaemonStatus =
        decode_ipc_payload(legacy_json).expect("Legacy DaemonStatus JSON must deserialize");
    assert_eq!(status.pid, 4242);
    assert!(status.overlay_active);
    assert!(!status.has_clipboard_data);
    assert_eq!(status.uptime_secs, 120);
    assert_eq!(status.clip_history_len, 0);
    assert!(!status.clip_picker_active);
}
