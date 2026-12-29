//! Isolated execution of screenshot crop actions (copy, save, both, visual search).

use super::{DaemonState, read_config_meta};
use crate::notify::Notifier;
use std::sync::Arc;
#[cfg(feature = "google-lens")]
use std::sync::atomic::Ordering;
use tokio::sync::OwnedSemaphorePermit;
#[cfg(feature = "google-lens")]
use tracing::debug;
use tracing::{error, info, warn};
#[cfg(feature = "google-lens")]
use wayloop_core::Messages;
use wayloop_core::{CaptureAction, Config, get_messages, save_image_atomically};
#[cfg(feature = "google-lens")]
use wayloop_providers::{AllowlistHint, ProviderError, VisualSearchProvider};

/// Executes a submitted crop action inside an isolated `tokio::spawn` task.
pub(super) async fn execute_crop_action(
    state: Arc<DaemonState>,
    action: CaptureAction,
    png_bytes: Vec<u8>,
    crop_permit: Option<OwnedSemaphorePermit>,
) {
    let _crop_permit = crop_permit;
    let cfg = if state.reload_config_from_disk {
        let _reload_guard = state.config_reload_lock.lock().await;
        let target_path = state
            .config_path
            .clone()
            .or_else(Config::default_config_path);
        let current_meta = target_path.as_deref().and_then(read_config_meta);
        if current_meta == state.last_config_meta() {
            state.current_config()
        } else {
            let history = Arc::clone(&state.clipboard.history());
            let path_for_load = target_path.clone();
            match tokio::task::spawn_blocking(move || match path_for_load {
                Some(path) => Config::load_from_path_or_default(&path),
                None => Config::load(),
            })
            .await
            {
                Ok(Ok(fresh)) => {
                    history.update_config(fresh.clipboard.clone());
                    state.set_config(fresh.clone());
                    state.set_last_config_meta(current_meta);
                    fresh
                }
                Ok(Err(err)) => {
                    error!(
                        path = ?target_path,
                        error = %err,
                        "Failed to reload configuration; retaining last-known-good config"
                    );
                    if current_meta.is_some() {
                        state.set_last_config_meta(current_meta);
                    }
                    state.current_config()
                }
                Err(err) => {
                    warn!(error = %err, "Failed to reload config in blocking worker; retaining cached config");
                    state.current_config()
                }
            }
        }
    } else {
        state.current_config()
    };
    let lang = cfg.general.resolved_language();
    let save_dir = cfg.storage.resolved_save_dir();
    let filename_format = cfg.storage.filename_format;
    let notifier =
        Notifier::with_shared_connection(cfg.notifications, lang, state.dbus_conn.clone());
    let messages = get_messages(lang);

    match action {
        CaptureAction::Copy => {
            let clipboard = Arc::clone(&state.clipboard);
            let copy_res = tokio::task::spawn_blocking(move || clipboard.copy_png(png_bytes)).await;
            match copy_res {
                Ok(Ok(())) => {
                    info!("{}", messages.crop_copied_log);
                    notifier.notify_copied().await;
                }
                Ok(Err(err)) => {
                    error!(error = %err, "{}", messages.notify_clipboard_failed);
                    notifier
                        .notify_error(messages.notify_clipboard_failed)
                        .await;
                }
                Err(join_err) => {
                    error!(error = %join_err, "{}", messages.notify_internal_task_error);
                    notifier
                        .notify_error(messages.notify_internal_task_error)
                        .await;
                }
            }
        }
        CaptureAction::Save => {
            let save_result = tokio::task::spawn_blocking(move || {
                save_image_atomically(&save_dir, &filename_format, &png_bytes)
            })
            .await;

            match save_result {
                Ok(Ok(saved_path)) => {
                    info!(path = ?saved_path, "{}", messages.capture_saved);
                    notifier.notify_saved(&saved_path).await;
                }
                Ok(Err(err)) => {
                    error!(error = %err, "{}", messages.notify_save_failed);
                    notifier.notify_error(messages.notify_save_failed).await;
                }
                Err(join_err) => {
                    error!(error = %join_err, "{}", messages.notify_internal_task_error);
                    notifier
                        .notify_error(messages.notify_internal_task_error)
                        .await;
                }
            }
        }
        CaptureAction::Both => {
            let clipboard = Arc::clone(&state.clipboard);
            let both_res = tokio::task::spawn_blocking(move || {
                // Save by slice first so the owned Vec<u8> moves directly into copy_png without cloning.
                let save_res = save_image_atomically(&save_dir, &filename_format, &png_bytes);
                let copy_res = clipboard.copy_png(png_bytes);
                (save_res, copy_res)
            })
            .await;

            match both_res {
                Ok((Ok(saved_path), Ok(()))) => {
                    info!(path = ?saved_path, "{}", messages.capture_saved);
                    info!("{}", messages.crop_copied_log);
                    notifier.notify_both(&saved_path).await;
                }
                Ok((Ok(saved_path), Err(copy_err))) => {
                    info!(path = ?saved_path, "{}", messages.capture_saved);
                    error!(error = %copy_err, "{}", messages.notify_clipboard_failed);
                    notifier.notify_saved(&saved_path).await;
                    notifier
                        .notify_error(messages.notify_clipboard_failed)
                        .await;
                }
                Ok((Err(save_err), Ok(()))) => {
                    error!(error = %save_err, "{}", messages.notify_save_failed);
                    info!("{}", messages.crop_copied_log);
                    notifier.notify_copied().await;
                    notifier.notify_error(messages.notify_save_failed).await;
                }
                Ok((Err(save_err), Err(copy_err))) => {
                    error!(error = %save_err, "{}", messages.notify_save_failed);
                    error!(error = %copy_err, "{}", messages.notify_clipboard_failed);
                    let detail = format!(
                        "{}; {}",
                        messages.notify_save_failed, messages.notify_clipboard_failed
                    );
                    notifier.notify_error(&detail).await;
                }
                Err(join_err) => {
                    error!(error = %join_err, "{}", messages.notify_internal_task_error);
                    notifier
                        .notify_error(messages.notify_internal_task_error)
                        .await;
                }
            }
        }
        CaptureAction::Lens => {
            #[cfg(feature = "google-lens")]
            {
                let mut shutdown_rx = state.shutdown_tx.subscribe();
                if state.shutting_down.load(Ordering::Acquire) {
                    debug!("Skipping visual search launch because daemon is shutting down");
                    return;
                }

                let lens_cfg = cfg.providers.google_lens;
                let offline_only = cfg.security.offline_only;
                let target_url =
                    match VisualSearchProvider::validate_request(&lens_cfg, offline_only, lang) {
                        Ok(url) => url,
                        Err(err) => {
                            let detail = format_provider_error(&err, messages);
                            error!(error = %err, "{detail}");
                            notifier.notify_error(&detail).await;
                            return;
                        }
                    };

                let prep_cfg = lens_cfg.clone();
                let prepared = match tokio::task::spawn_blocking(move || {
                    VisualSearchProvider::prepare_image(&png_bytes, &prep_cfg)
                })
                .await
                {
                    Ok(Ok(img)) => img,
                    Ok(Err(err)) => {
                        let detail = format_provider_error(&err, messages);
                        error!(error = %err, "{detail}");
                        notifier.notify_error(&detail).await;
                        return;
                    }
                    Err(join_err) => {
                        error!(error = %join_err, "{}", messages.notify_internal_task_error);
                        notifier
                            .notify_error(messages.notify_internal_task_error)
                            .await;
                        return;
                    }
                };

                // Release the shared crop slot before waiting on the browser so slow launches
                // cannot block normal copy/save/both captures.
                drop(_crop_permit);

                if state.shutting_down.load(Ordering::Acquire) || shutdown_rx.try_recv().is_ok() {
                    debug!("Visual search session cancelled before launch during daemon shutdown");
                    return;
                }

                let Ok(_lens_permit) = Arc::clone(&state.lens_semaphore).try_acquire_owned() else {
                    warn!("{}", messages.daemon_busy);
                    notifier.notify_error(messages.daemon_busy).await;
                    return;
                };

                match VisualSearchProvider::launch_prepared(
                    prepared,
                    target_url,
                    &lens_cfg,
                    lang,
                    Arc::clone(&state.browser_launcher),
                    shutdown_rx,
                )
                .await
                {
                    Ok(()) => {
                        info!("{}", messages.lens_opened);
                    }
                    Err(ProviderError::ShutdownCancelled) => {
                        debug!("Visual search session cancelled during daemon shutdown");
                    }
                    Err(err) => {
                        let detail = format_provider_error(&err, messages);
                        error!(error = %err, "{detail}");
                        notifier.notify_error(&detail).await;
                    }
                }
            }
            #[cfg(not(feature = "google-lens"))]
            {
                warn!(action = ?action, "{}", messages.notify_action_unsupported);
                notifier
                    .notify_error(messages.notify_action_unsupported)
                    .await;
            }
        }
        CaptureAction::Ocr | CaptureAction::Ai => {
            warn!(action = ?action, "{}", messages.notify_action_unsupported);
            notifier
                .notify_error(messages.notify_action_unsupported)
                .await;
        }
    }
}

