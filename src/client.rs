//! IPC client transport for the Wayloop command-line interface.

use anyhow::{Context, Result};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::time::timeout;
use wayloop_core::{
    FRAME_HEADER_LEN, IpcMessage, IpcResponse, decode_ipc_payload, encode_ipc_frame,
};

/// Timeout for connecting and exchanging small control messages with the daemon socket.
const SOCKET_TIMEOUT: Duration = Duration::from_secs(3);

/// Timeout for transferring binary PNG crop payloads over the local Unix socket.
const BINARY_TRANSFER_TIMEOUT: Duration = Duration::from_secs(10);

/// Sends an IPC control message to the daemon and awaits a response.
pub async fn send_ipc_request(
    sock_path: &Path,
    message: &IpcMessage,
    max_payload_bytes: u32,
) -> Result<IpcResponse> {
    exchange_ipc(sock_path, message, None, max_payload_bytes).await
}

/// Sends an IPC message followed immediately by raw binary PNG payload bytes.
pub async fn send_ipc_crop(
    sock_path: &Path,
    message: &IpcMessage,
    png_bytes: &[u8],
    max_payload_bytes: u32,
) -> Result<IpcResponse> {
    if png_bytes.len() > max_payload_bytes as usize {
        anyhow::bail!(
            "Crop PNG payload ({} bytes) exceeds maximum allowed limit ({} bytes)",
            png_bytes.len(),
            max_payload_bytes
        );
    }

    exchange_ipc(sock_path, message, Some(png_bytes), max_payload_bytes).await
}

/// Synchronously sends a `SubmitCrop` IPC message followed by raw PNG bytes without Tokio.
/// Used by the short-lived single-threaded `wayloop __overlay` child process.
pub fn send_ipc_crop_sync(
    sock_path: &Path,
    message: &IpcMessage,
    png_bytes: &[u8],
    max_payload_bytes: u32,
) -> Result<IpcResponse> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream as StdUnixStream;

    if png_bytes.len() > max_payload_bytes as usize {
        anyhow::bail!(
            "Crop PNG payload ({} bytes) exceeds maximum allowed limit ({} bytes)",
            png_bytes.len(),
            max_payload_bytes
        );
    }

    let mut stream = StdUnixStream::connect(sock_path).with_context(|| {
        format!(
            "Failed to connect to daemon socket {:?} (daemon may not be running)",
            sock_path
        )
    })?;
    stream
        .set_read_timeout(Some(SOCKET_TIMEOUT))
        .context("Failed to configure socket read timeout")?;
    stream
        .set_write_timeout(Some(BINARY_TRANSFER_TIMEOUT))
        .context("Failed to configure socket write timeout")?;

    let frame = encode_ipc_frame(message).context("Failed to serialize IPC frame message")?;
    stream
        .write_all(&frame)
        .context("Failed to write frame to daemon socket")?;
    stream
        .write_all(png_bytes)
        .context("Failed to write binary crop payload to daemon socket")?;

    let mut header = [0u8; FRAME_HEADER_LEN];
    stream
        .read_exact(&mut header)
        .context("Failed to read response frame header")?;

    let payload_len = u32::from_be_bytes(header);
    if payload_len > max_payload_bytes {
        anyhow::bail!(
            "Daemon response size ({} bytes) exceeds maximum allowed limit ({} bytes)",
            payload_len,
            max_payload_bytes
        );
    }

    let mut payload = vec![0u8; payload_len as usize];
    stream
        .read_exact(&mut payload)
        .context("Failed to read daemon response frame body")?;

    let response: IpcResponse =
        decode_ipc_payload(&payload).context("Failed to deserialize daemon response")?;
    Ok(response)
}

async fn exchange_ipc(
    sock_path: &Path,
    message: &IpcMessage,
    binary_payload: Option<&[u8]>,
    max_payload_bytes: u32,
) -> Result<IpcResponse> {
    let mut stream = timeout(SOCKET_TIMEOUT, UnixStream::connect(sock_path))
        .await
        .context("Timeout connecting to daemon socket")?
        .with_context(|| {
            format!(
                "Failed to connect to daemon socket {:?} (daemon may not be running)",
                sock_path
            )
        })?;

    let frame = encode_ipc_frame(message).context("Failed to serialize IPC frame message")?;

    timeout(SOCKET_TIMEOUT, stream.write_all(&frame))
        .await
        .context("Timeout sending data to daemon")?
        .context("Failed to write frame to daemon socket")?;

    if let Some(bytes) = binary_payload {
        timeout(BINARY_TRANSFER_TIMEOUT, stream.write_all(bytes))
            .await
            .context("Timeout sending binary crop payload to daemon")?
            .context("Failed to write binary crop payload to daemon socket")?;
    }

    let mut header = [0u8; FRAME_HEADER_LEN];
    timeout(SOCKET_TIMEOUT, stream.read_exact(&mut header))
        .await
        .context("Timeout awaiting response from daemon")?
        .context("Failed to read response frame header")?;

    let payload_len = u32::from_be_bytes(header);
    if payload_len > max_payload_bytes {
        anyhow::bail!(
            "Daemon response size ({} bytes) exceeds maximum allowed limit ({} bytes)",
            payload_len,
            max_payload_bytes
        );
    }

    let mut payload = vec![0u8; payload_len as usize];
    timeout(SOCKET_TIMEOUT, stream.read_exact(&mut payload))
        .await
        .context("Timeout reading daemon response body")?
        .context("Failed to read daemon response frame body")?;

    let response: IpcResponse =
        decode_ipc_payload(&payload).context("Failed to deserialize daemon response")?;

    Ok(response)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener as StdUnixListener;
    use wayloop_core::CaptureAction;

    #[test]
    fn test_send_ipc_crop_sync_roundtrip_and_oversized_reject() {
        let dir = std::env::temp_dir().join(format!("wayloop_sync_ipc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let sock_path = dir.join("test.sock");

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

        let _ = std::fs::remove_dir_all(&dir);
    }
}
