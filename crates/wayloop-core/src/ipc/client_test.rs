//! Unit tests for `wayloop_core::ipc::client`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::config::CaptureAction;
use crate::ipc::{DEFAULT_MAX_IPC_PAYLOAD_BYTES, DaemonStatus, PNG_MAGIC};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_socket_path(label: &str) -> PathBuf {
    let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "wayloop_core_ipc_{}_{}_{}.sock",
        label,
        std::process::id(),
        id
    ))
}

struct SocketCleanup(PathBuf);

impl Drop for SocketCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn test_send_ipc_request_sync_status_roundtrip() {
    let sock = temp_socket_path("status");
    let _cleanup = SocketCleanup(sock.clone());
    let listener = UnixListener::bind(&sock).expect("bind mock socket");

    let expected = IpcResponse::StatusInfo(DaemonStatus {
        pid: 42,
        overlay_active: true,
        has_clipboard_data: false,
        uptime_secs: 99,
        clip_history_len: 3,
        clip_picker_active: false,
    });
    let expected_clone = expected.clone();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let payload = read_frame_sync(
            &mut stream,
            DEFAULT_MAX_IPC_PAYLOAD_BYTES,
            Path::new("test"),
        )
        .expect("read request");
        let msg: IpcMessage = decode_ipc_payload(&payload).expect("decode request");
        assert_eq!(msg, IpcMessage::StatusRequest);
        let frame = encode_ipc_frame(&expected_clone).expect("encode response");
        stream.write_all(&frame).expect("write response");
    });

    let actual = send_ipc_request_sync(
        &sock,
        &IpcMessage::StatusRequest,
        DEFAULT_MAX_IPC_PAYLOAD_BYTES,
        DEFAULT_SYNC_IPC_TIMEOUT,
    )
    .expect("status request succeeds");
    server.join().expect("server thread");
    assert_eq!(actual, expected);
}

#[test]
fn test_send_ipc_crop_sync_binary_tail() {
    let sock = temp_socket_path("crop");
    let _cleanup = SocketCleanup(sock.clone());
    let listener = UnixListener::bind(&sock).expect("bind mock socket");

    let mut png = PNG_MAGIC.to_vec();
    png.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
    let png_expected = png.clone();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let payload = read_frame_sync(
            &mut stream,
            DEFAULT_MAX_IPC_PAYLOAD_BYTES,
            Path::new("test"),
        )
        .expect("read crop header");
        let msg: IpcMessage = decode_ipc_payload(&payload).expect("decode crop header");
        match msg {
            IpcMessage::SubmitCrop {
                action,
                width,
                height,
                byte_len,
            } => {
                assert_eq!(action, CaptureAction::Copy);
                assert_eq!(width, 16);
                assert_eq!(height, 8);
                assert_eq!(byte_len as usize, png_expected.len());
                let mut body = vec![0u8; byte_len as usize];
                stream.read_exact(&mut body).expect("read png tail");
                assert_eq!(body, png_expected);
            }
            other => panic!("unexpected message: {:?}", other),
        }
        let resp = encode_ipc_frame(&IpcResponse::Ok {
            state: "accepted".to_string(),
        })
        .expect("encode response");
        stream.write_all(&resp).expect("write response");
    });

    let resp = send_ipc_crop_sync(
        &sock,
        &IpcMessage::SubmitCrop {
            action: CaptureAction::Copy,
            width: 16,
            height: 8,
            byte_len: png.len() as u32,
        },
        &png,
        DEFAULT_MAX_IPC_PAYLOAD_BYTES,
        DEFAULT_SYNC_IPC_TIMEOUT,
        DEFAULT_SYNC_BINARY_TIMEOUT,
    )
    .expect("crop send succeeds");
    server.join().expect("server thread");
    assert_eq!(
        resp,
        IpcResponse::Ok {
            state: "accepted".to_string()
        }
    );
}

