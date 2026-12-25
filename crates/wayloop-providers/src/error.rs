//! Typed errors and actionable allowlist diagnostics for `wayloop-providers`.

use thiserror::Error;

/// Actionable hint describing how to fix a manual `allowed_domains` mismatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllowlistHint {
    /// An entry contains a URL scheme or path instead of a bare hostname.
    BareHostnameRequired {
        /// The offending configured entry.
        offending_entry: String,
        /// The exact bare hostname expected for the selected engine.
        expected_host: String,
    },
    /// A bare domain without the mandatory `www.` prefix was configured.
    MissingWwwPrefix {
        /// The exact bare hostname expected (`www.google.com` or `www.bing.com`).
        expected_host: String,
    },
    /// The expected hostname is simply absent from `allowed_domains`.
    AddExactHost {
        /// The exact bare hostname expected for the selected engine.
        expected_host: String,
    },
}

/// Errors produced by visual search preprocessing, security checks, and trampoline execution.
#[derive(Debug, Error)]
pub enum ProviderError {
    /// Blocked because `security.offline_only` is enabled.
    #[error("Visual search blocked because security.offline_only is enabled")]
    OfflineModeEnabled,

    /// Target URL failed HTTPS, userinfo, or exact allowlist checks.
    #[error("Disallowed target URL '{url}': {reason}")]
    DisallowedTargetUrl {
        /// Target URL that failed validation.
        url: String,
        /// Validation failure reason.
        reason: String,
        /// Optional diagnostic hint for manual `config.toml` mistakes.
        hint: Option<AllowlistHint>,
    },

    /// Input image bytes failed validation or exceeded safety limits.
    #[error("Invalid image for visual search: {0}")]
    InvalidImage(String),

    /// Re-encoding the preprocessed image failed.
    #[error("Failed to encode image for visual search: {0}")]
    ImageEncode(String),

    /// Reading cryptographically random bytes from `/dev/urandom` failed.
    #[error("Failed to generate one-time session token: {0}")]
    TokenGeneration(String),

    /// Binding the ephemeral loopback listener failed.
    #[error("Failed to bind loopback trampoline listener: {0}")]
    BindFailed(String),

    /// Spawning or running the system browser launcher failed.
    #[error("Failed to launch browser via '{command}': {reason}")]
    BrowserLaunchFailed {
        /// Launcher binary invoked (e.g. `xdg-open`).
        command: String,
        /// Non-zero process exit code if the launcher started and exited with an error.
        exit_code: Option<i32>,
        /// Failure context or OS error message.
        reason: String,
    },

    /// Waiting for the browser to fetch the image timed out.
    #[error("Timed out after {timeout_secs}s waiting for browser visual search handoff")]
    Timeout {
        /// Configured timeout duration in seconds.
        timeout_secs: u64,
    },

    /// Trampoline JavaScript reported a client-side failure.
    #[error("Browser trampoline reported an error: {0}")]
    ClientReportedFailure(String),

    /// Session was cancelled due to daemon shutdown.
    #[error("Visual search session cancelled due to daemon shutdown")]
    ShutdownCancelled,

    /// Loopback HTTP server encountered an unexpected I/O error.
    #[error("Loopback trampoline server I/O error: {0}")]
    ServerIo(String),
}

/// Convenience result alias for `wayloop-providers`.
pub type ProviderResult<T> = Result<T, ProviderError>;

#[cfg(test)]
#[path = "error_test.rs"]
mod tests;
