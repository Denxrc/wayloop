//! Synchronous Unix-domain socket IPC client helpers shared across CLI and overlay binaries.

use super::{FRAME_HEADER_LEN, IpcMessage, IpcResponse, decode_ipc_payload, encode_ipc_frame};
use crate::error::{CoreError, CoreResult};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

/// Default timeout for synchronous control IPC requests.
pub const DEFAULT_SYNC_IPC_TIMEOUT: Duration = Duration::from_secs(3);

/// Default timeout for synchronous IPC requests carrying binary PNG payloads.
pub const DEFAULT_SYNC_BINARY_TIMEOUT: Duration = Duration::from_secs(10);

fn read_frame_sync(
    stream: &mut UnixStream,
    max_payload_bytes: u32,
    sock_path: &Path,
) -> CoreResult<Vec<u8>> {
    let mut header = [0u8; FRAME_HEADER_LEN];
    stream
        .read_exact(&mut header)
        .map_err(|err| CoreError::Io {
            context: format!("reading IPC response header from {:?}", sock_path),
            source: err,
        })?;

    let payload_len = u32::from_be_bytes(header);
    if payload_len > max_payload_bytes {
        return Err(CoreError::PayloadTooLarge {
            size: payload_len as usize,
            limit: max_payload_bytes as usize,
        });
    }

    let mut payload = vec![0u8; payload_len as usize];
    stream
        .read_exact(&mut payload)
        .map_err(|err| CoreError::Io {
            context: format!("reading IPC response payload from {:?}", sock_path),
            source: err,
        })?;
    Ok(payload)
}

/// Sends an IPC message (optionally followed by a raw binary payload) and reads the response frame
/// (plus an optional raw PNG preview tail when `expect_preview_tail` is `true`).
pub fn exchange_ipc_sync(
    sock_path: &Path,
    message: &IpcMessage,
    binary_payload: Option<&[u8]>,
    max_payload_bytes: u32,
    expect_preview_tail: bool,
    control_timeout: Duration,
    binary_timeout: Duration,
) -> CoreResult<(IpcResponse, Option<Vec<u8>>)> {
    let mut stream = UnixStream::connect(sock_path).map_err(|err| CoreError::Io {
        context: format!("connecting to IPC socket {:?}", sock_path),
        source: err,
    })?;

    let write_timeout = if binary_payload.is_some() {
        binary_timeout
    } else {
        control_timeout
    };
    stream
        .set_write_timeout(Some(write_timeout))
        .map_err(|err| CoreError::Io {
            context: format!("setting write timeout on IPC socket {:?}", sock_path),
            source: err,
        })?;
    stream
        .set_read_timeout(Some(control_timeout))
        .map_err(|err| CoreError::Io {
            context: format!("setting read timeout on IPC socket {:?}", sock_path),
            source: err,
        })?;

    let frame = encode_ipc_frame(message)?;
    stream.write_all(&frame).map_err(|err| CoreError::Io {
        context: format!("writing IPC request frame to {:?}", sock_path),
        source: err,
    })?;

    if let Some(bytes) = binary_payload
        && let Err(write_err) = stream.write_all(bytes)
    {
        // If the daemon rejected the request early (e.g. daemon_busy or payload too large)
        // and closed the socket before draining the binary body, read its error frame first.
        if matches!(
            write_err.kind(),
            std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
        ) && let Ok(resp_bytes) = read_frame_sync(&mut stream, max_payload_bytes, sock_path)
            && let Ok(response) = decode_ipc_payload::<IpcResponse>(&resp_bytes)
        {
            return Ok((response, None));
        }
        return Err(CoreError::Io {
            context: format!("writing IPC binary payload to {:?}", sock_path),
            source: write_err,
        });
    }

    stream.flush().map_err(|err| CoreError::Io {
        context: format!("flushing IPC request to {:?}", sock_path),
        source: err,
    })?;

    let resp_bytes = read_frame_sync(&mut stream, max_payload_bytes, sock_path)?;
    let response: IpcResponse = decode_ipc_payload(&resp_bytes)?;

    if expect_preview_tail && let IpcResponse::ClipPreview { byte_len, .. } = response {
        if byte_len == 0 {
            return Err(CoreError::Ipc(
                "ClipPreview payload byte_len is zero".to_string(),
            ));
        }
        if byte_len > max_payload_bytes {
            return Err(CoreError::PayloadTooLarge {
                size: byte_len as usize,
                limit: max_payload_bytes as usize,
            });
        }
        stream
            .set_read_timeout(Some(binary_timeout))
            .map_err(|err| CoreError::Io {
                context: format!("setting preview read timeout on IPC socket {:?}", sock_path),
                source: err,
            })?;
        let mut png = vec![0u8; byte_len as usize];
        stream.read_exact(&mut png).map_err(|err| CoreError::Io {
            context: format!("reading clip preview payload from {:?}", sock_path),
            source: err,
        })?;
        return Ok((response, Some(png)));
    }

    Ok((response, None))
}

/// Sends a control IPC message synchronously without a binary payload.
pub fn send_ipc_request_sync(
    sock_path: &Path,
    message: &IpcMessage,
    max_payload_bytes: u32,
    timeout: Duration,
) -> CoreResult<IpcResponse> {
    let (resp, _) = exchange_ipc_sync(
        sock_path,
        message,
        None,
        max_payload_bytes,
        false,
        timeout,
        timeout,
    )?;
    Ok(resp)
}

/// Sends an IPC message followed by a raw PNG payload synchronously.
pub fn send_ipc_crop_sync(
    sock_path: &Path,
    message: &IpcMessage,
    png_bytes: &[u8],
    max_payload_bytes: u32,
    control_timeout: Duration,
    binary_timeout: Duration,
) -> CoreResult<IpcResponse> {
    let (resp, _) = exchange_ipc_sync(
        sock_path,
        message,
        Some(png_bytes),
        max_payload_bytes,
        false,
        control_timeout,
        binary_timeout,
    )?;
    Ok(resp)
}

/// Fetches a downscaled PNG thumbnail preview for a clipboard history entry synchronously.
pub fn fetch_clip_preview_sync(
    sock_path: &Path,
    id: u64,
    max_dim: u32,
    max_payload_bytes: u32,
    timeout: Duration,
) -> CoreResult<(u32, u32, Vec<u8>)> {
    let (resp, tail) = exchange_ipc_sync(
        sock_path,
        &IpcMessage::ClipGetPreview { id, max_dim },
        None,
        max_payload_bytes,
        true,
        timeout,
        timeout,
    )?;
    match (resp, tail) {
        (IpcResponse::ClipPreview { width, height, .. }, Some(png)) => Ok((width, height, png)),
        (IpcResponse::Error { message }, _) => Err(CoreError::Ipc(message)),
        (other, _) => Err(CoreError::Ipc(format!(
            "unexpected response to ClipGetPreview({}): {:?}",
            id, other
        ))),
    }
}

#[cfg(test)]
#[path = "client_test.rs"]
mod tests;