#[test]
fn test_fetch_clip_preview_sync_tail() {
    let sock = temp_socket_path("preview");
    let _cleanup = SocketCleanup(sock.clone());
    let listener = UnixListener::bind(&sock).expect("bind mock socket");

    let mut preview = PNG_MAGIC.to_vec();
    preview.extend_from_slice(b"preview-bytes");
    let preview_clone = preview.clone();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let payload = read_frame_sync(
            &mut stream,
            DEFAULT_MAX_IPC_PAYLOAD_BYTES,
            Path::new("test"),
        )
        .expect("read preview request");
        let msg: IpcMessage = decode_ipc_payload(&payload).expect("decode preview request");
        assert_eq!(
            msg,
            IpcMessage::ClipGetPreview {
                id: 7,
                max_dim: 128
            }
        );
        let resp = encode_ipc_frame(&IpcResponse::ClipPreview {
            id: 7,
            width: 64,
            height: 32,
            byte_len: preview_clone.len() as u32,
        })
        .expect("encode preview header");
        stream.write_all(&resp).expect("write preview header");
        stream
            .write_all(&preview_clone)
            .expect("write preview tail");
    });

    let (w, h, bytes) = fetch_clip_preview_sync(
        &sock,
        7,
        128,
        DEFAULT_MAX_IPC_PAYLOAD_BYTES,
        DEFAULT_SYNC_IPC_TIMEOUT,
    )
    .expect("preview fetch succeeds");
    server.join().expect("server thread");
    assert_eq!((w, h), (64, 32));
    assert_eq!(bytes, preview);
}

#[test]
fn test_send_ipc_request_sync_rejects_oversized_response_frame() {
    let sock = temp_socket_path("oversized");
    let _cleanup = SocketCleanup(sock.clone());
    let listener = UnixListener::bind(&sock).expect("bind mock socket");

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_frame_sync(
            &mut stream,
            DEFAULT_MAX_IPC_PAYLOAD_BYTES,
            Path::new("test"),
        );
        stream
            .write_all(&999_999u32.to_be_bytes())
            .expect("write oversized header");
    });

    let err = send_ipc_request_sync(
        &sock,
        &IpcMessage::StatusRequest,
        1024,
        DEFAULT_SYNC_IPC_TIMEOUT,
    )
    .expect_err("oversized frame must be rejected");
    server.join().expect("server thread");
    assert!(matches!(
        err,
        CoreError::PayloadTooLarge {
            size: 999_999,
            limit: 1024
        }
    ));
}

#[test]
fn test_ipc_crop_reads_daemon_error_on_epipe() {
    let sock = temp_socket_path("epipe");
    let _cleanup = SocketCleanup(sock.clone());
    let listener = UnixListener::bind(&sock).expect("bind mock socket");

    // 2 MB payload exceeds typical socket send buffer so the peer closing triggers EPIPE/ECONNRESET.
    let large_png = vec![0xAAu8; 2 * 1024 * 1024];

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_frame_sync(
            &mut stream,
            DEFAULT_MAX_IPC_PAYLOAD_BYTES,
            Path::new("test"),
        )
        .expect("read crop header");
        let err_resp = encode_ipc_frame(&IpcResponse::Error {
            message: "daemon_busy".to_string(),
        })
        .expect("encode error");
        let _ = stream.write_all(&err_resp);
        let _ = stream.flush();
        drop(stream);
    });

    let resp = send_ipc_crop_sync(
        &sock,
        &IpcMessage::SubmitCrop {
            action: CaptureAction::Copy,
            width: 64,
            height: 64,
            byte_len: large_png.len() as u32,
        },
        &large_png,
        DEFAULT_MAX_IPC_PAYLOAD_BYTES,
        DEFAULT_SYNC_IPC_TIMEOUT,
        DEFAULT_SYNC_BINARY_TIMEOUT,
    )
    .expect("must recover daemon error frame on EPIPE");
    server.join().expect("server thread");
    assert_eq!(
        resp,
        IpcResponse::Error {
            message: "daemon_busy".to_string()
        }
    );
}

#[test]
fn test_fetch_clip_preview_sync_rejects_zero_byte_len() {
    let sock = temp_socket_path("preview_zero");
    let _cleanup = SocketCleanup(sock.clone());
    let listener = UnixListener::bind(&sock).expect("bind mock socket");

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_frame_sync(
            &mut stream,
            DEFAULT_MAX_IPC_PAYLOAD_BYTES,
            Path::new("test"),
        )
        .expect("read preview request");
        let resp = encode_ipc_frame(&IpcResponse::ClipPreview {
            id: 7,
            width: 1,
            height: 1,
            byte_len: 0,
        })
        .expect("encode preview header");
        stream.write_all(&resp).expect("write preview header");
    });

    let err = fetch_clip_preview_sync(
        &sock,
        7,
        128,
        DEFAULT_MAX_IPC_PAYLOAD_BYTES,
        DEFAULT_SYNC_IPC_TIMEOUT,
    )
    .expect_err("zero-byte ClipPreview must be rejected");
    server.join().expect("server thread");
    assert!(matches!(err, CoreError::Ipc(_)));
}
