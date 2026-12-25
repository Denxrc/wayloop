//! Entry point of the monolithic Wayloop binary.

#![forbid(unsafe_code)]

#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

pub mod client;
pub mod daemon;
pub mod notify;
pub mod overlay_mgr;

use anyhow::Result;
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use tracing::{error, info, warn};
use wayloop_capture::{CaptureBackend, CaptureError, WlrScreencopyBackend};
use wayloop_core::{
    CaptureAction as CoreAction, CaptureMode as CoreMode, ClipEntryKind, Config, ConfigInitOutcome,
    IpcMessage, IpcResponse, RU_ROOT_HELP_TEMPLATE, RU_SUBCOMMAND_HELP_TEMPLATE, ResolvedLanguage,
    default_socket_path, get_messages, save_image_atomically, write_default_config,
};
use wayloop_overlay::{
    ClipPickerOptions, OverlayError, OverlayOptions, OverlayOutcome, run_clip_picker, run_overlay,
};

/// Monolithic visual search, screenshot and clipboard utility for Wayland.
#[derive(Debug, Parser)]
#[command(name = "wayloop", version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

/// CLI subcommands for Wayloop.
#[derive(Debug, Subcommand)]
enum Commands {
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
    /// Screen selection mode (rect, lasso, full)
    #[arg(short, long, value_enum)]
    pub mode: Option<CliCaptureMode>,

