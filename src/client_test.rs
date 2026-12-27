//! Unit tests for `wayloop::client`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener as StdUnixListener;
use wayloop_core::CaptureAction;

fn temp_sock_path(label: &str) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("wayloop_sync_ipc_{}_{}", std::process::id(), label));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir.join("test.sock")
}

fn cleanup_sock(sock_path: &Path) {
    if let Some(dir) = sock_path.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn test_send_ipc_crop_sync_roundtrip_and_oversized_reject() {
    let sock_path = temp_sock_path("crop");
    let listener = StdUnixListener::bind(&sock_path).expect("bind sync listener");
    let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];
    let expected_png = png.to_vec();

    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept client");
        let mut hdr = [0u8; FRAME_HEADER_LEN];
        stream.read_exact(&mut hdr).expect("read header");
        let len = u32::from_be_bytes(hdr) as usize;
        let mut json_buf = vec![0u8; len];
        stream.read_exact(&mut json_buf).expect("read json");
        let msg: IpcMessage = decode_ipc_payload(&json_buf).expect("decode msg");
        let byte_len = match msg {
            IpcMessage::SubmitCrop { byte_len, .. } => byte_len as usize,
            other => panic!("Expected SubmitCrop, got {:?}", other),
        };
        let mut body = vec![0u8; byte_len];
        stream.read_exact(&mut body).expect("read png body");
        assert_eq!(body, expected_png);

        let resp = encode_ipc_frame(&IpcResponse::Ok {
            state: "crop_received".to_string(),
        })
        .expect("encode resp");
        stream.write_all(&resp).expect("write resp");
    });

    let msg = IpcMessage::SubmitCrop {
        action: CaptureAction::Copy,
        width: 2,
        height: 2,
        byte_len: png.len() as u32,
    };
    let resp = send_ipc_crop_sync(&sock_path, &msg, &png, 1024).expect("sync crop succeeds");
    assert!(matches!(resp, IpcResponse::Ok { ref state } if state == "crop_received"));
    server.join().expect("server thread joined");

    // Oversized payload rejected before connecting.
    assert!(send_ipc_crop_sync(&sock_path, &msg, &png, 4).is_err());

    cleanup_sock(&sock_path);
}

#[test]
fn test_send_ipc_request_sync_roundtrip() {
    let sock_path = temp_sock_path("req");
    let listener = StdUnixListener::bind(&sock_path).expect("bind listener");

    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept client");
        let mut hdr = [0u8; FRAME_HEADER_LEN];
        stream.read_exact(&mut hdr).expect("read header");
        let len = u32::from_be_bytes(hdr) as usize;
        let mut json_buf = vec![0u8; len];
        stream.read_exact(&mut json_buf).expect("read json");
        let msg: IpcMessage = decode_ipc_payload(&json_buf).expect("decode msg");
        assert_eq!(msg, IpcMessage::ReloadConfig);

        let resp = encode_ipc_frame(&IpcResponse::Ok {
            state: "config_reloaded".to_string(),
        })
        .expect("encode resp");
        stream.write_all(&resp).expect("write resp");
    });

    let resp = send_ipc_request_sync(&sock_path, &IpcMessage::ReloadConfig, 4096)
        .expect("sync request succeeds");
    assert!(matches!(resp, IpcResponse::Ok { ref state } if state == "config_reloaded"));
    server.join().expect("join server");

    cleanup_sock(&sock_path);
}

