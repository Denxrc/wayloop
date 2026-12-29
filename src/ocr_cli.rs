//! CLI handlers for `wayloop ocr` and the hidden `wayloop __ocr` inference worker.

use crate::cli::{OcrArgs, OcrWorkerArgs};
use anyhow::Result;
use wayloop_core::{Config, Messages};

#[cfg(feature = "local-ocr")]
use crate::cli::OcrCommands;
#[cfg(feature = "local-ocr")]
use serde::{Deserialize, Serialize};
#[cfg(feature = "local-ocr")]
use std::io::{IsTerminal, Read, Write};
#[cfg(feature = "local-ocr")]
use std::path::Path;
#[cfg(feature = "local-ocr")]
use tracing::{debug, info};
#[cfg(feature = "local-ocr")]
use wayloop_core::{DEFAULT_MAX_IPC_PAYLOAD_BYTES, OcrConfig, is_valid_png_header};
#[cfg(feature = "local-ocr")]
use wayloop_ocr::{
    HttpModelTransport, ModelStatusReport, OcrEngine, OcrError, download_models, inspect_models,
    install_from_dir, remove_models,
};

#[cfg(feature = "local-ocr")]
const PROGRESS_STEP_BYTES: u64 = 256 * 1024;

/// Returns `true` when `args` invokes the hidden `wayloop __ocr` worker subcommand.
pub fn is_ocr_worker_invocation(args: &[String]) -> bool {
    args.get(1).is_some_and(|arg| arg == "__ocr")
}

/// Machine-readable error category returned by `wayloop __ocr`.
#[cfg(feature = "local-ocr")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrWorkerErrorKind {
    /// Required PP-OCRv5 model files are missing.
    ModelsMissing,
    /// Input payload is empty, unreadable, or not a valid PNG image.
    InvalidImage,
    /// Loading ONNX models, config, or dictionary failed.
    ModelLoad,
    /// Executing text detection or recognition failed.
    InferenceFailed,
    /// Input PNG payload exceeded the configured byte limit.
    PayloadTooLarge,
}

/// Structured JSON protocol response written on stdout by `wayloop __ocr`.
#[cfg(feature = "local-ocr")]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum OcrWorkerResponse {
    /// Recognition completed with non-empty text.
    Ok {
        /// Assembled recognized UTF-8 text.
        text: String,
        /// Number of retained non-empty visual lines.
        line_count: usize,
        /// Mean CTC confidence across retained recognized spans.
        mean_confidence: f32,
    },
    /// Recognition completed successfully but detected no readable text.
    Empty,
    /// Input validation, model loading, or inference failed.
    Error {
        /// Machine-readable error classification.
        kind: OcrWorkerErrorKind,
        /// Error detail (never contains recognized text or URL secrets).
        detail: String,
    },
}

#[cfg(feature = "local-ocr")]
fn classify_ocr_error(err: &OcrError) -> OcrWorkerErrorKind {
    match err {
        OcrError::ModelsMissing { .. } => OcrWorkerErrorKind::ModelsMissing,
        OcrError::InvalidImage(_) => OcrWorkerErrorKind::InvalidImage,
        OcrError::InferenceFailed(_) => OcrWorkerErrorKind::InferenceFailed,
        OcrError::ModelLoad { .. }
        | OcrError::ModelConfigInvalid { .. }
        | OcrError::AlphabetMismatch { .. }
        | OcrError::ModelFileTooLarge { .. }
        | OcrError::OfflineModeEnabled
        | OcrError::InvalidMirrorUrl { .. }
        | OcrError::DownloadFailed { .. }
        | OcrError::ChecksumMismatch { .. }
        | OcrError::InstallIo { .. }
        | OcrError::LockBusy { .. } => OcrWorkerErrorKind::ModelLoad,
    }
}

#[cfg(feature = "local-ocr")]
fn write_worker_response<W: Write>(writer: &mut W, response: &OcrWorkerResponse) -> Result<()> {
    serde_json::to_writer(&mut *writer, response)?;
    writeln!(writer)?;
    writer.flush()?;
    Ok(())
}

