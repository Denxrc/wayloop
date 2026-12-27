//! Material 3 Expressive clipboard history picker built on `zwlr-layer-shell-v1`.

mod controller;
mod ipc;
mod layout;
mod render;
mod wayland;

pub use controller::{
    ClipFilter, ClipPickerController, filter_entries, format_byte_size, format_relative_time,
};
pub use ipc::{ClipIpcClient, ClipListData, UnixClipIpcClient};
pub use layout::{
    ClipPickerLayout, ClipRowLayout, compute_clip_picker_layout, compute_clip_picker_surface_size,
};
pub use render::{render_clip_picker, render_clip_picker_mut};
pub use wayland::run_clip_picker;

use std::path::PathBuf;
use std::time::Duration;
use wayloop_core::{Config, ResolvedLanguage, default_socket_path};

/// Window during which a second click on Clear confirms deletion.
pub(super) const CLEAR_CONFIRM_WINDOW: Duration = Duration::from_secs(4);
/// Maximum duration to keep playing the closing spring animation before exiting unconditionally.
pub(super) const CLOSE_ANIM_MAX_MS: u64 = 140;
/// Accumulated smooth-scroll threshold per row step.
pub(super) const SCROLL_THRESHOLD: f64 = 15.0;
/// Maximum PNG thumbnail dimension requested from the daemon.
pub(super) const PREVIEW_MAX_DIM: u32 = 128;

/// Launch configuration for the interactive clipboard history picker process.
#[derive(Debug, Clone)]
pub struct ClipPickerOptions {
    /// Loaded user configuration snapshot (theme, language, motion, clipboard settings).
    pub config: Config,
    /// Resolved interface language.
    pub language: ResolvedLanguage,
    /// Path to the daemon IPC Unix domain socket.
    pub socket_path: PathBuf,
}

impl ClipPickerOptions {
    /// Constructs picker options from the loaded configuration and default daemon socket path.
    pub fn from_config(config: &Config, language: ResolvedLanguage) -> Self {
        Self {
            config: config.clone(),
            language,
            socket_path: default_socket_path(),
        }
    }
}

#[cfg(test)]
#[path = "clip_ui_test.rs"]
mod tests;
