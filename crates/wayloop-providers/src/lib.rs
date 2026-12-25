//! Visual search providers and ephemeral loopback browser trampoline for Wayloop.

#![forbid(unsafe_code)]

pub mod browser;
pub mod error;
pub mod preprocess;
pub mod security;
pub mod trampoline;

pub use browser::{BoxFuture, BrowserLauncher, LaunchedBrowser, XdgOpenLauncher};
pub use error::{AllowlistHint, ProviderError, ProviderResult};
pub use preprocess::{MAX_DECODED_PIXELS, PreparedImage, prepare_image_for_search};
pub use security::{constant_time_eq, generate_token_hex, validate_target_url};
pub use trampoline::{TrampolineConfig, TrampolineHandle, build_target_url, start_trampoline};

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;
use tracing::debug;
use wayloop_core::{GoogleLensConfig, ResolvedLanguage};

const MIN_TIMEOUT_SECS: u64 = 3;
const MAX_TIMEOUT_SECS: u64 = 120;

/// Orchestrates offline checks, URL validation, RAM image preprocessing,
/// browser spawning, and single-use loopback trampoline lifecycle.
#[derive(Debug, Default)]
pub struct VisualSearchProvider;

impl VisualSearchProvider {
    /// Checks `offline_only`, constructs the target upload URL, and validates it strictly.
    pub fn validate_request(
        cfg: &GoogleLensConfig,
        offline_only: bool,
        lang: ResolvedLanguage,
    ) -> ProviderResult<String> {
        if offline_only {
            return Err(ProviderError::OfflineModeEnabled);
        }

        let unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let candidate = build_target_url(cfg.engine, lang, unix_ms);
        let validated = validate_target_url(&candidate, &cfg.allowed_domains)?;
        Ok(validated.to_string())
    }

    /// Validates, downscales, flattens alpha, and encodes the crop PNG strictly in RAM.
    pub fn prepare_image(
        png_bytes: &[u8],
        cfg: &GoogleLensConfig,
    ) -> ProviderResult<PreparedImage> {
        prepare_image_for_search(png_bytes, cfg)
    }

    /// Starts the loopback trampoline, spawns the browser concurrently, and waits for handoff,
    /// non-zero launcher exit, timeout, or daemon shutdown.
    pub async fn launch_prepared(
        image: PreparedImage,
        target_url: String,
        cfg: &GoogleLensConfig,
        lang: ResolvedLanguage,
        launcher: Arc<dyn BrowserLauncher>,
        mut shutdown_rx: broadcast::Receiver<()>,
    ) -> ProviderResult<()> {
        let token = generate_token_hex()?;
        let mut handle = start_trampoline(TrampolineConfig {
            engine: cfg.engine,
            target_url,
            token,
            lang,
            image,
        })
        .await?;

        let launched = match launcher.spawn_url(handle.url()) {
            Ok(child) => child,
            Err(err) => {
                handle.abort();
                return Err(err);
            }
        };

        let launcher_command = launched.command;
        let mut wait_exit = launched.wait_exit;
        let mut launcher_active = true;
        let timeout_secs = cfg.timeout_secs.clamp(MIN_TIMEOUT_SECS, MAX_TIMEOUT_SECS);
        let timeout_sleep = tokio::time::sleep(Duration::from_secs(timeout_secs));
        tokio::pin!(timeout_sleep);

        let outcome = loop {
            tokio::select! {
                exit_res = &mut wait_exit, if launcher_active => {
                    launcher_active = false;
                    match exit_res {
                        Ok(status) if status.success() => {
                            debug!("Browser launcher exited cleanly; awaiting trampoline handoff");
                        }
                        Ok(status) => {
                            break Err(ProviderError::BrowserLaunchFailed {
                                command: launcher_command.clone(),
                                exit_code: status.code(),
                                reason: format!("exited with {status}"),
                            });
                        }
                        Err(err) => {
                            break Err(err);
                        }
                    }
                }
                res = handle.wait_completion() => {
                    break res;
                }
                _ = &mut timeout_sleep => {
                    break Err(ProviderError::Timeout { timeout_secs });
                }
                _ = shutdown_rx.recv() => {
                    break Err(ProviderError::ShutdownCancelled);
                }
            }
        };

        handle.abort();
        // Detach still-attached xdg-open without killing the user's browser or delaying shutdown.
        if launcher_active {
            tokio::spawn(async move {
                let _ = wait_exit.await;
            });
        }
        outcome
    }

    /// Runs the full visual search workflow from raw crop PNG bytes to browser handoff.
    pub async fn search(
        png_bytes: Vec<u8>,
        cfg: &GoogleLensConfig,
        offline_only: bool,
        lang: ResolvedLanguage,
        launcher: Arc<dyn BrowserLauncher>,
        shutdown_rx: broadcast::Receiver<()>,
    ) -> ProviderResult<()> {
        let target_url = Self::validate_request(cfg, offline_only, lang)?;
        let cfg_clone = cfg.clone();
        let prepared =
            tokio::task::spawn_blocking(move || Self::prepare_image(&png_bytes, &cfg_clone))
                .await
                .map_err(|err| {
                    ProviderError::ImageEncode(format!("image worker panicked: {err}"))
                })??;
        Self::launch_prepared(prepared, target_url, cfg, lang, launcher, shutdown_rx).await
    }
}

#[cfg(test)]
#[path = "lib_test.rs"]
mod tests;
