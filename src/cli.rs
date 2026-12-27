//! Command-line argument definitions and localized clap builder for Wayloop.

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use wayloop_core::{
    CaptureAction as CoreAction, CaptureMode as CoreMode, RU_ROOT_HELP_TEMPLATE,
    RU_SUBCOMMAND_HELP_TEMPLATE, ResolvedLanguage, get_messages,
};

/// Monolithic visual search, screenshot and clipboard utility for Wayland.
#[derive(Debug, Parser)]
#[command(name = "wayloop", version, about, long_about = None)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Commands,
}

/// CLI subcommands for Wayloop.
#[derive(Debug, Subcommand)]
pub(crate) enum Commands {
    /// Run background daemon
    Daemon,
    /// Trigger screen capture and overlay
    Capture(CaptureArgs),
    /// Check background daemon status
    Status,
    /// Stop background daemon
    Stop,
    /// Manage Wayloop configuration file
    Config(ConfigArgs),
    /// Manage clipboard history and open picker
    Clip(ClipArgs),
    /// Internal short-lived multi-monitor selection overlay process
    #[command(name = "__overlay", hide = true)]
    Overlay(CaptureArgs),
    /// Internal short-lived clipboard history picker process
    #[command(name = "__clip", hide = true)]
    ClipPicker,
}

/// Arguments for `wayloop clip`.
#[derive(Debug, Args)]
pub struct ClipArgs {
    /// Clipboard history action (defaults to `open` when omitted)
    #[command(subcommand)]
    pub action: Option<ClipCommands>,
}

/// Actions supported by `wayloop clip`.
#[derive(Debug, Subcommand)]
pub enum ClipCommands {
    /// Open or toggle interactive clipboard history picker
    Open,
    /// List clipboard history entries
    List {
        /// Maximum number of entries to display
        #[arg(short, long)]
        limit: Option<usize>,
        /// Output entries as JSON
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Restore a history entry to the Wayland clipboard
    Select {
        /// Numeric clipboard entry ID
        id: u64,
    },
    /// Delete an entry from clipboard history
    Delete {
        /// Numeric clipboard entry ID
        id: u64,
    },
    /// Pin a clipboard history entry
    Pin {
        /// Numeric clipboard entry ID
        id: u64,
    },
    /// Unpin a clipboard history entry
    Unpin {
        /// Numeric clipboard entry ID
        id: u64,
    },
    /// Clear clipboard history
    Clear {
        /// Also delete pinned entries and clear active clipboard
        #[arg(long, default_value_t = false)]
        all: bool,
    },
}

/// Arguments for config subcommand.
#[derive(Debug, Args)]
pub struct ConfigArgs {
    /// Configuration management action
    #[command(subcommand)]
    pub action: ConfigCommands,
}

/// Actions supported by `wayloop config`.
#[derive(Debug, Subcommand)]
pub enum ConfigCommands {
    /// Create default config.toml with comments
    Init {
        /// Overwrite existing config.toml
        #[arg(short, long, default_value_t = false)]
        force: bool,
    },
    /// Print configuration file path
    Path,
}

/// Arguments for capture command.
#[derive(Debug, Args)]
pub struct CaptureArgs {
    /// Screen selection mode (rect, lasso, smart, cutout, ellipse, rounded, full)
    #[arg(short, long, value_enum)]
    pub mode: Option<CliCaptureMode>,

    /// Target action on cropped area (copy, save, both, lens, ai)
    #[arg(short, long, value_enum)]
    pub action: Option<CliCaptureAction>,

    /// Hide top toolbar capsule (instant capture with one gesture)
    #[arg(long, default_value_t = false)]
    pub no_toolbar: bool,
}

/// Selection mode in CLI interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliCaptureMode {
    /// Rectangular selection
    Rect,
    /// Freeform lasso selection (bounding-box crop)
    Lasso,
    /// Smart Circle-to-Search selection with dynamic content snapping
    Smart,
    /// Freeform lasso cutout with transparent background
    Cutout,
    /// Elliptical / circular selection with transparent background
    Ellipse,
    /// Rounded rectangle selection with transparent corners
    Rounded,
    /// Full screen capture
    Full,
}

impl From<CliCaptureMode> for CoreMode {
    fn from(mode: CliCaptureMode) -> Self {
        match mode {
            CliCaptureMode::Rect => CoreMode::Rect,
            CliCaptureMode::Lasso => CoreMode::Lasso,
            CliCaptureMode::Smart => CoreMode::Smart,
            CliCaptureMode::Cutout => CoreMode::Cutout,
            CliCaptureMode::Ellipse => CoreMode::Ellipse,
            CliCaptureMode::Rounded => CoreMode::Rounded,
            CliCaptureMode::Full => CoreMode::Full,
        }
    }
}