    /// Target action on cropped area (copy, save, lens, ai)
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

/// Builds a validated `SubmitCrop` IPC message checking payload bounds before transmission.
pub fn build_submit_crop_message(
    action: CoreAction,
    width: u32,
    height: u32,
    png_len: usize,
    max_payload_bytes: u32,
    messages: &wayloop_core::Messages,
) -> Result<IpcMessage> {
    if width == 0 || height == 0 || png_len == 0 {
        anyhow::bail!("{}", messages.cli_invalid_crop_dims);
    }

    let byte_len = u32::try_from(png_len).map_err(|_| {
        anyhow::anyhow!(
            "{} ({} > u32::MAX)",
            messages.cli_payload_exceeds_limit,
            png_len
        )
    })?;

    if byte_len > max_payload_bytes {
        anyhow::bail!(
            "{} ({} > {})",
            messages.cli_payload_exceeds_limit,
            byte_len,
            max_payload_bytes
        );
    }

    Ok(IpcMessage::SubmitCrop {
        action,
        width,
        height,
        byte_len,
    })
}

/// Captures the full primary screen via `zwlr-screencopy-v1` and encodes it to PNG.
fn capture_full_png(messages: &wayloop_core::Messages) -> Result<(u32, u32, Vec<u8>)> {
    let backend = WlrScreencopyBackend::new();
    let frame = match backend.capture_screen() {
        Ok(frame) => frame,
        Err(CaptureError::Connection(err)) => {
            error!(error = %err, "{}", messages.capture_no_compositor);
            anyhow::bail!("{}: {}", messages.capture_no_compositor, err);
        }
        Err(err) => return Err(err.into()),
    };
    let width = frame.width;
    let height = frame.height;
    let png_bytes = frame.to_png()?;
    Ok((width, height, png_bytes))
}

/// Runs the short-lived multi-monitor overlay process directly on the main thread (no Tokio).
fn run_overlay_command(
    config: &Config,
    args: CaptureArgs,
    resolved_lang: ResolvedLanguage,
    messages: &wayloop_core::Messages,
) -> Result<()> {
    let mode = args
        .mode
        .map(Into::into)
        .unwrap_or(config.general.default_mode);
    let action = args
        .action
        .map(Into::into)
        .unwrap_or(config.general.default_action);
    let show_toolbar = if args.no_toolbar {
        false
    } else {
        config.general.show_toolbar
    };

    // Capture all outputs BEFORE mapping layer-shell surfaces so the overlay never captures itself.
    let backend = WlrScreencopyBackend::new();
    let captured_outputs = match backend.capture_all_outputs() {
        Ok(outputs) => outputs,
        Err(CaptureError::Connection(err)) => {
            error!(error = %err, "{}", messages.capture_no_compositor);
            anyhow::bail!("{}: {}", messages.capture_no_compositor, err);
        }
        Err(CaptureError::NoOutputsFound) => {
            error!("{}", messages.overlay_no_outputs);
            anyhow::bail!("{}", messages.overlay_no_outputs);
        }
        Err(err) => return Err(err.into()),
    };

    let options = OverlayOptions {
        mode,
        action,
        show_toolbar,
        dim_opacity: config.selection.dim_opacity,
        inhibit_shortcuts: config.security.inhibit_shortcuts,
        min_selection_px: config.selection.min_selection_px,
        lasso_padding: config.selection.lasso_padding,
        stroke_width: config.selection.stroke_width,
        corner_radius: config.theme.corner_radius,
        accent_color: config.theme.accent.clone(),
        language: resolved_lang,
        toolbar: config.toolbar.clone(),
        theme: config.theme.clone(),
        wheel_mode: config.general.wheel_mode,
        idle_timeout_secs: config.security.overlay_idle_timeout_secs,
        base_config: config.clone(),
    };

    match run_overlay(options, captured_outputs) {
        Ok(OverlayOutcome::Cancelled) => {
            info!("{}", messages.overlay_cancelled);
            Ok(())
        }
        Ok(OverlayOutcome::Captured { action, frame }) => {
            let png_bytes = frame.to_png()?;
            let max_payload = config.security.effective_max_ipc_payload_bytes();
            let sock_path = default_socket_path();
            let msg = build_submit_crop_message(
                action,
                frame.width,
                frame.height,
                png_bytes.len(),
                max_payload,
                messages,
            )?;

            match client::send_ipc_crop_sync(&sock_path, &msg, &png_bytes, max_payload) {
                Ok(IpcResponse::Ok { state }) => {
                    info!(state = %state, "{}", messages.capture_accepted);
                    Ok(())
                }
                Ok(IpcResponse::Error { message }) => {
                    error!(error = %message, "{}", messages.capture_error);
                    anyhow::bail!("{}: {}", messages.capture_error, message);
                }
                Ok(other) => {
                    warn!(response = ?other, "{}", messages.unexpected_response);
                    anyhow::bail!("{}", messages.unexpected_response);
                }
                Err(err) => {
                    error!(
                        error = %err,
                        socket = ?sock_path,
                        "{}",
                        messages.daemon_socket_unreachable
                    );
                    anyhow::bail!("{}", messages.daemon_socket_unreachable);
                }
            }
        }
        Err(OverlayError::NoOutputs) => {
            error!("{}", messages.overlay_no_outputs);
            anyhow::bail!("{}", messages.overlay_no_outputs);
        }
        Err(err) => Err(err.into()),
    }
}

/// Handles synchronous `wayloop config init|path` actions (works even if config.toml is malformed).
fn run_config_command(
    args: ConfigArgs,
    lang: ResolvedLanguage,
    messages: &wayloop_core::Messages,
) -> Result<()> {
    let Some(path) = Config::default_config_path() else {
        error!("{}", messages.config_path_unavailable);
        anyhow::bail!("{}", messages.config_path_unavailable);
    };

    match args.action {
        ConfigCommands::Path => {
            use std::io::Write;
            let mut stdout = std::io::stdout().lock();
            writeln!(stdout, "{}", path.display())?;
            Ok(())
        }
        ConfigCommands::Init { force } => match write_default_config(&path, lang, force)? {
            ConfigInitOutcome::Created(created) => {
                info!(path = ?created, "{}", messages.config_created);
                Ok(())
            }
            ConfigInitOutcome::Overwritten(overwritten) => {
                info!(path = ?overwritten, "{}", messages.config_overwritten);
                Ok(())
            }
            ConfigInitOutcome::AlreadyExists(existing) => {
                info!(path = ?existing, "{}", messages.config_already_exists);
                Ok(())
            }
        },
    }
}

/// Parses `RUST_LOG` directives without pulling in a regex engine (`env-filter`),
/// falling back to `INFO` when unset or malformed.
pub fn parse_log_targets(spec: Option<&str>) -> tracing_subscriber::filter::Targets {
    spec.and_then(|raw| raw.trim().parse().ok())
        .unwrap_or_else(|| {
            tracing_subscriber::filter::Targets::new().with_default(tracing::Level::INFO)
        })
}

fn main() -> Result<()> {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    let log_env = std::env::var("RUST_LOG").ok();
    tracing_subscriber::registry()
        .with(parse_log_targets(log_env.as_deref()))
        .with(tracing_subscriber::fmt::layer())
        .init();

    // Load leniently so `wayloop config path` and `wayloop config init --force` can recover broken files.
    let config_res = Config::load();
    let resolved_lang = config_res
        .as_ref()
        .map(|cfg| cfg.general.resolved_language())
        .unwrap_or_else(|_| Config::default().general.resolved_language());
    let messages = get_messages(resolved_lang);

    let cmd = build_cli_command(resolved_lang);
    let matches = cmd.get_matches();
    let cli = Cli::from_arg_matches(&matches)?;

    if let Commands::Config(args) = cli.command {
        return run_config_command(args, resolved_lang, messages);
    }

    let config = match config_res {
        Ok(cfg) => cfg,
        Err(err) => {
            error!(error = %err, "{}", messages.config_load_error);
            return Err(err.into());
        }
    };

    if let Commands::Overlay(args) = cli.command {
        return run_overlay_command(&config, args, resolved_lang, messages);
    }

    if let Commands::ClipPicker = cli.command {
        let opts = ClipPickerOptions::from_config(&config, resolved_lang);
        return match run_clip_picker(opts) {
            Ok(()) => {
                info!("{}", messages.clip_picker_cancelled);
                Ok(())
            }
            Err(err) => {
                error!(error = %err, "{}", messages.clip_picker_spawn_failed);
                Err(err.into())
            }
        };
    }

    let rt = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(4)
        .thread_keep_alive(std::time::Duration::from_secs(5))
        .enable_all()
        .build()?;
    rt.block_on(run_async_command(
        cli.command,
        config,
        resolved_lang,
        messages,
    ))
}

async fn run_async_command(
    command: Commands,
    config: Config,
    resolved_lang: ResolvedLanguage,
    messages: &'static wayloop_core::Messages,
) -> Result<()> {
    let max_payload = config.security.effective_max_ipc_payload_bytes();
    let sock_path = default_socket_path();

    match command {
        Commands::Daemon => {
            daemon::run_daemon().await?;
        }
        Commands::Config(_) | Commands::Overlay(_) | Commands::ClipPicker => {
            anyhow::bail!("Synchronous subcommand must run outside Tokio runtime");
        }
        Commands::Clip(args) => {
            run_clip_command(args, &sock_path, max_payload, messages).await?;
        }
        Commands::Capture(args) => {
            // Direct full-screen capture with atomic save (standalone, no daemon required)
            if args.mode == Some(CliCaptureMode::Full)
                && args.action == Some(CliCaptureAction::Save)
            {
                info!("{}", messages.direct_capture_in_progress);
                let save_dir = config.storage.resolved_save_dir();
                let filename_format = config.storage.filename_format.clone();
                let capture_msgs = messages;
                let saved_path =
                    tokio::task::spawn_blocking(move || -> Result<std::path::PathBuf> {
                        let (_width, _height, png_bytes) = capture_full_png(capture_msgs)?;
                        let path = save_image_atomically(&save_dir, &filename_format, &png_bytes)?;
                        Ok(path)
                    })
                    .await??;

                info!(path = ?saved_path, "{}", messages.capture_saved);
                let notifier = notify::Notifier::new(config.notifications.clone(), resolved_lang);
                notifier.notify_saved(&saved_path).await;
                return Ok(());
            }

            // Full-screen capture routed to daemon clipboard, disk save, or visual search via SubmitCrop IPC
            if args.mode == Some(CliCaptureMode::Full)
                && let Some(
                    action @ (CliCaptureAction::Copy
                    | CliCaptureAction::Both
                    | CliCaptureAction::Lens),
                ) = args.action
            {
                let capture_msgs = messages;
                let (width, height, png_bytes) =
                    tokio::task::spawn_blocking(move || capture_full_png(capture_msgs)).await??;
                let msg = build_submit_crop_message(
                    CoreAction::from(action),
                    width,
                    height,
                    png_bytes.len(),
                    max_payload,
                    messages,
                )?;

                match client::send_ipc_crop(&sock_path, &msg, &png_bytes, max_payload).await {
                    Ok(IpcResponse::Ok { state }) => {
                        info!(state = %state, "{}", messages.capture_accepted);
                        return Ok(());
                    }
                    Ok(IpcResponse::Error { message }) => {
                        error!(error = %message, "{}", messages.capture_error);
                        anyhow::bail!("{}: {}", messages.capture_error, message);
                    }
                    Ok(other) => {
                        warn!(response = ?other, "{}", messages.unexpected_response);
                        anyhow::bail!("{}", messages.unexpected_response);
                    }
                    Err(err) => {
                        error!(
                            error = %err,
                            socket = ?sock_path,
                            "{}",
                            messages.daemon_socket_unreachable
                        );
                        anyhow::bail!("{}", messages.daemon_socket_unreachable);
                    }
                }
            }

            let msg = IpcMessage::TriggerCapture {
                mode: args.mode.map(Into::into),
                action: args.action.map(Into::into),
                show_toolbar: if args.no_toolbar { Some(false) } else { None },
            };

            match client::send_ipc_request(&sock_path, &msg, max_payload).await {
                Ok(IpcResponse::Ok { state }) => {
                    info!(state = %state, "{}", messages.capture_accepted);
                }
                Ok(IpcResponse::Error { message }) => {
                    error!(error = %message, "{}", messages.capture_error);
                    anyhow::bail!("{}: {}", messages.capture_error, message);
                }
                Ok(other) => {
                    warn!(response = ?other, "{}", messages.unexpected_response);
                    anyhow::bail!("{}", messages.unexpected_response);
                }
                Err(err) => {
                    warn!(
                        error = %err,
                        socket = ?sock_path,
                        "{}",
                        messages.daemon_socket_unreachable
                    );
                    anyhow::bail!("{}", messages.daemon_socket_unreachable);
                }
            }
        }
        Commands::Status => {
            match client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_payload)
                .await
            {
                Ok(IpcResponse::StatusInfo(status)) => {
                    info!(
                        pid = status.pid,
                        uptime_secs = status.uptime_secs,
                        overlay_active = status.overlay_active,
                        has_clipboard = status.has_clipboard_data,
                        clip_history = status.clip_history_len,
                        clip_picker_active = status.clip_picker_active,
                        "{}",
                        messages.daemon_active
                    );
                }
                Ok(other) => {
                    warn!(response = ?other, "{}", messages.unexpected_response);
                    anyhow::bail!("{}", messages.unexpected_response);
                }
                Err(_) => {
                    info!(
                        socket = ?sock_path,
                        "{}",
                        messages.daemon_not_running
                    );
                    anyhow::bail!("{}", messages.daemon_not_running);
                }
            }
        }
        Commands::Stop => {
            match client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_payload).await
            {
                Ok(IpcResponse::Ok { state }) => {
                    info!(state = %state, "{}", messages.daemon_stopping);
                }
                Ok(IpcResponse::Error { message }) => {
                    error!(error = %message, "{}", messages.daemon_stop_error);
                    anyhow::bail!("{}: {}", messages.daemon_stop_error, message);
                }
                Ok(other) => {
                    warn!(response = ?other, "{}", messages.unexpected_response);
                    anyhow::bail!("{}", messages.unexpected_response);
                }
                Err(err) => {
                    warn!(
                        error = %err,
                        "{}",
                        messages.daemon_unreachable
                    );
                    anyhow::bail!("{}", messages.daemon_unreachable);
                }
            }
        }
    }

    Ok(())
}

