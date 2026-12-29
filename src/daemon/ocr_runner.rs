//! Isolated subprocess runner for the hidden `wayloop __ocr` inference worker.

use crate::ocr_cli::{OcrWorkerErrorKind, OcrWorkerResponse};
use rustix::process::{Pid, Signal, kill_process};
use std::ffi::OsString;
use std::future::Future;
use std::pin::Pin;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::broadcast;
use tracing::{debug, warn};
use wayloop_core::OcrConfig;

/// Maximum number of concurrent local OCR subprocess workers.
pub(crate) const MAX_INFLIGHT_OCR_TASKS: usize = 2;

/// Maximum number of bytes accepted from the OCR worker's `stdout` JSON response (4 MiB).
pub(super) const MAX_OCR_STDOUT_BYTES: usize = 4 * 1024 * 1024;

/// Maximum number of bytes retained from the OCR worker's `stderr` while draining until EOF (64 KiB).
pub(super) const MAX_OCR_STDERR_BYTES: usize = 64 * 1024;

/// Prefix marking timeout errors emitted by [`SubprocessOcrRunner`] so action handlers localize them.
pub(super) const OCR_TIMEOUT_DETAIL_PREFIX: &str = "OCR worker timed out after ";

const PIPE_CHUNK_BYTES: usize = 8192;
const STDERR_EXCERPT_MAX_CHARS: usize = 256;

/// Heap-allocated `Send` future returned by object-safe [`OcrRunner`] implementations.
pub(crate) type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Abstraction over local OCR worker execution for deterministic daemon action tests.
pub(crate) trait OcrRunner: Send + Sync + std::fmt::Debug {
    /// Runs local OCR on raw PNG bytes and returns the structured worker response.
    fn recognize<'a>(
        &'a self,
        png_bytes: &'a [u8],
        cfg: &'a OcrConfig,
        max_input_bytes: usize,
        kill_grace_ms: u64,
        shutdown_rx: &'a mut broadcast::Receiver<()>,
    ) -> BoxFuture<'a, OcrWorkerResponse>;
}

/// Default runner spawning `std::env::current_exe()` with the hidden `__ocr` worker subcommand.
#[derive(Debug, Default)]
pub(crate) struct SubprocessOcrRunner;

impl OcrRunner for SubprocessOcrRunner {
    fn recognize<'a>(
        &'a self,
        png_bytes: &'a [u8],
        cfg: &'a OcrConfig,
        max_input_bytes: usize,
        kill_grace_ms: u64,
        shutdown_rx: &'a mut broadcast::Receiver<()>,
    ) -> BoxFuture<'a, OcrWorkerResponse> {
        Box::pin(async move {
            let exe = match std::env::current_exe() {
                Ok(path) => path,
                Err(err) => {
                    return OcrWorkerResponse::Error {
                        kind: OcrWorkerErrorKind::InferenceFailed,
                        detail: format!("failed to resolve current executable for OCR: {err}"),
                    };
                }
            };

            let mut cmd = Command::new(exe);
            cmd.args(build_worker_args(cfg, max_input_bytes));
            let timeout = Duration::from_secs(cfg.effective_timeout_secs());
            run_command_with_pipes(cmd, png_bytes, timeout, kill_grace_ms, shutdown_rx).await
        })
    }
}

/// Builds explicit CLI flags forwarding a consistent config snapshot to `wayloop __ocr`.
pub(super) fn build_worker_args(cfg: &OcrConfig, max_input_bytes: usize) -> Vec<OsString> {
    vec![
        OsString::from("__ocr"),
        OsString::from("--models-dir"),
        cfg.resolved_models_dir().into_os_string(),
        OsString::from("--max-side-len"),
        OsString::from(cfg.effective_max_side_len().to_string()),
        OsString::from("--min-confidence"),
        OsString::from(cfg.effective_min_confidence().to_string()),
        OsString::from("--fix-homoglyphs"),
        OsString::from(if cfg.fix_homoglyphs { "true" } else { "false" }),
        OsString::from("--max-input-bytes"),
        OsString::from(max_input_bytes.to_string()),
    ]
}

enum StdoutRead {
    Data(Vec<u8>),
    Overflow,
    IoError(std::io::Error),
}

enum WaitOutcome {
    Completed {
        stdout_res: StdoutRead,
        stderr_buf: Vec<u8>,
        status_res: std::io::Result<std::process::ExitStatus>,
    },
    TimedOut,
    Shutdown,
}