#[test]
fn test_fetch_clip_preview_sync_roundtrip_and_error_and_limit() {
    // 1. Successful preview fetch.
    let sock_path = temp_sock_path("prev_ok");
    let listener = StdUnixListener::bind(&sock_path).expect("bind listener");
    let png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 9, 8, 7];
    let expected = png.clone();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut hdr = [0u8; FRAME_HEADER_LEN];
        stream.read_exact(&mut hdr).expect("read hdr");
        let len = u32::from_be_bytes(hdr) as usize;
        let mut buf = vec![0u8; len];
        stream.read_exact(&mut buf).expect("read body");
        let msg: IpcMessage = decode_ipc_payload(&buf).expect("decode");
        assert_eq!(msg, IpcMessage::ClipGetPreview { id: 5, max_dim: 96 });

        let resp = encode_ipc_frame(&IpcResponse::ClipPreview {
            id: 5,
            width: 96,
            height: 48,
            byte_len: expected.len() as u32,
        })
        .expect("encode preview");
        stream.write_all(&resp).expect("write hdr");
        stream.write_all(&expected).expect("write png");
    });

    let (w, h, bytes) =
        fetch_clip_preview_sync(&sock_path, 5, 96, 1024).expect("preview fetch succeeds");
    assert_eq!((w, h), (96, 48));
    assert_eq!(bytes, png);
    server.join().expect("join");
    cleanup_sock(&sock_path);

    // 2. Error response propagated.
    let sock_err = temp_sock_path("prev_err");
    let listener = StdUnixListener::bind(&sock_err).expect("bind listener");
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut hdr = [0u8; FRAME_HEADER_LEN];
        stream.read_exact(&mut hdr).expect("read hdr");
        let len = u32::from_be_bytes(hdr) as usize;
        let mut buf = vec![0u8; len];
        stream.read_exact(&mut buf).expect("read body");
        let resp = encode_ipc_frame(&IpcResponse::Error {
            message: "not found".to_string(),
        })
        .expect("encode err");
        stream.write_all(&resp).expect("write err");
    });
    let err = fetch_clip_preview_sync(&sock_err, 99, 64, 1024).expect_err("must fail");
    assert!(err.to_string().contains("not found"));
    server.join().expect("join");
    cleanup_sock(&sock_err);

    // 3. Oversized preview header rejected before allocating payload buffer.
    let sock_lim = temp_sock_path("prev_lim");
    let listener = StdUnixListener::bind(&sock_lim).expect("bind listener");
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut hdr = [0u8; FRAME_HEADER_LEN];
        stream.read_exact(&mut hdr).expect("read hdr");
        let len = u32::from_be_bytes(hdr) as usize;
        let mut buf = vec![0u8; len];
        stream.read_exact(&mut buf).expect("read body");
        let resp = encode_ipc_frame(&IpcResponse::ClipPreview {
            id: 1,
            width: 64,
            height: 64,
            byte_len: 4096,
        })
        .expect("encode preview");
        stream.write_all(&resp).expect("write hdr");
    });
    assert!(fetch_clip_preview_sync(&sock_lim, 1, 64, 512).is_err());
    server.join().expect("join");
    cleanup_sock(&sock_lim);
}

#[tokio::test]
async fn test_async_ipc_crop_reads_daemon_error_on_epipe() {
    let sock = temp_sock_path("async_epipe");
    let listener = tokio::net::UnixListener::bind(&sock).expect("bind async mock socket");
    let large_png = vec![0xBBu8; 2 * 1024 * 1024];

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut hdr = [0u8; FRAME_HEADER_LEN];
        stream.read_exact(&mut hdr).await.expect("read hdr");
        let len = u32::from_be_bytes(hdr) as usize;
        let mut buf = vec![0u8; len];
        stream.read_exact(&mut buf).await.expect("read body");
        let resp = encode_ipc_frame(&IpcResponse::Error {
            message: "daemon_busy".to_string(),
        })
        .expect("encode error");
        let _ = stream.write_all(&resp).await;
        let _ = stream.flush().await;
        drop(stream);
    });

    let resp = send_ipc_crop(
        &sock,
        &IpcMessage::SubmitCrop {
            action: CaptureAction::Copy,
            width: 64,
            height: 64,
            byte_len: large_png.len() as u32,
        },
        &large_png,
        wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES,
    )
    .await
    .expect("async send_ipc_crop must recover daemon error frame on EPIPE");
    server.await.expect("server task");
    cleanup_sock(&sock);
    assert_eq!(
        resp,
        IpcResponse::Error {
            message: "daemon_busy".to_string()
        }
    );
}