async fn run_clip_command(
    args: ClipArgs,
    sock_path: &std::path::Path,
    max_payload: u32,
    messages: &'static wayloop_core::Messages,
) -> Result<()> {
    let action = args.action.unwrap_or(ClipCommands::Open);
    match action {
        ClipCommands::Open => {
            send_clip_ok(
                sock_path,
                &IpcMessage::OpenClipboardPicker,
                max_payload,
                messages,
                |state| {
                    if state == "clip_picker_cancelled" {
                        messages.clip_picker_cancelled
                    } else {
                        messages.clip_picker_started
                    }
                },
            )
            .await
        }
        ClipCommands::List { limit, json } => {
            let resp = client::send_ipc_request(
                sock_path,
                &IpcMessage::ClipList { limit },
                max_payload,
            )
            .await
            .map_err(|err| {
                warn!(error = %err, socket = ?sock_path, "{}", messages.daemon_socket_unreachable);
                anyhow::anyhow!("{}", messages.daemon_socket_unreachable)
            })?;
            match resp {
                IpcResponse::ClipList { entries, .. } => {
                    use std::io::Write;
                    if json {
                        let out = serde_json::to_string_pretty(&entries)?;
                        let mut stdout = std::io::stdout().lock();
                        writeln!(stdout, "{out}")?;
                    } else if entries.is_empty() {
                        info!("{}", messages.clip_empty);
                    } else {
                        let mut stdout = std::io::stdout().lock();
                        for entry in entries {
                            let pin = if entry.pinned { "[PIN] " } else { "" };
                            let kind = match (entry.kind, entry.width, entry.height) {
                                (ClipEntryKind::Text, _, _) => "TEXT".to_string(),
                                (ClipEntryKind::Image, Some(w), Some(h)) => {
                                    format!("IMG {w}x{h}")
                                }
                                (ClipEntryKind::Image, _, _) => "IMG".to_string(),
                            };
                            writeln!(
                                stdout,
                                "{}\t{}{}\t{}B\t{}",
                                entry.id, pin, kind, entry.byte_len, entry.preview
                            )?;
                        }
                    }
                    Ok(())
                }
                IpcResponse::Error { message } => anyhow::bail!("{message}"),
                other => {
                    warn!(response = ?other, "{}", messages.unexpected_response);
                    anyhow::bail!("{}", messages.unexpected_response);
                }
            }
        }
        ClipCommands::Select { id } => {
            send_clip_ok(
                sock_path,
                &IpcMessage::ClipSelect { id },
                max_payload,
                messages,
                |_| messages.clip_selected,
            )
            .await
        }
        ClipCommands::Delete { id } => {
            send_clip_ok(
                sock_path,
                &IpcMessage::ClipDelete { id },
                max_payload,
                messages,
                |_| messages.clip_deleted,
            )
            .await
        }
        ClipCommands::Pin { id } => {
            send_clip_ok(
                sock_path,
                &IpcMessage::ClipSetPin { id, pinned: true },
                max_payload,
                messages,
                |_| messages.clip_pinned,
            )
            .await
        }
        ClipCommands::Unpin { id } => {
            send_clip_ok(
                sock_path,
                &IpcMessage::ClipSetPin { id, pinned: false },
                max_payload,
                messages,
                |_| messages.clip_unpinned,
            )
            .await
        }
        ClipCommands::Clear { all } => {
            send_clip_ok(
                sock_path,
                &IpcMessage::ClipClear {
                    include_pinned: all,
                },
                max_payload,
                messages,
                |_| messages.clip_cleared,
            )
            .await
        }
    }
}

async fn send_clip_ok<F>(
    sock_path: &std::path::Path,
    msg: &IpcMessage,
    max_payload: u32,
    messages: &'static wayloop_core::Messages,
    ok_label: F,
) -> Result<()>
where
    F: FnOnce(&str) -> &'static str,
{
    match client::send_ipc_request(sock_path, msg, max_payload).await {
        Ok(IpcResponse::Ok { state }) => {
            info!(state = %state, "{}", ok_label(&state));
            Ok(())
        }
        Ok(IpcResponse::Error { message }) => {
            error!(error = %message, "{}", message);
            anyhow::bail!("{message}");
        }
        Ok(other) => {
            warn!(response = ?other, "{}", messages.unexpected_response);
            anyhow::bail!("{}", messages.unexpected_response);
        }
        Err(err) => {
            warn!(error = %err, socket = ?sock_path, "{}", messages.daemon_socket_unreachable);
            anyhow::bail!("{}", messages.daemon_socket_unreachable);
        }
    }
}

#[cfg(test)]
#[path = "main_test.rs"]
mod tests;