/// Spawns `cmd` with piped stdio and `kill_on_drop(true)`, writes `png_bytes` to stdin,
/// concurrently reads bounded stdout and drains stderr until EOF, and kills on timeout or shutdown.
pub(super) async fn run_command_with_pipes(
    mut cmd: Command,
    png_bytes: &[u8],
    timeout: Duration,
    kill_grace_ms: u64,
    shutdown_rx: &mut broadcast::Receiver<()>,
) -> OcrWorkerResponse {
    if is_shutdown_signaled(shutdown_rx.try_recv()) {
        return OcrWorkerResponse::Error {
            kind: OcrWorkerErrorKind::InferenceFailed,
            detail: "OCR worker cancelled during daemon shutdown".to_string(),
        };
    }

    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return OcrWorkerResponse::Error {
                kind: OcrWorkerErrorKind::InferenceFailed,
                detail: format!("failed to spawn OCR worker: {err}"),
            };
        }
    };

    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        terminate_and_reap(&mut child, kill_grace_ms).await;
        return OcrWorkerResponse::Error {
            kind: OcrWorkerErrorKind::InferenceFailed,
            detail: "failed to capture OCR worker stdio pipes".to_string(),
        };
    };

    let outcome = {
        let mut io_fut = std::pin::pin!(async {
            let (_, stdout_res, stderr_buf, status_res) = tokio::join!(
                write_and_close_stdin(stdin, png_bytes),
                read_stdout_bounded(stdout, MAX_OCR_STDOUT_BYTES),
                drain_stderr_bounded(stderr, MAX_OCR_STDERR_BYTES),
                child.wait(),
            );
            (stdout_res, stderr_buf, status_res)
        });
        let sleep = tokio::time::sleep(timeout);
        tokio::pin!(sleep);
        let mut shutdown_fut = std::pin::pin!(wait_for_shutdown(shutdown_rx));

        tokio::select! {
            biased;
            () = &mut shutdown_fut => WaitOutcome::Shutdown,
            () = &mut sleep => WaitOutcome::TimedOut,
            (stdout_res, stderr_buf, status_res) = &mut io_fut => WaitOutcome::Completed {
                stdout_res,
                stderr_buf,
                status_res,
            },
        }
    };

    match outcome {
        WaitOutcome::Completed {
            stdout_res,
            stderr_buf,
            status_res,
        } => parse_worker_output(stdout_res, &stderr_buf, status_res),
        WaitOutcome::TimedOut => {
            warn!(
                timeout_ms = timeout.as_millis() as u64,
                "OCR worker exceeded timeout; terminating subprocess"
            );
            terminate_and_reap(&mut child, kill_grace_ms).await;
            OcrWorkerResponse::Error {
                kind: OcrWorkerErrorKind::InferenceFailed,
                detail: format!("{OCR_TIMEOUT_DETAIL_PREFIX}{}s", timeout.as_secs()),
            }
        }
        WaitOutcome::Shutdown => {
            debug!("Daemon shutdown received; terminating active OCR worker subprocess");
            terminate_and_reap(&mut child, kill_grace_ms).await;
            OcrWorkerResponse::Error {
                kind: OcrWorkerErrorKind::InferenceFailed,
                detail: "OCR worker cancelled during daemon shutdown".to_string(),
            }
        }
    }
}

fn is_shutdown_signaled(res: Result<(), broadcast::error::TryRecvError>) -> bool {
    matches!(res, Ok(()) | Err(broadcast::error::TryRecvError::Lagged(_)))
}

async fn wait_for_shutdown(rx: &mut broadcast::Receiver<()>) {
    match rx.recv().await {
        Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {}
        Err(broadcast::error::RecvError::Closed) => std::future::pending::<()>().await,
    }
}

async fn write_and_close_stdin(mut stdin: ChildStdin, png_bytes: &[u8]) {
    if !png_bytes.is_empty() {
        if let Err(err) = stdin.write_all(png_bytes).await
            && err.kind() != std::io::ErrorKind::BrokenPipe
        {
            debug!(error = %err, "Failed writing PNG bytes to OCR worker stdin");
        }
        let _ = stdin.shutdown().await;
    }
    drop(stdin);
}

async fn read_stdout_bounded<R: AsyncRead + Unpin>(mut reader: R, limit: usize) -> StdoutRead {
    let mut collected = Vec::new();
    let mut scratch = [0u8; PIPE_CHUNK_BYTES];
    loop {
        let remaining = limit.saturating_add(1).saturating_sub(collected.len());
        if remaining == 0 {
            return StdoutRead::Overflow;
        }
        let to_read = scratch.len().min(remaining);
        match reader.read(&mut scratch[..to_read]).await {
            Ok(0) => return StdoutRead::Data(collected),
            Ok(n) => {
                if collected.len().saturating_add(n) > limit {
                    return StdoutRead::Overflow;
                }
                collected.extend_from_slice(&scratch[..n]);
            }
            Err(err) => return StdoutRead::IoError(err),
        }
    }
}

