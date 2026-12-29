//! Entry point of the monolithic Wayloop binary.

#![forbid(unsafe_code)]

#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

pub mod cli;
pub mod client;
pub mod commands;
pub mod daemon;
pub mod notify;
pub mod ocr_cli;
pub mod overlay_mgr;

pub use cli::{
    CaptureArgs, CliCaptureAction, CliCaptureMode, ClipArgs, ClipCommands, ConfigArgs,
    ConfigCommands, OcrArgs, OcrCommands, OcrWorkerArgs, build_cli_command,
};
pub use commands::build_submit_crop_message;

use anyhow::Result;
use clap::FromArgMatches;
use cli::{Cli, Commands};
use commands::{run_async_command, run_config_command, run_overlay_command};
use tracing::{error, info};
use wayloop_core::{Config, get_messages};
use wayloop_overlay::{ClipPickerOptions, run_clip_picker};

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
    // Detect `wayloop __ocr` before initializing tracing so stdout carries pure JSON only.
    let raw_args: Vec<String> = std::env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let is_ocr_worker = ocr_cli::is_ocr_worker_invocation(&raw_args);
    let log_env = std::env::var("RUST_LOG").ok();
    if is_ocr_worker {
        tracing_subscriber::registry()
            .with(parse_log_targets(log_env.as_deref()))
            .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
            .init();
    } else {
        tracing_subscriber::registry()
            .with(parse_log_targets(log_env.as_deref()))
            .with(tracing_subscriber::fmt::layer())
            .init();
    }

    // Load leniently so `wayloop config path`, `config init --force`, and `__ocr` handle broken files.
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

    if let Commands::OcrWorker(args) = cli.command {
        return ocr_cli::run_ocr_worker(args, config_res.as_ref().ok(), messages);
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

#[cfg(test)]
#[path = "main_test.rs"]
mod tests;
