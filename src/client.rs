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

/// Synchronously sends a control IPC message without Tokio.
/// Used by short-lived single-threaded UI processes (`__overlay`, `__clip`).
pub fn send_ipc_request_sync(
    sock_path: &Path,
    message: &IpcMessage,
    max_payload_bytes: u32,
) -> Result<IpcResponse> {
    let (response, _) = exchange_ipc_sync(sock_path, message, None, max_payload_bytes, false)?;
    Ok(response)
}

/// Synchronously sends a `SubmitCrop` IPC message followed by raw PNG bytes without Tokio.
/// Used by the short-lived single-threaded `wayloop __overlay` child process.
pub fn send_ipc_crop_sync(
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

    let (response, _) = exchange_ipc_sync(
        sock_path,
        message,
        Some(png_bytes),
        max_payload_bytes,
        false,
    )?;
    Ok(response)
}

/// Synchronously requests a downscaled PNG thumbnail for clipboard history entry `id`.
pub fn fetch_clip_preview_sync(
    sock_path: &Path,
    id: u64,
    max_dim: u32,
    max_payload_bytes: u32,
) -> Result<(u32, u32, Vec<u8>)> {
    let msg = IpcMessage::ClipGetPreview { id, max_dim };
    let (response, tail) = exchange_ipc_sync(sock_path, &msg, None, max_payload_bytes, true)?;
    match response {
        IpcResponse::ClipPreview { width, height, .. } => {
            let bytes = tail.context("Missing PNG preview payload after ClipPreview header")?;
            Ok((width, height, bytes))
        }
        IpcResponse::Error { message } => anyhow::bail!("{message}"),
        other => anyhow::bail!("Unexpected daemon response for ClipGetPreview: {other:?}"),
    }
}

/// Asynchronously requests a downscaled PNG thumbnail for clipboard history entry `id`.
pub async fn fetch_clip_preview(
    sock_path: &Path,
    id: u64,
    max_dim: u32,
    max_payload_bytes: u32,
) -> Result<(u32, u32, Vec<u8>)> {
    let mut stream = timeout(SOCKET_TIMEOUT, UnixStream::connect(sock_path))
        .await
        .context("Timeout connecting to daemon socket")?
        .with_context(|| {
            format!(
                "Failed to connect to daemon socket {:?} (daemon may not be running)",
                sock_path
            )
        })?;

    let msg = IpcMessage::ClipGetPreview { id, max_dim };
    let frame = encode_ipc_frame(&msg).context("Failed to serialize IPC frame message")?;
    timeout(SOCKET_TIMEOUT, stream.write_all(&frame))
        .await
        .context("Timeout sending ClipGetPreview request")?
        .context("Failed to write ClipGetPreview frame")?;

    let mut header = [0u8; FRAME_HEADER_LEN];
    timeout(SOCKET_TIMEOUT, stream.read_exact(&mut header))
        .await
        .context("Timeout awaiting ClipPreview header")?
        .context("Failed to read ClipPreview header")?;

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
        .context("Timeout reading ClipPreview JSON body")?
        .context("Failed to read ClipPreview JSON body")?;

    let response: IpcResponse =
        decode_ipc_payload(&payload).context("Failed to deserialize ClipPreview response")?;

    match response {
        IpcResponse::ClipPreview {
            width,
            height,
            byte_len,
            ..
        } => {
            if byte_len == 0 || byte_len > max_payload_bytes {
                anyhow::bail!(
                    "Preview PNG size ({} bytes) is invalid or exceeds limit ({} bytes)",
                    byte_len,
                    max_payload_bytes
                );
            }
            let mut png_bytes = vec![0u8; byte_len as usize];
            timeout(BINARY_TRANSFER_TIMEOUT, stream.read_exact(&mut png_bytes))
                .await
                .context("Timeout reading preview PNG payload")?
                .context("Failed to read preview PNG payload")?;
            Ok((width, height, png_bytes))
        }
        IpcResponse::Error { message } => anyhow::bail!("{message}"),
        other => anyhow::bail!("Unexpected daemon response for ClipGetPreview: {other:?}"),
    }
}

fn exchange_ipc_sync(
    sock_path: &Path,
    message: &IpcMessage,
    binary_payload: Option<&[u8]>,
    max_payload_bytes: u32,
    expect_preview_tail: bool,
) -> Result<(IpcResponse, Option<Vec<u8>>)> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream as StdUnixStream;

    let mut stream = StdUnixStream::connect(sock_path).with_context(|| {
        format!(
            "Failed to connect to daemon socket {:?} (daemon may not be running)",
            sock_path
        )
    })?;
    stream
        .set_read_timeout(Some(if expect_preview_tail {
            BINARY_TRANSFER_TIMEOUT
        } else {
            SOCKET_TIMEOUT
        }))
        .context("Failed to configure socket read timeout")?;
    stream
        .set_write_timeout(Some(if binary_payload.is_some() {
            BINARY_TRANSFER_TIMEOUT
        } else {
            SOCKET_TIMEOUT
        }))
        .context("Failed to configure socket write timeout")?;

    let frame = encode_ipc_frame(message).context("Failed to serialize IPC frame message")?;
    stream
        .write_all(&frame)
        .context("Failed to write frame to daemon socket")?;
    if let Some(bytes) = binary_payload {
        stream
            .write_all(bytes)
            .context("Failed to write binary crop payload to daemon socket")?;
    }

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

    let tail = if expect_preview_tail && let IpcResponse::ClipPreview { byte_len, .. } = &response {
        if *byte_len == 0 || *byte_len > max_payload_bytes {
            anyhow::bail!(
                "Preview PNG size ({} bytes) is invalid or exceeds limit ({} bytes)",
                byte_len,
                max_payload_bytes
            );
        }
        let mut bytes = vec![0u8; *byte_len as usize];
        stream
            .read_exact(&mut bytes)
            .context("Failed to read preview PNG payload")?;
        Some(bytes)
    } else {
        None
    };

    Ok((response, tail))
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
#[path = "client_test.rs"]
mod tests;