/// Formats a `ProviderError` into a localized EN/RU user-facing message with allowlist hints.
#[cfg(feature = "google-lens")]
pub(crate) fn format_provider_error(err: &ProviderError, messages: &Messages) -> String {
    match err {
        ProviderError::OfflineModeEnabled => messages.lens_offline_blocked.to_string(),
        ProviderError::DisallowedTargetUrl { reason, hint, .. } => match hint {
            Some(AllowlistHint::BareHostnameRequired {
                offending_entry,
                expected_host,
            }) => format!(
                "{}. {} ({}: \"{offending_entry}\", {}: \"{expected_host}\")",
                messages.lens_disallowed_domain,
                messages.lens_hint_bare_host,
                messages.lens_hint_found,
                messages.lens_hint_expected
            ),
            Some(AllowlistHint::MissingWwwPrefix { expected_host }) => format!(
                "{}. {} ({}: \"{expected_host}\")",
                messages.lens_disallowed_domain,
                messages.lens_hint_missing_www,
                messages.lens_hint_expected
            ),
            Some(AllowlistHint::AddExactHost { expected_host }) => format!(
                "{}. {}: \"{expected_host}\"",
                messages.lens_disallowed_domain, messages.lens_hint_add_host
            ),
            None => format!("{}: {reason}", messages.lens_disallowed_domain),
        },
        ProviderError::InvalidImage(detail) | ProviderError::ImageEncode(detail) => {
            format!("{}: {detail}", messages.lens_image_failed)
        }
        ProviderError::BrowserLaunchFailed {
            command,
            exit_code,
            reason,
        } => {
            if let Some(code) = exit_code {
                format!(
                    "{}: {command} ({} {code})",
                    messages.lens_browser_failed, messages.lens_exit_code
                )
            } else {
                format!("{}: {command} ({reason})", messages.lens_browser_failed)
            }
        }
        ProviderError::Timeout { timeout_secs } => {
            format!(
                "{} ({timeout_secs}{})",
                messages.lens_timeout, messages.lens_seconds_short
            )
        }
        ProviderError::ClientReportedFailure(_) => messages.lens_client_failed.to_string(),
        ProviderError::TokenGeneration(detail) | ProviderError::BindFailed(detail) => {
            format!("{}: {detail}", messages.notify_internal_task_error)
        }
        ProviderError::ServerIo(detail) => {
            format!("{}: {detail}", messages.lens_browser_failed)
        }
        ProviderError::ShutdownCancelled => messages.daemon_stopped.to_string(),
    }
}

#[cfg(test)]
#[path = "actions_test.rs"]
mod tests;
