//! Child process spawning abstractions for interactive overlay and clipboard picker UIs.

use anyhow::{Context, Result};
use std::process::Stdio;
use tokio::process::{Child, Command};
use wayloop_core::{CaptureAction, CaptureMode};

/// Abstraction for spawning the short-lived interactive overlay child process.
pub trait OverlaySpawner: Send + Sync + std::fmt::Debug {
    /// Spawns an overlay process forwarding only explicit CLI overrides so `__overlay` reads fresh config defaults.
    fn spawn_overlay(
        &self,
        mode: Option<CaptureMode>,
        action: Option<CaptureAction>,
        show_toolbar: Option<bool>,
    ) -> Result<Child>;

    /// Spawns the short-lived interactive clipboard history picker (`wayloop __clip`).
    fn spawn_clip_picker(&self) -> Result<Child> {
        anyhow::bail!("Clipboard picker spawner is not configured")
    }
}

/// Default spawner invoking the current `wayloop` binary with hidden `__overlay` subcommand.
#[derive(Debug, Default)]
pub struct SelfExeOverlaySpawner;

impl OverlaySpawner for SelfExeOverlaySpawner {
    fn spawn_overlay(
        &self,
        mode: Option<CaptureMode>,
        action: Option<CaptureAction>,
        show_toolbar: Option<bool>,
    ) -> Result<Child> {
        let exe = std::env::current_exe()
            .context("Failed to resolve current executable path for overlay spawn")?;

        let mut cmd = Command::new(exe);
        cmd.arg("__overlay");

        if let Some(mode) = mode {
            let mode_arg = match mode {
                CaptureMode::Rect => "rect",
                CaptureMode::Lasso => "lasso",
                CaptureMode::Smart => "smart",
                CaptureMode::Cutout => "cutout",
                CaptureMode::Ellipse => "ellipse",
                CaptureMode::Rounded => "rounded",
                CaptureMode::Full => "full",
            };
            cmd.arg("--mode").arg(mode_arg);
        }

        if let Some(action) = action {
            let action_arg = match action {
                CaptureAction::Copy => "copy",
                CaptureAction::Save => "save",
                CaptureAction::Both => "both",
                CaptureAction::Ocr => "ocr",
                CaptureAction::Lens => "lens",
                CaptureAction::Ai => "ai",
            };
            cmd.arg("--action").arg(action_arg);
        }

        if show_toolbar == Some(false) {
            cmd.arg("--no-toolbar");
        }
        cmd.stdin(Stdio::null());

        cmd.spawn()
            .context("Failed to spawn 'wayloop __overlay' child process")
    }

    fn spawn_clip_picker(&self) -> Result<Child> {
        let exe = std::env::current_exe()
            .context("Failed to resolve current executable path for clip picker spawn")?;

        let mut cmd = Command::new(exe);
        cmd.arg("__clip").stdin(Stdio::null());
        cmd.spawn()
            .context("Failed to spawn 'wayloop __clip' child process")
    }
}