/// Target action on cropped area in CLI interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliCaptureAction {
    /// Copy to Wayland clipboard
    Copy,
    /// Save atomically to disk
    Save,
    /// Copy to Wayland clipboard and save atomically to disk
    Both,
    /// Search visually in default browser (Google Lens / Bing)
    Lens,
    /// Analyze with Vision LLM
    Ai,
}

impl From<CliCaptureAction> for CoreAction {
    fn from(action: CliCaptureAction) -> Self {
        match action {
            CliCaptureAction::Copy => CoreAction::Copy,
            CliCaptureAction::Save => CoreAction::Save,
            CliCaptureAction::Both => CoreAction::Both,
            CliCaptureAction::Lens => CoreAction::Lens,
            CliCaptureAction::Ai => CoreAction::Ai,
        }
    }
}

/// Builds and configures the clap CLI command with localization support.
pub fn build_cli_command(lang: ResolvedLanguage) -> clap::Command {
    let mut cmd = Cli::command();
    if lang == ResolvedLanguage::Ru {
        let messages = get_messages(ResolvedLanguage::Ru);
        let localize_sub = |sub: clap::Command, about: &'static str| {
            sub.about(about)
                .help_template(RU_SUBCOMMAND_HELP_TEMPLATE)
                .disable_help_flag(true)
                .disable_version_flag(true)
                .arg(
                    clap::Arg::new("help")
                        .short('h')
                        .long("help")
                        .action(clap::ArgAction::Help)
                        .help(messages.opt_help),
                )
        };

        cmd = cmd
            .about(messages.cli_about)
            .help_template(RU_ROOT_HELP_TEMPLATE)
            .disable_help_subcommand(true)
            .disable_help_flag(true)
            .disable_version_flag(true)
            .arg(
                clap::Arg::new("help")
                    .short('h')
                    .long("help")
                    .action(clap::ArgAction::Help)
                    .help(messages.opt_help),
            )
            .arg(
                clap::Arg::new("version")
                    .short('V')
                    .long("version")
                    .action(clap::ArgAction::Version)
                    .help(messages.opt_version),
            )
            .mut_subcommand("daemon", |sub| localize_sub(sub, messages.cmd_daemon))
            .mut_subcommand("status", |sub| localize_sub(sub, messages.cmd_status))
            .mut_subcommand("stop", |sub| localize_sub(sub, messages.cmd_stop))
            .mut_subcommand("capture", |sub| {
                localize_sub(sub, messages.cmd_capture)
                    .mut_arg("mode", |a| {
                        a.help(messages.arg_mode).hide_possible_values(true)
                    })
                    .mut_arg("action", |a| {
                        a.help(messages.arg_action).hide_possible_values(true)
                    })
                    .mut_arg("no_toolbar", |a| a.help(messages.arg_no_toolbar))
            })
            .mut_subcommand("config", |sub| {
                localize_sub(sub, messages.cmd_config)
                    .help_template(RU_ROOT_HELP_TEMPLATE)
                    .disable_help_subcommand(true)
                    .mut_subcommand("init", |init_sub| {
                        localize_sub(init_sub, messages.cmd_config_init)
                            .mut_arg("force", |a| a.help(messages.arg_config_force))
                    })
                    .mut_subcommand("path", |path_sub| {
                        localize_sub(path_sub, messages.cmd_config_path)
                    })
            })
            .mut_subcommand("clip", |sub| {
                localize_sub(sub, messages.cmd_clip)
                    .help_template(RU_ROOT_HELP_TEMPLATE)
                    .disable_help_subcommand(true)
                    .mut_subcommand("open", |s| localize_sub(s, messages.cmd_clip_open))
                    .mut_subcommand("list", |s| {
                        localize_sub(s, messages.cmd_clip_list)
                            .mut_arg("limit", |a| a.help(messages.arg_clip_limit))
                            .mut_arg("json", |a| a.help(messages.arg_clip_json))
                    })
                    .mut_subcommand("select", |s| {
                        localize_sub(s, messages.cmd_clip_select)
                            .mut_arg("id", |a| a.help(messages.arg_clip_id))
                    })
                    .mut_subcommand("delete", |s| {
                        localize_sub(s, messages.cmd_clip_delete)
                            .mut_arg("id", |a| a.help(messages.arg_clip_id))
                    })
                    .mut_subcommand("pin", |s| {
                        localize_sub(s, messages.cmd_clip_pin)
                            .mut_arg("id", |a| a.help(messages.arg_clip_id))
                    })
                    .mut_subcommand("unpin", |s| {
                        localize_sub(s, messages.cmd_clip_unpin)
                            .mut_arg("id", |a| a.help(messages.arg_clip_id))
                    })
                    .mut_subcommand("clear", |s| {
                        localize_sub(s, messages.cmd_clip_clear)
                            .mut_arg("all", |a| a.help(messages.arg_clip_all))
                    })
            });
    }
    cmd
}
