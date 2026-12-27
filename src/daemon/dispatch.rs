//! IPC client accept loop, request dispatch, and framed response helpers.

use super::actions::execute_crop_action;
use super::socket::check_peer_credentials;
use super::{BINARY_READ_TIMEOUT, CLIENT_IO_TIMEOUT, DaemonState};
use crate::overlay_mgr::OverlayCancelOutcome;
use anyhow::{Context, Result};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tracing::{debug, error, info, warn};
use wayloop_clipboard::ClipboardError;
use wayloop_core::{
    CaptureAction, Config, DaemonStatus, FRAME_HEADER_LEN, IpcMessage, IpcResponse, Messages,
    decode_ipc_payload, encode_ipc_frame, get_messages, is_valid_png_header,
};

/// Loop accepting incoming client connections on the Unix domain socket.
pub(super) async fn accept_loop(listener: UnixListener, state: Arc<DaemonState>) {
    loop {
        let Ok(conn_permit) = Arc::clone(&state.ipc_semaphore).acquire_owned().await else {
            break;
        };

        match listener.accept().await {
            Ok((stream, _)) => {
                let conn_state = Arc::clone(&state);
                tokio::spawn(async move {
                    let _permit = conn_permit;
                    if let Err(err) = handle_client(stream, conn_state).await {
                        warn!(error = %err, "Error processing IPC client connection");
                    }
                });
            }
            Err(err) => {
                drop(conn_permit);
                error!(error = %err, "Error accepting connection on daemon Unix socket");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// Handles a single IPC client connection with SO_PEERCRED authentication.
async fn handle_client(mut stream: UnixStream, state: Arc<DaemonState>) -> Result<()> {
    // 1. Verify caller UID via SO_PEERCRED syscall (rustix)
    check_peer_credentials(&stream)?;

    // 2. Read 4-byte frame length header with timeout
    let mut header = [0u8; FRAME_HEADER_LEN];
    tokio::time::timeout(CLIENT_IO_TIMEOUT, stream.read_exact(&mut header))
        .await
        .context("Client IPC request timed out")?
        .context("Failed to read IPC frame header")?;

    let cfg = state.current_config();
    let max_payload_bytes = cfg.security.effective_max_ipc_payload_bytes();
    let grace_ms = cfg.security.overlay_kill_grace_ms;
    let (notifier, messages) = state.notifier_and_messages();

    let payload_len = u32::from_be_bytes(header);
    if payload_len > max_payload_bytes {
        let localized = format!(
            "{} ({} > {})",
            messages.ipc_frame_too_large, payload_len, max_payload_bytes
        );
        send_response(
            &mut stream,
            &IpcResponse::Error {
                message: localized.clone(),
            },
        )
        .await?;
        anyhow::bail!(localized);
    }

    // 3. Read JSON frame body
    let mut payload = vec![0u8; payload_len as usize];
    tokio::time::timeout(CLIENT_IO_TIMEOUT, stream.read_exact(&mut payload))
        .await
        .context("Timeout reading IPC message body")?
        .context("Failed to read IPC message body")?;

    let message: IpcMessage =
        decode_ipc_payload(&payload).context("Failed to decode IPC message")?;

    debug!(message = ?message, "Received IPC message");

    // 4. Dispatch request and build response (+ optional binary tail for ClipPreview)
    let (response, binary_tail, should_shutdown) = match message {
        IpcMessage::StatusRequest => {
            let overlay_active = state.overlay_mgr.refresh_active().await;
            let clip_picker_active = state.clip_mgr.refresh_active().await;
            let status = DaemonStatus {
                pid: std::process::id(),
                overlay_active,
                has_clipboard_data: state.clipboard.has_clipboard_data(),
                uptime_secs: state.start_time.elapsed().as_secs(),
                clip_history_len: state.clipboard.history().len(),
                clip_picker_active,
            };
            (IpcResponse::StatusInfo(status), None, false)
        }
        IpcMessage::StopRequest => {
            info!("{}", messages.daemon_ipc_shutdown);
            (
                IpcResponse::Ok {
                    state: "daemon_stopping".to_string(),
                },
                None,
                true,
            )
        }
        IpcMessage::TriggerCapture {
            mode,
            action,
            show_toolbar,
        } => {
            debug!(
                mode = ?mode,
                action = ?action,
                show_toolbar = ?show_toolbar,
                "Processing capture trigger request"
            );
            match state.overlay_mgr.cancel_active(grace_ms).await {
                OverlayCancelOutcome::CancelledGracefully | OverlayCancelOutcome::ForceKilled => {
                    info!("{}", messages.overlay_cancelled);
                    (
                        IpcResponse::Ok {
                            state: "overlay_cancelled".to_string(),
                        },
                        None,
                        false,
                    )
                }
                OverlayCancelOutcome::AlreadyExited | OverlayCancelOutcome::NotActive => {
                    // Ensure clipboard picker is closed before mapping an exclusive overlay surface.
                    let _ = state.clip_mgr.cancel_active(grace_ms).await;
                    match state
                        .overlay_spawner
                        .spawn_overlay(mode, action, show_toolbar)
                    {
                        Ok(child) => {
                            if state.overlay_mgr.register_child(child).await {
                                info!(
                                    mode = ?mode,
                                    action = ?action,
                                    show_toolbar = ?show_toolbar,
                                    "{}",
                                    messages.overlay_started
                                );
                                (
                                    IpcResponse::Ok {
                                        state: "overlay_started".to_string(),
                                    },
                                    None,
                                    false,
                                )
                            } else {
                                info!("{}", messages.overlay_cancelled);
                                (
                                    IpcResponse::Ok {
                                        state: "overlay_cancelled".to_string(),
                                    },
                                    None,
                                    false,
                                )
                            }
                        }
                        Err(err) => {
                            error!(error = %err, "{}", messages.overlay_spawn_failed);
                            notifier.notify_error(messages.overlay_spawn_failed).await;
                            (
                                IpcResponse::Error {
                                    message: messages.overlay_spawn_failed.to_string(),
                                },
                                None,
                                false,
                            )
                        }
                    }
                }
            }
        }
        IpcMessage::SubmitCrop {
            action,
            width,
            height,
            byte_len,
        } => {
            let (resp, shutdown) = handle_submit_crop(
                &mut stream,
                &state,
                max_payload_bytes,
                messages,
                action,
                width,
                height,
                byte_len,
            )
            .await?;
            (resp, None, shutdown)
        }
        IpcMessage::OpenClipboardPicker => match state.clip_mgr.cancel_active(grace_ms).await {
            OverlayCancelOutcome::CancelledGracefully | OverlayCancelOutcome::ForceKilled => {
                info!("{}", messages.clip_picker_cancelled);
                (
                    IpcResponse::Ok {
                        state: "clip_picker_cancelled".to_string(),
                    },
                    None,
                    false,
                )
            }
            OverlayCancelOutcome::AlreadyExited | OverlayCancelOutcome::NotActive => {
                let _ = state.overlay_mgr.cancel_active(grace_ms).await;
                match state.overlay_spawner.spawn_clip_picker() {
                    Ok(child) => {
                        if state.clip_mgr.register_child(child).await {
                            info!("{}", messages.clip_picker_started);
                            (
                                IpcResponse::Ok {
                                    state: "clip_picker_started".to_string(),
                                },
                                None,
                                false,
                            )
                        } else {
                            info!("{}", messages.clip_picker_cancelled);
                            (
                                IpcResponse::Ok {
                                    state: "clip_picker_cancelled".to_string(),
                                },
                                None,
                                false,
                            )
                        }
                    }
                    Err(err) => {
                        error!(error = %err, "{}", messages.clip_picker_spawn_failed);
                        notifier
                            .notify_error(messages.clip_picker_spawn_failed)
                            .await;
                        (
                            IpcResponse::Error {
                                message: messages.clip_picker_spawn_failed.to_string(),
                            },
                            None,
                            false,
                        )
                    }
                }
            }
        },
        IpcMessage::ClipList { limit } => {
            let snap = state.clipboard.history().list(limit);
            (
                IpcResponse::ClipList {
                    entries: snap.entries,
                    total_bytes: snap.total_bytes,
                    max_memory_bytes: snap.max_memory_bytes,
                    persist: snap.persist,
                    enabled: snap.enabled,
                },
                None,
                false,
            )
        }
        IpcMessage::ClipGetPreview { id, max_dim } => {
            let history = state.clipboard.history();
            let res =
                tokio::task::spawn_blocking(move || history.get_preview_png(id, max_dim)).await;
            match res {
                Ok(Ok((width, height, bytes))) => match u32::try_from(bytes.len()) {
                    Ok(byte_len) if byte_len > 0 && byte_len <= max_payload_bytes => (
                        IpcResponse::ClipPreview {
                            id,
                            width,
                            height,
                            byte_len,
                        },
                        Some(bytes),
                        false,
                    ),
                    _ => (
                        IpcResponse::Error {
                            message: messages.ipc_payload_too_large_prefix.to_string(),
                        },
                        None,
                        false,
                    ),
                },
                Ok(Err(ClipboardError::EntryNotFound(_))) => (
                    IpcResponse::Error {
                        message: messages.clip_not_found.to_string(),
                    },
                    None,
                    false,
                ),
                Ok(Err(err)) => (
                    IpcResponse::Error {
                        message: err.to_string(),
                    },
                    None,
                    false,
                ),
                Err(err) => (
                    IpcResponse::Error {
                        message: format!("{}: {}", messages.notify_internal_task_error, err),
                    },
                    None,
                    false,
                ),
            }
        }
        IpcMessage::ClipSelect { id } => {
            let clipboard = Arc::clone(&state.clipboard);
            let res = tokio::task::spawn_blocking(move || clipboard.select_from_history(id)).await;
            match res {
                Ok(Ok(())) => (
                    IpcResponse::Ok {
                        state: "clip_selected".to_string(),
                    },
                    None,
                    false,
                ),
                Ok(Err(ClipboardError::EntryNotFound(_))) => (
                    IpcResponse::Error {
                        message: messages.clip_not_found.to_string(),
                    },
                    None,
                    false,
                ),
                Ok(Err(err)) => (
                    IpcResponse::Error {
                        message: err.to_string(),
                    },
                    None,
                    false,
                ),
                Err(err) => (
                    IpcResponse::Error {
                        message: format!("{}: {}", messages.notify_internal_task_error, err),
                    },
                    None,
                    false,
                ),
            }
        }
        IpcMessage::ClipDelete { id } => {
            let history = Arc::clone(&state.clipboard.history());
            match tokio::task::spawn_blocking(move || history.delete(id)).await {
                Ok(true) => (
                    IpcResponse::Ok {
                        state: "clip_deleted".to_string(),
                    },
                    None,
                    false,
                ),
                Ok(false) => (
                    IpcResponse::Error {
                        message: messages.clip_not_found.to_string(),
                    },
                    None,
                    false,
                ),
                Err(err) => (
                    IpcResponse::Error {
                        message: format!("{}: {}", messages.notify_internal_task_error, err),
                    },
                    None,
                    false,
                ),
            }
        }
        IpcMessage::ClipSetPin { id, pinned } => {
            let history = Arc::clone(&state.clipboard.history());
            match tokio::task::spawn_blocking(move || history.set_pin(id, pinned)).await {
                Ok(true) => {
                    let state_str = if pinned {
                        "clip_pinned"
                    } else {
                        "clip_unpinned"
                    };
                    (
                        IpcResponse::Ok {
                            state: state_str.to_string(),
                        },
                        None,
                        false,
                    )
                }
                Ok(false) => (
                    IpcResponse::Error {
                        message: messages.clip_not_found.to_string(),
                    },
                    None,
                    false,
                ),
                Err(err) => (
                    IpcResponse::Error {
                        message: format!("{}: {}", messages.notify_internal_task_error, err),
                    },
                    None,
                    false,
                ),
            }
        }
        IpcMessage::ClipClear { include_pinned } => {
            let clipboard = Arc::clone(&state.clipboard);
            match tokio::task::spawn_blocking(move || {
                let removed = clipboard.history().clear(include_pinned);
                let clear_err = if include_pinned {
                    clipboard.clear_clipboard().err()
                } else {
                    None
                };
                (removed, clear_err)
            })
            .await
            {
                Ok((removed, clear_err)) => {
                    debug!(removed, include_pinned, "Cleared clipboard history");
                    if let Some(err) = clear_err {
                        warn!(error = %err, "Failed clearing active Wayland selection during clip clear");
                    }
                    (
                        IpcResponse::Ok {
                            state: "clip_cleared".to_string(),
                        },
                        None,
                        false,
                    )
                }
                Err(err) => {
                    warn!(error = %err, "Clipboard clear worker failed");
                    (
                        IpcResponse::Error {
                            message: format!("{}: {}", messages.notify_internal_task_error, err),
                        },
                        None,
                        false,
                    )
                }
            }
        }
        IpcMessage::ReloadConfig => {
            let _reload_guard = state.config_reload_lock.lock().await;
            let config_path = state.config_path.clone();
            let reload_from_disk = state.reload_config_from_disk;
            let fallback_cfg = if config_path.is_none() && !reload_from_disk {
                Some(state.current_config())
            } else {
                None
            };
            let meta_path = config_path.clone().or_else(Config::default_config_path);
            let history = Arc::clone(&state.clipboard.history());

            match tokio::task::spawn_blocking(move || -> wayloop_core::CoreResult<Config> {
                let fresh = if let Some(path) = config_path {
                    if path.exists() {
                        Config::load_from_path(&path)?
                    } else {
                        Config::default()
                    }
                } else if reload_from_disk {
                    Config::load()?
                } else {
                    fallback_cfg.unwrap_or_default()
                };
                history.update_config(fresh.clipboard.clone());
                Ok(fresh)
            })
            .await
            {
                Ok(Ok(fresh)) => {
                    let next_lang = fresh.general.resolved_language();
                    state.set_config(fresh);
                    state.set_last_config_meta(
                        meta_path.as_deref().and_then(super::read_config_meta),
                    );
                    info!("{}", get_messages(next_lang).config_reloaded);
                    (
                        IpcResponse::Ok {
                            state: "config_reloaded".to_string(),
                        },
                        None,
                        false,
                    )
                }
                Ok(Err(err)) => {
                    error!(error = %err, "{}", messages.config_load_error);
                    (
                        IpcResponse::Error {
                            message: format!("{}: {}", messages.config_load_error, err),
                        },
                        None,
                        false,
                    )
                }
                Err(err) => {
                    error!(error = %err, "{}", messages.notify_internal_task_error);
                    (
                        IpcResponse::Error {
                            message: format!("{}: {}", messages.notify_internal_task_error, err),
                        },
                        None,
                        false,
                    )
                }
            }
        }
    };

    // 5. Send encoded response (+ optional PNG preview tail) back to client
    send_response(&mut stream, &response).await?;
    if let Some(tail) = binary_tail {
        tokio::time::timeout(BINARY_READ_TIMEOUT, stream.write_all(&tail))
            .await
            .context("Timeout writing ClipPreview PNG payload")?
            .context("Failed to write ClipPreview PNG payload")?;
    }

    if should_shutdown {
        let _ = stream.shutdown().await;
        state.shutting_down.store(true, Ordering::Release);
        let _ = state.shutdown_tx.send(());
    }

    Ok(())
}

/// Validates SubmitCrop metadata pre-allocation, reads raw PNG bytes, and spawns isolated worker.
#[allow(clippy::too_many_arguments)]
async fn handle_submit_crop(
    stream: &mut UnixStream,
    state: &Arc<DaemonState>,
    max_payload_bytes: u32,
    messages: &'static Messages,
    action: CaptureAction,
    width: u32,
    height: u32,
    byte_len: u32,
) -> Result<(IpcResponse, bool)> {
    // Validate limits strictly BEFORE allocating any buffer for PNG bytes.
    if byte_len > max_payload_bytes {
        return Ok((
            IpcResponse::Error {
                message: format!(
                    "{} ({} > {})",
                    messages.ipc_payload_too_large_prefix, byte_len, max_payload_bytes
                ),
            },
            false,
        ));
    }

    if byte_len == 0 || width == 0 || height == 0 {
        return Ok((
            IpcResponse::Error {
                message: messages.crop_invalid_payload.to_string(),
            },
            false,
        ));
    }

    let Ok(crop_permit) = Arc::clone(&state.crop_semaphore).try_acquire_owned() else {
        return Ok((
            IpcResponse::Error {
                message: messages.daemon_busy.to_string(),
            },
            false,
        ));
    };

    let mut png_bytes = vec![0u8; byte_len as usize];
    tokio::time::timeout(BINARY_READ_TIMEOUT, stream.read_exact(&mut png_bytes))
        .await
        .context("Timeout reading binary PNG crop payload")?
        .context("Failed to read binary PNG crop payload")?;

    if !is_valid_png_header(&png_bytes) {
        return Ok((
            IpcResponse::Error {
                message: messages.crop_invalid_payload.to_string(),
            },
            false,
        ));
    }

    info!(
        action = ?action,
        width,
        height,
        byte_len,
        "{}",
        messages.crop_accepted_dispatch
    );

    let worker_state = Arc::clone(state);
    tokio::spawn(async move {
        execute_crop_action(worker_state, action, png_bytes, Some(crop_permit)).await;
    });

    Ok((
        IpcResponse::Ok {
            state: "crop_received".to_string(),
        },
        false,
    ))
}

async fn send_response(stream: &mut UnixStream, response: &IpcResponse) -> Result<()> {
    let resp_frame = encode_ipc_frame(response).context("Failed to encode IPC response")?;
    tokio::time::timeout(CLIENT_IO_TIMEOUT, stream.write_all(&resp_frame))
        .await
        .context("Timeout writing response to client socket")?
        .context("Failed to write response to client socket")?;
    Ok(())
}