/// Drains `reader` until EOF while retaining only the first `limit` bytes to prevent pipe deadlocks.
pub(super) async fn drain_stderr_bounded<R: AsyncRead + Unpin>(
    mut reader: R,
    limit: usize,
) -> Vec<u8> {
    let mut collected = Vec::new();
    let mut scratch = [0u8; PIPE_CHUNK_BYTES];
    loop {
        match reader.read(&mut scratch).await {
            Ok(0) | Err(_) => return collected,
            Ok(n) => {
                if collected.len() < limit {
                    let keep = (limit - collected.len()).min(n);
                    collected.extend_from_slice(&scratch[..keep]);
                }
            }
        }
    }
}

fn sanitize_stderr_excerpt(stderr_buf: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(stderr_buf);
    let last_line = text.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
    let excerpt: String = last_line.chars().take(STDERR_EXCERPT_MAX_CHARS).collect();
    Some(excerpt)
}

fn parse_worker_output(
    stdout_res: StdoutRead,
    stderr_buf: &[u8],
    status_res: std::io::Result<std::process::ExitStatus>,
) -> OcrWorkerResponse {
    match stdout_res {
        StdoutRead::Overflow => OcrWorkerResponse::Error {
            kind: OcrWorkerErrorKind::InferenceFailed,
            detail: format!("OCR worker stdout exceeded {MAX_OCR_STDOUT_BYTES} bytes"),
        },
        StdoutRead::IoError(err) => OcrWorkerResponse::Error {
            kind: OcrWorkerErrorKind::InferenceFailed,
            detail: format!("failed to read OCR worker stdout: {err}"),
        },
        StdoutRead::Data(bytes) => {
            let status = match status_res {
                Ok(s) => s,
                Err(err) => {
                    return OcrWorkerResponse::Error {
                        kind: OcrWorkerErrorKind::InferenceFailed,
                        detail: format!("failed waiting on OCR worker: {err}"),
                    };
                }
            };
            let trimmed = bytes.trim_ascii();
            if !trimmed.is_empty() {
                if let Ok(parsed) = serde_json::from_slice::<OcrWorkerResponse>(trimmed) {
                    if !stderr_buf.is_empty() {
                        debug!(
                            stderr_bytes = stderr_buf.len(),
                            exit_status = %status,
                            "OCR worker emitted stderr output"
                        );
                    }
                    return parsed;
                }
                // Never include raw stdout contents in errors or logs in case it holds recognized text.
                let detail = match sanitize_stderr_excerpt(stderr_buf) {
                    Some(excerpt) => format!(
                        "OCR worker returned invalid JSON (exit {status}, stdout {} bytes): {excerpt}",
                        bytes.len()
                    ),
                    None => format!(
                        "OCR worker returned invalid JSON (exit {status}, stdout {} bytes)",
                        bytes.len()
                    ),
                };
                return OcrWorkerResponse::Error {
                    kind: OcrWorkerErrorKind::InferenceFailed,
                    detail,
                };
            }
            let detail = match sanitize_stderr_excerpt(stderr_buf) {
                Some(excerpt) => {
                    format!("OCR worker exited ({status}) with empty stdout: {excerpt}")
                }
                None => format!("OCR worker exited ({status}) with empty stdout"),
            };
            OcrWorkerResponse::Error {
                kind: OcrWorkerErrorKind::InferenceFailed,
                detail,
            }
        }
    }
}

async fn terminate_and_reap(child: &mut Child, kill_grace_ms: u64) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }

    if let Some(raw_pid) = child.id().and_then(|id| i32::try_from(id).ok())
        && let Some(pid) = Pid::from_raw(raw_pid)
    {
        debug!(pid = raw_pid, "Sending SIGTERM to OCR worker subprocess");
        if let Err(err) = kill_process(pid, Signal::TERM) {
            warn!(error = %err, pid = raw_pid, "Failed to send SIGTERM to OCR worker subprocess");
        }
    }

    let grace = Duration::from_millis(kill_grace_ms);
    match tokio::time::timeout(grace, child.wait()).await {
        Ok(Ok(_status)) => {
            debug!("OCR worker subprocess exited gracefully after SIGTERM");
        }
        Ok(Err(err)) => {
            warn!(error = %err, "Error waiting for OCR worker subprocess after SIGTERM");
        }
        Err(_) => {
            warn!(
                grace_ms = kill_grace_ms,
                "OCR worker subprocess did not exit within grace period; escalating to SIGKILL"
            );
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }
}

#[cfg(test)]
#[path = "ocr_runner_test.rs"]
mod tests;
