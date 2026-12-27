//! Synchronous Unix-socket IPC client for the clipboard history picker.

use std::path::PathBuf;
use std::time::Duration;
use wayloop_core::{
    ClipEntryMeta, IpcMessage, IpcResponse,
    ipc::{exchange_ipc_sync, fetch_clip_preview_sync},
};

/// IPC timeout for short-lived clipboard picker requests.
pub(super) const CLIP_IPC_TIMEOUT: Duration = Duration::from_secs(2);

/// Snapshot of clipboard history listing returned by the daemon IPC layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipListData {
    /// Ordered history entries (newest first).
    pub entries: Vec<ClipEntryMeta>,
    /// Total bytes occupied by stored payloads.
    pub total_bytes: usize,
    /// Configured total memory budget in bytes.
    pub max_memory_bytes: usize,
    /// Whether disk persistence is enabled.
    pub persist: bool,
    /// Whether background clipboard history collection is enabled.
    pub enabled: bool,
}

/// Abstraction over daemon clipboard IPC calls so controller logic can be unit-tested.
pub trait ClipIpcClient: std::fmt::Debug {
    /// Fetches metadata for all clipboard history entries.
    fn list_entries(&self) -> Result<ClipListData, String>;
    /// Fetches downscaled PNG thumbnail bytes for image entry `id`.
    fn fetch_preview(&self, id: u64, max_dim: u32) -> Result<Vec<u8>, String>;
    /// Restores entry `id` to the active Wayland clipboard.
    fn select_entry(&self, id: u64) -> Result<(), String>;
    /// Deletes entry `id` from clipboard history.
    fn delete_entry(&self, id: u64) -> Result<(), String>;
    /// Updates the pinned state of entry `id`.
    fn set_pin(&self, id: u64, pinned: bool) -> Result<(), String>;
    /// Clears clipboard history entries (`include_pinned` also clears pinned + active selection).
    fn clear_entries(&self, include_pinned: bool) -> Result<(), String>;
    /// Tells the daemon to reload `config.toml` from disk.
    fn reload_config(&self) -> Result<(), String>;
}

/// Synchronous Unix-socket implementation of [`ClipIpcClient`].
#[derive(Debug, Clone)]
pub struct UnixClipIpcClient {
    sock_path: PathBuf,
    max_payload_bytes: u32,
}

impl UnixClipIpcClient {
    /// Creates a new Unix socket IPC client targeting `sock_path`.
    pub fn new(sock_path: PathBuf, max_payload_bytes: u32) -> Self {
        Self {
            sock_path,
            max_payload_bytes,
        }
    }

    fn expect_ok(&self, msg: &IpcMessage) -> Result<(), String> {
        let (resp, _) = exchange_ipc_sync(
            &self.sock_path,
            msg,
            None,
            self.max_payload_bytes,
            false,
            CLIP_IPC_TIMEOUT,
            CLIP_IPC_TIMEOUT,
        )
        .map_err(|err| err.to_string())?;
        match resp {
            IpcResponse::Ok { .. } => Ok(()),
            IpcResponse::Error { message } => Err(message),
            other => Err(format!("unexpected IPC response: {other:?}")),
        }
    }
}

impl ClipIpcClient for UnixClipIpcClient {
    fn list_entries(&self) -> Result<ClipListData, String> {
        let (resp, _) = exchange_ipc_sync(
            &self.sock_path,
            &IpcMessage::ClipList { limit: None },
            None,
            self.max_payload_bytes,
            false,
            CLIP_IPC_TIMEOUT,
            CLIP_IPC_TIMEOUT,
        )
        .map_err(|err| err.to_string())?;
        match resp {
            IpcResponse::ClipList {
                entries,
                total_bytes,
                max_memory_bytes,
                persist,
                enabled,
            } => Ok(ClipListData {
                entries,
                total_bytes,
                max_memory_bytes,
                persist,
                enabled,
            }),
            IpcResponse::Error { message } => Err(message),
            other => Err(format!("unexpected IPC response: {other:?}")),
        }
    }

    fn fetch_preview(&self, id: u64, max_dim: u32) -> Result<Vec<u8>, String> {
        let (_w, _h, png) = fetch_clip_preview_sync(
            &self.sock_path,
            id,
            max_dim,
            self.max_payload_bytes,
            CLIP_IPC_TIMEOUT,
        )
        .map_err(|err| err.to_string())?;
        Ok(png)
    }

    fn select_entry(&self, id: u64) -> Result<(), String> {
        self.expect_ok(&IpcMessage::ClipSelect { id })
    }

    fn delete_entry(&self, id: u64) -> Result<(), String> {
        self.expect_ok(&IpcMessage::ClipDelete { id })
    }

    fn set_pin(&self, id: u64, pinned: bool) -> Result<(), String> {
        self.expect_ok(&IpcMessage::ClipSetPin { id, pinned })
    }

    fn clear_entries(&self, include_pinned: bool) -> Result<(), String> {
        self.expect_ok(&IpcMessage::ClipClear { include_pinned })
    }

    fn reload_config(&self) -> Result<(), String> {
        self.expect_ok(&IpcMessage::ReloadConfig)
    }
}
