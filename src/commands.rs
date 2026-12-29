//! Synchronous and asynchronous CLI command handlers for Wayloop.

use crate::cli::{
    CaptureArgs, CliCaptureAction, CliCaptureMode, ClipArgs, ClipCommands, Commands, ConfigArgs,
    ConfigCommands,
};
use crate::client;
use crate::daemon;
use crate::notify;
use anyhow::Result;
use tracing::{error, info, warn};
use wayloop_capture::{CaptureBackend, CaptureError, WlrScreencopyBackend};
use wayloop_core::{
    CaptureAction as CoreAction, ClipEntryKind, Config, ConfigInitOutcome, IpcMessage, IpcResponse,
    ResolvedLanguage, default_socket_path, save_image_atomically, write_default_config,
};
use wayloop_overlay::{OverlayError, OverlayOptions, OverlayOutcome, run_overlay};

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
fn capture_full_png(
    messages: &wayloop_core::Messages,
    fast_png: bool,
) -> Result<(u32, u32, Vec<u8>)> {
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
    let png_bytes = if fast_png {
        frame.to_png_fast()?
    } else {
        frame.to_png()?
    };
    Ok((width, height, png_bytes))
}

/// Runs the short-lived multi-monitor overlay process directly on the main thread (no Tokio).
pub(crate) fn run_overlay_command(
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
            let png_bytes = match action {
                CoreAction::Lens | CoreAction::Copy | CoreAction::Ocr => frame.to_png_fast()?,
                CoreAction::Save | CoreAction::Both | CoreAction::Ai => frame.to_png()?,
            };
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
pub(crate) fn run_config_command(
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

pub(crate) async fn run_async_command(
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
        Commands::Config(_)
        | Commands::Overlay(_)
        | Commands::ClipPicker
        | Commands::OcrWorker(_) => {
            anyhow::bail!("Synchronous subcommand must run outside Tokio runtime");
        }
        Commands::Ocr(args) => {
            tokio::task::spawn_blocking(move || {
                crate::ocr_cli::run_ocr_command(args, &config, messages)
            })
            .await??;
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
                        let (_width, _height, png_bytes) = capture_full_png(capture_msgs, false)?;
                        let path = save_image_atomically(&save_dir, &filename_format, &png_bytes)?;
                        Ok(path)
                    })
                    .await??;

                info!(path = ?saved_path, "{}", messages.capture_saved);
                let notifier = notify::Notifier::new(config.notifications.clone(), resolved_lang);
                notifier.notify_saved(&saved_path).await;
                return Ok(());
            }

            // Full-screen capture routed to daemon clipboard, disk save, visual search, or OCR via SubmitCrop IPC
            if args.mode == Some(CliCaptureMode::Full)
                && let Some(
                    action @ (CliCaptureAction::Copy
                    | CliCaptureAction::Both
                    | CliCaptureAction::Lens
                    | CliCaptureAction::Ocr),
                ) = args.action
            {
                let capture_msgs = messages;
                let fast_png = matches!(
                    action,
                    CliCaptureAction::Copy | CliCaptureAction::Lens | CliCaptureAction::Ocr
                );
                let (width, height, png_bytes) =
                    tokio::task::spawn_blocking(move || capture_full_png(capture_msgs, fast_png))
                        .await??;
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
