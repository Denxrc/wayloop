//! IPC client transport for the Wayloop command-line interface.

use anyhow::{Context, Result};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::time::timeout;
use wayloop_core::{FRAME_HEADER_LEN, IpcMessage, IpcResponse, decode_ipc_frame, encode_ipc_frame};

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

    let mut full_frame = Vec::with_capacity(FRAME_HEADER_LEN + payload.len());
    full_frame.extend_from_slice(&header);
    full_frame.extend_from_slice(&payload);

    let response: IpcResponse = decode_ipc_frame(&full_frame, max_payload_bytes)
        .context("Failed to deserialize daemon response")?;

    Ok(response)
}
