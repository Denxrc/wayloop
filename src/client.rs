//! IPC client transport for the Wayloop command-line interface.

use anyhow::{Context, Result};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::time::timeout;
use wayloop_core::{FRAME_HEADER_LEN, IpcMessage, IpcResponse, decode_ipc_frame, encode_ipc_frame};

/// Timeout for connecting and exchanging messages with the daemon socket.
const SOCKET_TIMEOUT: Duration = Duration::from_secs(3);

/// Sends an IPC message to the daemon and awaits a response.
pub async fn send_ipc_request(
    sock_path: &Path,
    message: &IpcMessage,
    max_payload_bytes: u32,
) -> Result<IpcResponse> {
    let connect_future = UnixStream::connect(sock_path);
    let mut stream = timeout(SOCKET_TIMEOUT, connect_future)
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
