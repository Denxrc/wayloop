//! Browser launcher abstraction and non-blocking `xdg-open` spawning.

use crate::error::{ProviderError, ProviderResult};
use std::future::Future;
use std::pin::Pin;
use std::process::{ExitStatus, Stdio};
use tokio::process::Command;

/// Boxed `Send` future alias avoiding an external `futures` or `async-trait` dependency.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Handle representing a spawned browser launcher process.
pub struct LaunchedBrowser {
    /// Launcher binary name invoked (e.g. `xdg-open`).
    pub command: String,
    /// Future resolving when the launcher process exits.
    pub wait_exit: BoxFuture<'static, ProviderResult<ExitStatus>>,
}

impl std::fmt::Debug for LaunchedBrowser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchedBrowser")
            .field("command", &self.command)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for dyn BrowserLauncher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BrowserLauncher")
    }
}

/// Abstraction for opening a URL in the user's default browser.
pub trait BrowserLauncher: Send + Sync {
    /// Spawns the browser launcher directly (never via a shell) without blocking for exit.
    fn spawn_url(&self, url: &str) -> ProviderResult<LaunchedBrowser>;
}

/// Default launcher invoking `xdg-open <url>`.
#[derive(Debug, Default)]
pub struct XdgOpenLauncher;

impl BrowserLauncher for XdgOpenLauncher {
    fn spawn_url(&self, url: &str) -> ProviderResult<LaunchedBrowser> {
        spawn_program_url("xdg-open", url)
    }
}

/// Spawns `program` with `arg` as a single direct argv element and returns a non-blocking exit handle.
pub fn spawn_program_url(program: &str, arg: &str) -> ProviderResult<LaunchedBrowser> {
    let mut child = Command::new(program)
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| ProviderError::BrowserLaunchFailed {
            command: program.to_string(),
            exit_code: None,
            reason: err.to_string(),
        })?;

    let command = program.to_string();
    let wait_command = command.clone();
    let wait_exit = Box::pin(async move {
        child
            .wait()
            .await
            .map_err(|err| ProviderError::BrowserLaunchFailed {
                command: wait_command,
                exit_code: None,
                reason: err.to_string(),
            })
    });

    Ok(LaunchedBrowser { command, wait_exit })
}

#[cfg(test)]
#[path = "browser_test.rs"]
mod tests;
