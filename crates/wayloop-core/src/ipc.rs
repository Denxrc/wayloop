//! IPC protocol for communication between CLI, daemon, and overlay over Unix domain sockets.

use crate::config::{CaptureAction, CaptureMode};
use crate::error::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};

use std::fs::{self, DirBuilder};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Default maximum IPC payload limit (50 MB).
pub const DEFAULT_MAX_IPC_PAYLOAD_BYTES: u32 = 50 * 1024 * 1024;

/// IPC frame header length (4 bytes u32 big-endian).
pub const FRAME_HEADER_LEN: usize = 4;

/// Standard 8-byte PNG signature magic header.
pub const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Validates that a byte slice begins with the standard 8-byte PNG magic header.
pub fn is_valid_png_header(data: &[u8]) -> bool {
    data.starts_with(&PNG_MAGIC)
}

/// Returns the path to an isolated runtime directory.
/// Priority: $XDG_RUNTIME_DIR -> /run/user/<UID> -> /tmp/wayloop-<UID>.
pub fn get_runtime_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if path.exists() {
                return path;
            }
        }
    }

    let uid = rustix::process::getuid().as_raw();
    let run_user = PathBuf::from(format!("/run/user/{}", uid));
    if run_user.exists() {
        return run_user;
    }

    let fallback = std::env::temp_dir().join(format!("wayloop-{}", uid));
    if ensure_private_runtime_dir(&fallback, uid) {
        return fallback;
    }

    tracing::warn!(
        path = ?fallback,
        "Unsafe or inaccessible runtime fallback directory; using PID-scoped private directory"
    );
    let pid_fallback = std::env::temp_dir().join(format!("wayloop-{}-{}", uid, std::process::id()));
    let _ = ensure_private_runtime_dir(&pid_fallback, uid);
    pid_fallback
}

fn ensure_private_runtime_dir(dir: &Path, expected_uid: u32) -> bool {
    if !dir.exists() {
        let mut builder = DirBuilder::new();
        builder.recursive(true).mode(0o700);
        if builder.create(dir).is_err() {
            return false;
        }
    }

    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != expected_uid {
                return false;
            }
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).is_ok()
        }
        Err(_) => false,
    }
}

/// Default path to the daemon lock file `wayloop.lock`.
pub fn default_lock_path() -> PathBuf {
    get_runtime_dir().join("wayloop.lock")
}

/// Default path to the daemon IPC Unix domain socket `wayloop.sock`.
pub fn default_socket_path() -> PathBuf {
    get_runtime_dir().join("wayloop.sock")
}

/// Messages sent by clients (CLI or overlay) to the background daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum IpcMessage {
    /// Triggers or toggles the capture overlay state.
    TriggerCapture {
        /// Selection mode override from CLI.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<CaptureMode>,

        /// Target action override from CLI.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<CaptureAction>,

        /// Toolbar visibility flag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        show_toolbar: Option<bool>,
    },

    /// Submits cropped image metadata from overlay to daemon.
    /// Raw PNG bytes follow immediately on the socket after this frame.
    SubmitCrop {
        /// Action to execute.
        action: CaptureAction,
        /// Crop width in physical pixels.
        width: u32,
        /// Crop height in physical pixels.
        height: u32,
        /// Byte length of following PNG binary payload.
        byte_len: u32,
    },

    /// Requests daemon runtime status.
    StatusRequest,

    /// Requests graceful daemon shutdown.
    StopRequest,
}

/// Responses sent by the daemon back to client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status")]
pub enum IpcResponse {
    /// Successful execution with status state string.
    #[serde(rename = "ok")]
    Ok {
        /// Status state identifier (e.g. "overlay_started", "overlay_cancelled").
        state: String,
    },

    /// Detailed daemon runtime status info.
    #[serde(rename = "status_info")]
    StatusInfo(DaemonStatus),

    /// Operation execution failure.
    #[serde(rename = "error")]
    Error {
        /// Error description.
        message: String,
    },
}

/// Detailed information about daemon process status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonStatus {
    /// Process ID (PID).
    pub pid: u32,
    /// Whether the capture overlay is currently active.
    pub overlay_active: bool,
    /// Whether the daemon is holding clipboard data.
    pub has_clipboard_data: bool,
    /// Process uptime in seconds.
    pub uptime_secs: u64,
}

/// Encodes a serializable payload into an IPC frame prefixed by a 4-byte big-endian length header.
pub fn encode_ipc_frame<T: Serialize>(payload: &T) -> CoreResult<Vec<u8>> {
    let json_bytes = serde_json::to_vec(payload).map_err(|err| {
        CoreError::Serialization(format!("failed to serialize JSON IPC frame: {}", err))
    })?;

    let len = u32::try_from(json_bytes.len()).map_err(|_| CoreError::PayloadTooLarge {
        size: json_bytes.len(),
        limit: u32::MAX as usize,
    })?;
    let mut frame = Vec::with_capacity(FRAME_HEADER_LEN + json_bytes.len());
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(&json_bytes);

    Ok(frame)
}

/// Decodes a JSON IPC payload slice directly without requiring a 4-byte frame length prefix.
pub fn decode_ipc_payload<T: for<'de> Deserialize<'de>>(payload: &[u8]) -> CoreResult<T> {
    serde_json::from_slice(payload).map_err(|err| {
        CoreError::Serialization(format!("failed to deserialize JSON IPC frame: {}", err))
    })
}

/// Decodes payload from an IPC frame with pre-allocation size check.
pub fn decode_ipc_frame<T: for<'de> Deserialize<'de>>(
    data: &[u8],
    max_payload_bytes: u32,
) -> CoreResult<T> {
    if data.len() < FRAME_HEADER_LEN {
        return Err(CoreError::Ipc(format!(
            "Insufficient data for frame header (received {} bytes, expected {})",
            data.len(),
            FRAME_HEADER_LEN
        )));
    }

    let length_bytes: [u8; 4] = [data[0], data[1], data[2], data[3]];
    let payload_len = u32::from_be_bytes(length_bytes);

    if payload_len > max_payload_bytes {
        return Err(CoreError::PayloadTooLarge {
            size: payload_len as usize,
            limit: max_payload_bytes as usize,
        });
    }

    let total_len =
        FRAME_HEADER_LEN
            .checked_add(payload_len as usize)
            .ok_or(CoreError::PayloadTooLarge {
                size: payload_len as usize,
                limit: max_payload_bytes as usize,
            })?;
    if data.len() < total_len {
        return Err(CoreError::Ipc(format!(
            "Incomplete IPC frame: expected {} bytes, received {}",
            total_len,
            data.len()
        )));
    }

    let payload_bytes = &data[FRAME_HEADER_LEN..total_len];
    decode_ipc_payload(payload_bytes)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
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
}
