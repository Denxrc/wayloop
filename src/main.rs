//! Entry point of the monolithic Wayloop binary.

#![forbid(unsafe_code)]

pub mod client;
pub mod daemon;
pub mod notify;
pub mod overlay_mgr;

use anyhow::Result;
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use tracing::{error, info, warn};
use wayloop_capture::{CaptureBackend, CaptureError, WlrScreencopyBackend};
use wayloop_core::{
    CaptureAction as CoreAction, CaptureMode as CoreMode, Config, ConfigInitOutcome, IpcMessage,
    IpcResponse, RU_ROOT_HELP_TEMPLATE, RU_SUBCOMMAND_HELP_TEMPLATE, ResolvedLanguage,
    default_socket_path, get_messages, save_image_atomically, write_default_config,
};
use wayloop_overlay::{OverlayError, OverlayOptions, OverlayOutcome, run_overlay};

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
    /// Internal short-lived multi-monitor selection overlay process
    #[command(name = "__overlay", hide = true)]
    Overlay(CaptureArgs),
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
    /// Search with Google Lens
    Lens,
    /// Analyze with Vision LLM
    Ai,
}

impl From<CliCaptureAction> for CoreAction {
    fn from(action: CliCaptureAction) -> Self {
        match action {
            CliCaptureAction::Copy => CoreAction::Copy,
            CliCaptureAction::Save => CoreAction::Save,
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
        scroll_switches_action: config.general.scroll_switches_action,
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

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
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

    let rt = tokio::runtime::Builder::new_multi_thread()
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
        Commands::Config(_) | Commands::Overlay(_) => {
            anyhow::bail!("Synchronous subcommand must run outside Tokio runtime");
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

            // Full-screen capture routed to daemon clipboard via binary SubmitCrop IPC
            if args.mode == Some(CliCaptureMode::Full)
                && args.action == Some(CliCaptureAction::Copy)
            {
                let capture_msgs = messages;
                let (width, height, png_bytes) =
                    tokio::task::spawn_blocking(move || capture_full_png(capture_msgs)).await??;
                let msg = build_submit_crop_message(
                    CoreAction::Copy,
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

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_cli_english_help() {
        let mut cmd = build_cli_command(ResolvedLanguage::En);
        let help_output = cmd.render_help().to_string();
        // Verify English strings are present and Russian strings are absent
        assert!(help_output.contains("Monolithic visual search"));
        assert!(help_output.contains("Run background daemon"));
        assert!(help_output.contains("Usage:"));
        assert!(help_output.contains("Commands:"));
        assert!(!help_output.contains("Запуск фонового демона"));
    }

    #[test]
    fn test_cli_russian_help() {
        let mut cmd = build_cli_command(ResolvedLanguage::Ru);
        let help_output = cmd.render_help().to_string();
        assert!(help_output.contains("Монолитная утилита визуального поиска"));
    }

    #[test]
    fn test_cli_russian_capture_subcommand_help() {
        let mut cmd = build_cli_command(ResolvedLanguage::Ru);
        let capture_sub = cmd
            .find_subcommand_mut("capture")
            .expect("capture subcommand exists");
        let help_output = capture_sub.render_help().to_string();
        assert!(help_output.contains("Вызов захвата экрана и оверлея"));
        assert!(help_output.contains("Использование:"));
        assert!(help_output.contains("Опции:"));
        assert!(help_output.contains("Режим выделения области"));
        assert!(!help_output.contains("Possible values"));
        assert!(!help_output.contains("Rectangular selection"));
        assert!(!help_output.contains("Target action"));
    }

    #[test]
    fn test_build_submit_crop_message_valid() {
        let en = get_messages(ResolvedLanguage::En);
        let msg =
            build_submit_crop_message(CoreAction::Copy, 1920, 1080, 4096, 50 * 1024 * 1024, en)
                .expect("Valid crop message must succeed");
        assert_eq!(
            msg,
            IpcMessage::SubmitCrop {
                action: CoreAction::Copy,
                width: 1920,
                height: 1080,
                byte_len: 4096,
            }
        );
    }

    #[test]
    fn test_build_submit_crop_message_rejects_oversized() {
        let ru = get_messages(ResolvedLanguage::Ru);
        let err = build_submit_crop_message(CoreAction::Copy, 1920, 1080, 2048, 1024, ru)
            .expect_err("Oversized payload must fail");
        assert!(err.to_string().contains(ru.cli_payload_exceeds_limit));

        let zero_err = build_submit_crop_message(CoreAction::Copy, 1920, 1080, 0, 1024, ru)
            .expect_err("Zero payload must fail");
        assert!(zero_err.to_string().contains(ru.cli_invalid_crop_dims));
    }

    #[test]
    fn test_hidden_overlay_subcommand_omitted_from_help_and_parses() {
        let mut en_cmd = build_cli_command(ResolvedLanguage::En);
        assert!(!en_cmd.render_help().to_string().contains("__overlay"));

        let mut ru_cmd = build_cli_command(ResolvedLanguage::Ru);
        assert!(!ru_cmd.render_help().to_string().contains("__overlay"));

        let matches = build_cli_command(ResolvedLanguage::En)
            .try_get_matches_from([
                "wayloop",
                "__overlay",
                "--mode",
                "lasso",
                "--action",
                "copy",
                "--no-toolbar",
            ])
            .expect("__overlay args must parse");
        let parsed = Cli::from_arg_matches(&matches).expect("Cli conversion succeeds");
        match parsed.command {
            Commands::Overlay(args) => {
                assert_eq!(args.mode, Some(CliCaptureMode::Lasso));
                assert_eq!(args.action, Some(CliCaptureAction::Copy));
                assert!(args.no_toolbar);
            }
            other => panic!("Expected Commands::Overlay, got {:?}", other),
        }
    }

    #[test]
    fn test_config_subcommand_help_and_parsing() {
        let mut en_cmd = build_cli_command(ResolvedLanguage::En);
        let en_cfg = en_cmd
            .find_subcommand_mut("config")
            .expect("config subcommand exists");
        let en_help = en_cfg.render_help().to_string();
        assert!(en_help.contains("Manage Wayloop configuration file"));
        assert!(en_help.contains("init"));
        assert!(en_help.contains("path"));

        let mut ru_cmd = build_cli_command(ResolvedLanguage::Ru);
        let ru_cfg = ru_cmd
            .find_subcommand_mut("config")
            .expect("config subcommand exists");
        let ru_help = ru_cfg.render_help().to_string();
        assert!(ru_help.contains("Управление файлом конфигурации Wayloop"));
        assert!(ru_help.contains("Команды:"));
        assert!(ru_help.contains("Создать config.toml по умолчанию"));
        assert!(ru_help.contains("Показать путь к файлу конфигурации"));
        assert!(!ru_help.contains("Create default"));
        assert!(!ru_help.contains("Print configuration"));

        let init_matches = build_cli_command(ResolvedLanguage::En)
            .try_get_matches_from(["wayloop", "config", "init", "--force"])
            .expect("config init --force parses");
        match Cli::from_arg_matches(&init_matches).expect("Cli conversion") {
            Cli {
                command:
                    Commands::Config(ConfigArgs {
                        action: ConfigCommands::Init { force },
                    }),
            } => assert!(force),
            other => panic!("Unexpected command: {:?}", other),
        }

        let path_matches = build_cli_command(ResolvedLanguage::En)
            .try_get_matches_from(["wayloop", "config", "path"])
            .expect("config path parses");
        assert!(matches!(
            Cli::from_arg_matches(&path_matches).expect("Cli conversion"),
            Cli {
                command: Commands::Config(ConfigArgs {
                    action: ConfigCommands::Path,
                }),
            }
        ));
    }

    #[test]
    fn test_extended_capture_modes_parse() {
        for (raw, expected) in [
            ("smart", CliCaptureMode::Smart),
            ("cutout", CliCaptureMode::Cutout),
            ("ellipse", CliCaptureMode::Ellipse),
            ("rounded", CliCaptureMode::Rounded),
        ] {
            let matches = build_cli_command(ResolvedLanguage::En)
                .try_get_matches_from(["wayloop", "capture", "--mode", raw, "--action", "copy"])
                .expect("mode must parse");
            match Cli::from_arg_matches(&matches).expect("Cli conversion") {
                Cli {
                    command: Commands::Capture(args),
                } => assert_eq!(args.mode, Some(expected)),
                other => panic!("Unexpected command: {:?}", other),
            }
        }
    }
}