/// Reads a bounded PNG payload from `reader`, runs local OCR, and writes a single JSON line to `writer`.
#[cfg(feature = "local-ocr")]
pub fn run_ocr_worker_from_reader<R: Read, W: Write>(
    reader: R,
    writer: &mut W,
    models_dir: &Path,
    config: &OcrConfig,
    max_input_bytes: usize,
) -> Result<OcrWorkerResponse> {
    let limit_u64 = u64::try_from(max_input_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut png_bytes = Vec::new();
    let response = match reader.take(limit_u64).read_to_end(&mut png_bytes) {
        Err(err) => OcrWorkerResponse::Error {
            kind: OcrWorkerErrorKind::InvalidImage,
            detail: format!("failed to read PNG input: {err}"),
        },
        Ok(_) if png_bytes.len() > max_input_bytes => OcrWorkerResponse::Error {
            kind: OcrWorkerErrorKind::PayloadTooLarge,
            detail: format!("input payload exceeds limit of {max_input_bytes} bytes"),
        },
        Ok(_) if png_bytes.is_empty() => OcrWorkerResponse::Error {
            kind: OcrWorkerErrorKind::InvalidImage,
            detail: "empty PNG input".to_string(),
        },
        Ok(_) if !is_valid_png_header(&png_bytes) => OcrWorkerResponse::Error {
            kind: OcrWorkerErrorKind::InvalidImage,
            detail: "input does not start with a valid PNG signature".to_string(),
        },
        Ok(_) => match OcrEngine::load(models_dir, config) {
            Err(err) => OcrWorkerResponse::Error {
                kind: classify_ocr_error(&err),
                detail: err.to_string(),
            },
            Ok(engine) => match engine.recognize_png(&png_bytes) {
                Err(err) => OcrWorkerResponse::Error {
                    kind: classify_ocr_error(&err),
                    detail: err.to_string(),
                },
                Ok(output) if output.text.trim().is_empty() || output.line_count == 0 => {
                    debug!(
                        det_boxes = output.det_boxes,
                        fallback_used = output.fallback_used,
                        "Local OCR completed with empty result"
                    );
                    OcrWorkerResponse::Empty
                }
                Ok(output) => {
                    // Never log recognized text content.
                    debug!(
                        line_count = output.line_count,
                        mean_confidence = output.mean_confidence,
                        det_boxes = output.det_boxes,
                        fallback_used = output.fallback_used,
                        "Local OCR completed"
                    );
                    OcrWorkerResponse::Ok {
                        text: output.text,
                        line_count: output.line_count,
                        mean_confidence: output.mean_confidence,
                    }
                }
            },
        },
    };

    write_worker_response(writer, &response)?;
    Ok(response)
}

/// Runs the hidden `wayloop __ocr` worker reading PNG bytes from stdin and emitting JSON on stdout.
#[cfg(feature = "local-ocr")]
pub fn run_ocr_worker(
    args: OcrWorkerArgs,
    config: Option<&Config>,
    _messages: &Messages,
) -> Result<()> {
    let mut ocr_cfg = config.map(|c| c.ocr.clone()).unwrap_or_default();
    if let Some(v) = args.max_side_len {
        ocr_cfg.max_side_len = v;
    }
    if let Some(v) = args.min_confidence {
        ocr_cfg.min_confidence = v;
    }
    if let Some(v) = args.fix_homoglyphs {
        ocr_cfg.fix_homoglyphs = v;
    }
    let models_dir = args
        .models_dir
        .unwrap_or_else(|| ocr_cfg.resolved_models_dir());
    let max_input_bytes = args.max_input_bytes.unwrap_or_else(|| {
        let limit_u32 = config.map_or(DEFAULT_MAX_IPC_PAYLOAD_BYTES, |c| {
            c.security.effective_max_ipc_payload_bytes()
        });
        usize::try_from(limit_u32).unwrap_or(usize::MAX)
    });

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out_lock = stdout.lock();
    let _ = run_ocr_worker_from_reader(
        stdin.lock(),
        &mut out_lock,
        &models_dir,
        &ocr_cfg,
        max_input_bytes,
    )?;
    Ok(())
}

/// Returns `true` when `report` satisfies the requested completeness or checksum check.
#[cfg(feature = "local-ocr")]
pub fn is_status_report_ok(report: &ModelStatusReport, verify: bool) -> bool {
    if verify {
        report.all_verified
    } else {
        report.is_complete
    }
}

/// Writes per-file model status lines and a localized summary to `writer`.
#[cfg(feature = "local-ocr")]
pub fn write_status_report<W: Write>(
    report: &ModelStatusReport,
    verify: bool,
    messages: &Messages,
    writer: &mut W,
) -> Result<bool> {
    writeln!(writer, "{}", report.dir.display())?;
    for file in &report.files {
        if !file.exists {
            writeln!(
                writer,
                "{}\tMISSING\t0/{}",
                file.rel_path, file.expected_bytes
            )?;
            continue;
        }
        let actual = file.actual_bytes.unwrap_or(0);
        if verify {
            if file.checksum_ok == Some(true) {
                writeln!(
                    writer,
                    "{}\tOK\t{}/{}\tSHA256_OK",
                    file.rel_path, actual, file.expected_bytes
                )?;
            } else {
                writeln!(
                    writer,
                    "{}\tMISMATCH\t{}/{}\tSHA256_FAIL",
                    file.rel_path, actual, file.expected_bytes
                )?;
            }
        } else {
            writeln!(
                writer,
                "{}\tPRESENT\t{}/{}",
                file.rel_path, actual, file.expected_bytes
            )?;
        }
    }

    let ok = is_status_report_ok(report, verify);
    let summary = if ok && verify {
        messages.ocr_models_ready
    } else if ok {
        messages.ocr_models_present
    } else if verify && report.is_complete {
        messages.ocr_checksum_failed
    } else {
        messages.ocr_models_missing
    };
    writeln!(writer, "{summary}")?;
    writer.flush()?;
    Ok(ok)
}

/// Handles `wayloop ocr download|install|status|path|remove`.
#[cfg(feature = "local-ocr")]
pub fn run_ocr_command(args: OcrArgs, config: &Config, messages: &Messages) -> Result<()> {
    let models_dir = config.ocr.resolved_models_dir();

    match args.action {
        OcrCommands::Download { mirror } => {
            if config.security.offline_only {
                anyhow::bail!("{}", messages.ocr_offline_blocked);
            }
            let mirror_url = mirror
                .as_deref()
                .unwrap_or(config.ocr.mirror_base_url.as_str());
            let transport = HttpModelTransport::new(config.ocr.use_system_certs);
            let interactive = std::io::stderr().is_terminal();
            let mut last_file = String::new();
            let mut last_reported = 0u64;

            let result = download_models(
                &models_dir,
                mirror_url,
                config.security.offline_only,
                &transport,
                &mut |file, downloaded, total| {
                    if !interactive {
                        return;
                    }
                    let changed_file = last_file != file;
                    let enough_delta =
                        downloaded.saturating_sub(last_reported) >= PROGRESS_STEP_BYTES;
                    let finished_file = downloaded >= total;
                    if changed_file || enough_delta || finished_file {
                        last_file.clear();
                        last_file.push_str(file);
                        last_reported = downloaded;
                        // Lock stderr briefly per line so tracing logs from transport never deadlock.
                        let mut stderr = std::io::stderr().lock();
                        let _ = writeln!(stderr, "{file}: {downloaded}/{total} bytes");
                    }
                },
            );
            match result {
                Ok(()) => {
                    info!(dir = ?models_dir, "{}", messages.ocr_models_downloaded);
                    Ok(())
                }
                Err(OcrError::OfflineModeEnabled) => {
                    anyhow::bail!("{}", messages.ocr_offline_blocked);
                }
                Err(err) => Err(err.into()),
            }
        }
        OcrCommands::Install {
            from_dir,
            skip_verify,
        } => {
            install_from_dir(&from_dir, &models_dir, skip_verify)?;
            info!(dir = ?models_dir, "{}", messages.ocr_models_installed);
            Ok(())
        }
        OcrCommands::Status { verify } => {
            let report = inspect_models(&models_dir, verify);
            let ok = {
                let mut stdout = std::io::stdout().lock();
                write_status_report(&report, verify, messages, &mut stdout)?
            };
            if ok {
                Ok(())
            } else if verify && report.is_complete {
                anyhow::bail!("{}", messages.ocr_checksum_failed)
            } else {
                anyhow::bail!("{}", messages.ocr_models_missing)
            }
        }
        OcrCommands::Path => {
            let mut stdout = std::io::stdout().lock();
            writeln!(stdout, "{}", models_dir.display())?;
            Ok(())
        }
        OcrCommands::Remove => {
            let removed = remove_models(&models_dir)?;
            info!(dir = ?models_dir, removed, "{}", messages.ocr_models_removed);
            Ok(())
        }
    }
}

/// Returns a localized disabled-feature error when compiled without `local-ocr`.
#[cfg(not(feature = "local-ocr"))]
pub fn run_ocr_command(_args: OcrArgs, _config: &Config, messages: &Messages) -> Result<()> {
    anyhow::bail!("{}", messages.ocr_feature_disabled)
}

/// Returns a localized disabled-feature error when compiled without `local-ocr`.
#[cfg(not(feature = "local-ocr"))]
pub fn run_ocr_worker(
    _args: OcrWorkerArgs,
    _config: Option<&Config>,
    messages: &Messages,
) -> Result<()> {
    anyhow::bail!("{}", messages.ocr_feature_disabled)
}

#[cfg(test)]
#[path = "ocr_cli_test.rs"]
mod tests;
