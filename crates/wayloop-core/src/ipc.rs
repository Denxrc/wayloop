//! IPC protocol for communication between CLI, daemon, and overlay over Unix domain sockets.

pub mod client;

pub use client::{
    DEFAULT_SYNC_BINARY_TIMEOUT, DEFAULT_SYNC_IPC_TIMEOUT, exchange_ipc_sync,
    fetch_clip_preview_sync, send_ipc_crop_sync, send_ipc_request_sync,
};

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

/// Content kind stored in clipboard history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipEntryKind {
    /// UTF-8 plain text entry.
    Text,
    /// PNG image entry.
    Image,
}

/// Lightweight metadata describing one entry in clipboard history (sent over IPC without raw image blobs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipEntryMeta {
    /// Unique monotonically increasing entry identifier.
    pub id: u64,
    /// Entry payload kind.
    pub kind: ClipEntryKind,
    /// Short single-line UTF-8 text preview or human-readable image summary.
    pub preview: String,
    /// Payload size in bytes.
    pub byte_len: usize,
    /// Image width in pixels (present for images when known).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Image height in pixels (present for images when known).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// UNIX timestamp in seconds when the entry was last copied/promoted.
    pub created_at_unix: u64,
    /// Whether the entry is pinned (protected from LRU eviction and normal clear).
    pub pinned: bool,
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

    /// Opens or toggles the interactive clipboard history picker.
    OpenClipboardPicker,

    /// Requests lightweight metadata for clipboard history entries.
    ClipList {
        /// Optional maximum number of entries to return.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
    },

    /// Requests a downscaled PNG preview thumbnail for an image history entry.
    ClipGetPreview {
        /// Entry identifier.
        id: u64,
        /// Maximum preview dimension in pixels.
        max_dim: u32,
    },

    /// Restores the specified history entry to the Wayland clipboard.
    ClipSelect {
        /// Entry identifier.
        id: u64,
    },

    /// Deletes the specified entry from clipboard history.
    ClipDelete {
        /// Entry identifier.
        id: u64,
    },

    /// Updates the pinned state of a clipboard history entry.
    ClipSetPin {
        /// Entry identifier.
        id: u64,
        /// Target pinned state.
        pinned: bool,
    },

    /// Clears clipboard history entries.
    ClipClear {
        /// When `true`, also removes pinned entries and clears the active selection.
        #[serde(default)]
        include_pinned: bool,
    },

    /// Instructs the daemon to reload `config.toml` from disk immediately.
    ReloadConfig,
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

    /// Clipboard history listing metadata and memory usage summary.
    #[serde(rename = "clip_list")]
    ClipList {
        /// Ordered list of clipboard history entries (newest first).
        entries: Vec<ClipEntryMeta>,
        /// Total bytes currently occupied by history payloads.
        total_bytes: usize,
        /// Configured maximum memory budget in bytes.
        max_memory_bytes: usize,
        /// Whether disk persistence is currently enabled.
        persist: bool,
        /// Whether background clipboard history collection is enabled.
        enabled: bool,
    },

    /// Header preceding raw PNG thumbnail bytes for a clipboard image preview.
    #[serde(rename = "clip_preview")]
    ClipPreview {
        /// Entry identifier.
        id: u64,
        /// Preview width in pixels.
        width: u32,
        /// Preview height in pixels.
        height: u32,
        /// Byte length of the following PNG payload.
        byte_len: u32,
    },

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
    /// Number of entries currently held in clipboard history.
    #[serde(default)]
    pub clip_history_len: usize,
    /// Whether the clipboard picker UI is currently active.
    #[serde(default)]
    pub clip_picker_active: bool,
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
#[path = "ipc_test.rs"]
mod tests;
