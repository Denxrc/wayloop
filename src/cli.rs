//! Command-line argument definitions and localized clap builder for Wayloop.

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;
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
    /// Manage local PP-OCRv5 OCR models
    Ocr(OcrArgs),
    /// Internal short-lived multi-monitor selection overlay process
    #[command(name = "__overlay", hide = true)]
    Overlay(CaptureArgs),
    /// Internal short-lived clipboard history picker process
    #[command(name = "__clip", hide = true)]
    ClipPicker,
    /// Internal short-lived local OCR inference worker process
    #[command(name = "__ocr", hide = true)]
    OcrWorker(OcrWorkerArgs),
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

/// Arguments for `wayloop ocr`.
#[derive(Debug, Args)]
pub struct OcrArgs {
    /// Local OCR model management action
    #[command(subcommand)]
    pub action: OcrCommands,
}

/// Actions supported by `wayloop ocr`.
#[derive(Debug, Subcommand)]
pub enum OcrCommands {
    /// Download and verify local PP-OCRv5 OCR models
    Download {
        /// Optional HTTPS mirror base URL overriding Hugging Face
        #[arg(long)]
        mirror: Option<String>,
    },
    /// Install PP-OCRv5 OCR model files from a local directory
    Install {
        /// Source directory containing det/ and rec/ model files
        #[arg(long)]
        from_dir: PathBuf,
        /// Skip SHA-256 checksum verification for custom models
        #[arg(long, default_value_t = false)]
        skip_verify: bool,
    },
    /// Check local PP-OCRv5 model files and directory
    Status {
        /// Verify SHA-256 checksums of all installed model files
        #[arg(long, default_value_t = false)]
        verify: bool,
    },
    /// Print resolved local PP-OCRv5 models directory path
    Path,
    /// Remove manifest-listed local PP-OCRv5 model files
    Remove,
}

/// Arguments for internal `wayloop __ocr` worker process.
#[derive(Debug, Args)]
pub struct OcrWorkerArgs {
    /// Override PP-OCRv5 models directory path
    #[arg(long)]
    pub models_dir: Option<PathBuf>,
    /// Override detector maximum side length (320..=4096)
    #[arg(long)]
    pub max_side_len: Option<u32>,
    /// Override minimum line confidence threshold (0.0..=1.0)
    #[arg(long)]
    pub min_confidence: Option<f32>,
    /// Override mixed-script homoglyph normalization
    #[arg(long)]
    pub fix_homoglyphs: Option<bool>,
    /// Override maximum accepted PNG input size in bytes
    #[arg(long)]
    pub max_input_bytes: Option<usize>,
}

/// Arguments for capture command.
#[derive(Debug, Args)]
pub struct CaptureArgs {
    /// Screen selection mode (rect, lasso, smart, cutout, ellipse, rounded, full)
    #[arg(short, long, value_enum)]
    pub mode: Option<CliCaptureMode>,

    /// Target action on cropped area (copy, save, both, ocr, lens, ai)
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
    /// Recognize text locally (PP-OCRv5)
    Ocr,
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
            CliCaptureAction::Ocr => CoreAction::Ocr,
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
            })
            .mut_subcommand("ocr", |sub| {
                localize_sub(sub, messages.cmd_ocr)
                    .help_template(RU_ROOT_HELP_TEMPLATE)
                    .disable_help_subcommand(true)
                    .mut_subcommand("download", |s| {
                        localize_sub(s, messages.cmd_ocr_download)
                            .mut_arg("mirror", |a| a.help(messages.arg_ocr_mirror))
                    })
                    .mut_subcommand("install", |s| {
                        localize_sub(s, messages.cmd_ocr_install)
                            .mut_arg("from_dir", |a| a.help(messages.arg_ocr_from_dir))
                            .mut_arg("skip_verify", |a| a.help(messages.arg_ocr_skip_verify))
                    })
                    .mut_subcommand("status", |s| {
                        localize_sub(s, messages.cmd_ocr_status)
                            .mut_arg("verify", |a| a.help(messages.arg_ocr_verify))
                    })
                    .mut_subcommand("path", |s| localize_sub(s, messages.cmd_ocr_path))
                    .mut_subcommand("remove", |s| localize_sub(s, messages.cmd_ocr_remove))
            });
    }
    cmd
}
