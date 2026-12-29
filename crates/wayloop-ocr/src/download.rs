//! Pure-Rust HTTPS model downloader, offline installer, status inspector, and remover.

use crate::error::{OcrError, OcrResult};
use crate::manifest::{
    MAX_CONFIG_YAML_BYTES, MAX_CUSTOM_ONNX_BYTES, ModelFileSpec, PPOCR_V5_CYRILLIC,
    resolve_file_url,
};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tracing::{debug, warn};
use ureq::tls::{RootCerts, TlsConfig};

const MAX_REDIRECTS: usize = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RECV_RESPONSE_TIMEOUT: Duration = Duration::from_secs(20);
const GLOBAL_TIMEOUT: Duration = Duration::from_secs(180);
const STREAM_CHUNK_BYTES: usize = 64 * 1024;
const LOCK_FILE_NAME: &str = ".download.lock";
const MAX_TEMP_ATTEMPTS: usize = 64;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Abstraction over bounded streaming HTTP fetches for deterministic offline testing.
pub trait ModelTransport: Send + Sync {
    /// Streams bytes from `url` into `on_chunk`, enforcing `max_bytes`.
    fn fetch_to_writer(
        &self,
        url: &str,
        max_bytes: usize,
        on_chunk: &mut dyn FnMut(&[u8]) -> OcrResult<()>,
    ) -> OcrResult<u64>;
}

/// Synchronous HTTPS transport backed by `ureq` and pure-Rust `rustls-rustcrypto`.
#[derive(Debug, Clone)]
pub struct HttpModelTransport {
    agent: ureq::Agent,
    fallback_agent: Option<ureq::Agent>,
    using_webpki_fallback: Arc<AtomicBool>,
}

fn build_https_agent(root_certs: RootCerts) -> ureq::Agent {
    let tls_config = TlsConfig::builder().root_certs(root_certs).build();
    ureq::Agent::config_builder()
        .tls_config(tls_config)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(RECV_RESPONSE_TIMEOUT))
        .timeout_global(Some(GLOBAL_TIMEOUT))
        .https_only(true)
        .max_redirects(0)
        .user_agent(concat!("wayloop/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn is_platform_verifier_init_error(err: &ureq::Error) -> bool {
    match err {
        ureq::Error::Rustls(inner) => inner
            .to_string()
            .contains("No CA certificates were loaded from the system"),
        ureq::Error::Tls(msg) => msg.contains("PlatformVerifier"),
        _ => false,
    }
}

fn format_ureq_error(err: &ureq::Error) -> String {
    match err {
        ureq::Error::StatusCode(code) => format!("HTTP status {code}"),
        ureq::Error::Timeout(_) => "request timed out".to_string(),
        ureq::Error::HostNotFound => "DNS host lookup failed".to_string(),
        ureq::Error::InvalidProxyUrl => "invalid proxy configuration".to_string(),
        ureq::Error::ConnectionFailed => "connection failed".to_string(),
        ureq::Error::TooManyRedirects => "too many redirects".to_string(),
        ureq::Error::BadUri(_) => "invalid URI".to_string(),
        ureq::Error::Io(io_err) => format!("I/O error: {io_err}"),
        other => other.to_string(),
    }
}

impl HttpModelTransport {
    /// Creates a new HTTPS transport using platform CA roots when `use_system_certs` is `true`.
    #[must_use]
    pub fn new(use_system_certs: bool) -> Self {
        let _ = rustls_rustcrypto::provider().install_default();

        if use_system_certs {
            Self {
                agent: build_https_agent(RootCerts::PlatformVerifier),
                fallback_agent: Some(build_https_agent(RootCerts::WebPki)),
                using_webpki_fallback: Arc::new(AtomicBool::new(false)),
            }
        } else {
            Self {
                agent: build_https_agent(RootCerts::WebPki),
                fallback_agent: None,
                using_webpki_fallback: Arc::new(AtomicBool::new(false)),
            }
        }
    }

    fn execute_get(
        &self,
        url: &str,
        safe_url: &str,
    ) -> OcrResult<ureq::http::Response<ureq::Body>> {
        let using_fallback = self.using_webpki_fallback.load(Ordering::Relaxed);
        let active_agent = match (using_fallback, &self.fallback_agent) {
            (true, Some(fallback)) => fallback,
            _ => &self.agent,
        };

        match active_agent.get(url).call() {
            Ok(resp) => Ok(resp),
            Err(err) if !using_fallback && is_platform_verifier_init_error(&err) => {
                if let Some(fallback) = &self.fallback_agent {
                    warn!(
                        error = %err,
                        "System TLS certificate verifier failed to initialize; falling back to bundled WebPKI root certificates"
                    );
                    self.using_webpki_fallback.store(true, Ordering::Relaxed);
                    fallback
                        .get(url)
                        .call()
                        .map_err(|fb_err| OcrError::DownloadFailed {
                            url: safe_url.to_string(),
                            reason: format_ureq_error(&fb_err),
                        })
                } else {
                    Err(OcrError::DownloadFailed {
                        url: safe_url.to_string(),
                        reason: format_ureq_error(&err),
                    })
                }
            }
            Err(err) => Err(OcrError::DownloadFailed {
                url: safe_url.to_string(),
                reason: format_ureq_error(&err),
            }),
        }
    }
}

impl ModelTransport for HttpModelTransport {
    fn fetch_to_writer(
        &self,
        url: &str,
        max_bytes: usize,
        on_chunk: &mut dyn FnMut(&[u8]) -> OcrResult<()>,
    ) -> OcrResult<u64> {
        let mut current_url = url.trim().to_string();
        if !is_https_url(&current_url) {
            return Err(OcrError::DownloadFailed {
                url: sanitize_url_for_error(&current_url),
                reason: "only https:// URLs are permitted".to_string(),
            });
        }

        let resp = {
            let mut final_resp = None;
            for hop in 0..=MAX_REDIRECTS {
                let safe_url = sanitize_url_for_error(&current_url);
                if !is_https_url(&current_url) {
                    return Err(OcrError::DownloadFailed {
                        url: safe_url,
                        reason: "refusing non-HTTPS URL".to_string(),
                    });
                }

                let resp = self.execute_get(&current_url, &safe_url)?;
                if resp.status().is_redirection() {
                    if hop == MAX_REDIRECTS {
                        return Err(OcrError::DownloadFailed {
                            url: safe_url,
                            reason: format!("exceeded maximum redirect count ({MAX_REDIRECTS})"),
                        });
                    }
                    let location = resp
                        .headers()
                        .get("location")
                        .and_then(|v| v.to_str().ok())
                        .ok_or_else(|| OcrError::DownloadFailed {
                            url: safe_url.clone(),
                            reason: format!(
                                "redirect response {} missing valid Location header",
                                resp.status()
                            ),
                        })?;
                    let next_url = resolve_redirect_url(&current_url, location)?;
                    if !is_https_url(&next_url) {
                        return Err(OcrError::DownloadFailed {
                            url: sanitize_url_for_error(&next_url),
                            reason: "refusing insecure redirect to non-HTTPS URL".to_string(),
                        });
                    }
                    debug!(
                        hop = hop + 1,
                        target = %sanitize_url_for_error(&next_url),
                        "Following HTTPS model download redirect"
                    );
                    current_url = next_url;
                    continue;
                }

                final_resp = Some(resp);
                break;
            }
            final_resp.ok_or_else(|| OcrError::DownloadFailed {
                url: sanitize_url_for_error(&current_url),
                reason: format!("exceeded maximum redirect count ({MAX_REDIRECTS})"),
            })?
        };

        let safe_url = sanitize_url_for_error(&current_url);
        let declared_len = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());
        let mut reader = resp.into_body().into_reader();
        stream_reader_with_limit(&mut reader, declared_len, max_bytes, &safe_url, on_chunk)
    }
}

/// Status of a single pinned model artifact on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFileStatus {
    /// Relative path inside the models directory.
    pub rel_path: &'static str,
    /// Full path on disk.
    pub path: PathBuf,
    /// Whether the file exists as a regular file.
    pub exists: bool,
    /// Actual byte size when present.
    pub actual_bytes: Option<u64>,
    /// Expected pinned byte size.
    pub expected_bytes: u64,
    /// Expected lowercase hex SHA-256 digest.
    pub expected_sha256: &'static str,
    /// Actual SHA-256 digest when checksum verification ran.
    pub actual_sha256: Option<String>,
    /// Verification outcome (`None` when checksum verification was not requested).
    pub checksum_ok: Option<bool>,
}

/// Aggregate status report for all pinned model files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelStatusReport {
    /// Models directory that was inspected.
    pub dir: PathBuf,
    /// Per-file status entries in manifest order.
    pub files: Vec<ModelFileStatus>,
    /// `true` when every manifest file exists as a regular file.
    pub is_complete: bool,
    /// `true` when every manifest file exists and passed SHA-256 verification.
    pub all_verified: bool,
}

/// Strips userinfo, query parameters, and fragments before logging or formatting a URL.
#[must_use]
pub fn sanitize_url_for_error(url: &str) -> String {
    let Some((scheme, after_scheme)) = url.split_once("://") else {
        return url.split(['?', '#']).next().unwrap_or("").to_string();
    };
    let (raw_auth, raw_rest) = match after_scheme.split_once('/') {
        Some((auth, rest)) => (auth, Some(rest)),
        None => (after_scheme, None),
    };
    let host_part = match raw_auth.rsplit_once('@') {
        Some((_, host)) => host,
        None => raw_auth,
    };
    let clean_host = host_part.split(['?', '#']).next().unwrap_or("");
    if clean_host.len() < host_part.len() {
        return format!("{scheme}://{clean_host}");
    }
    match raw_rest {
        Some(rest) => {
            let clean_rest = rest.split(['?', '#']).next().unwrap_or("");
            format!("{scheme}://{clean_host}/{clean_rest}")
        }
        None => format!("{scheme}://{clean_host}"),
    }
}

pub(crate) fn is_https_url(url: &str) -> bool {
    url.get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
}

pub(crate) fn resolve_redirect_url(current_url: &str, location: &str) -> OcrResult<String> {
    let safe_current = sanitize_url_for_error(current_url);
    let loc = location.trim();
    if loc.is_empty() {
        return Err(OcrError::DownloadFailed {
            url: safe_current,
            reason: "redirect Location header is empty".to_string(),
        });
    }
    if loc.chars().any(char::is_control) {
        return Err(OcrError::DownloadFailed {
            url: safe_current,
            reason: "redirect Location header contains control characters".to_string(),
        });
    }
    if loc.contains("://") {
        return Ok(loc.to_string());
    }

    let Some((scheme, after_scheme)) = current_url.split_once("://") else {
        return Err(OcrError::DownloadFailed {
            url: safe_current,
            reason: "cannot resolve redirect relative to URL without scheme".to_string(),
        });
    };
    if loc.starts_with("//") {
        return Ok(format!("{scheme}:{loc}"));
    }

    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let origin = format!("{scheme}://{authority}");
    if loc.starts_with('/') {
        return Ok(format!("{origin}{loc}"));
    }

    let base_path = current_url.split(['?', '#']).next().unwrap_or(current_url);
    let path_after_origin = base_path.strip_prefix(&origin).unwrap_or("");
    let dir = match path_after_origin.rsplit_once('/') {
        Some((prefix, _)) => format!("{prefix}/"),
        None => "/".to_string(),
    };
    Ok(format!("{origin}{dir}{loc}"))
}

pub(crate) fn stream_reader_with_limit(
    reader: &mut dyn Read,
    declared_len: Option<u64>,
    max_bytes: usize,
    safe_url: &str,
    on_chunk: &mut dyn FnMut(&[u8]) -> OcrResult<()>,
) -> OcrResult<u64> {
    let max_u64 = max_bytes as u64;
    if let Some(len) = declared_len
        && len > max_u64
    {
        return Err(OcrError::DownloadFailed {
            url: safe_url.to_string(),
            reason: format!(
                "declared Content-Length ({len} bytes) exceeds limit ({max_bytes} bytes)"
            ),
        });
    }

    let mut bounded = reader.take(max_u64.saturating_add(1));
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    let mut total = 0u64;
    loop {
        let read_n = match bounded.read(&mut buf) {
            Ok(n) => n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => {
                return Err(OcrError::DownloadFailed {
                    url: safe_url.to_string(),
                    reason: format!("failed reading response body: {err}"),
                });
            }
        };
        if read_n == 0 {
            return Ok(total);
        }
        total = total.saturating_add(read_n as u64);
        if total > max_u64 {
            return Err(OcrError::DownloadFailed {
                url: safe_url.to_string(),
                reason: format!("response exceeds maximum allowed size ({max_bytes} bytes)"),
            });
        }
        let Some(chunk) = buf.get(..read_n) else {
            return Err(OcrError::DownloadFailed {
                url: safe_url.to_string(),
                reason: "internal buffer boundary mismatch while streaming".to_string(),
            });
        };
        on_chunk(chunk)?;
    }
}

struct TempFileGuard {
    path: PathBuf,
    active: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, active: true }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn format_sha256_hex(digest: impl AsRef<[u8]>) -> String {
    let mut out = String::with_capacity(64);
    for byte in digest.as_ref() {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn io_err(path: &Path, err: &std::io::Error) -> OcrError {
    OcrError::InstallIo {
        path: path.to_path_buf(),
        reason: err.to_string(),
    }
}

fn ensure_secure_dir(dir: &Path) -> OcrResult<()> {
    fs::create_dir_all(dir).map_err(|err| io_err(dir, &err))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|err| io_err(dir, &err))
}

fn acquire_models_lock(models_dir: &Path) -> OcrResult<File> {
    ensure_secure_dir(models_dir)?;
    let lock_path = models_dir.join(LOCK_FILE_NAME);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|err| io_err(&lock_path, &err))?;
    file.set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|err| io_err(&lock_path, &err))?;

    match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(file),
        Err(rustix::io::Errno::WOULDBLOCK) => Err(OcrError::LockBusy { path: lock_path }),
        Err(err) => Err(OcrError::InstallIo {
            path: lock_path,
            reason: format!("flock failed: {err}"),
        }),
    }
}

fn create_secure_temp_file(parent: &Path, target_name: &str) -> OcrResult<(File, TempFileGuard)> {
    ensure_secure_dir(parent)?;
    let pid = std::process::id();
    let mut attempt = 0usize;
    loop {
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_name = format!(".{target_name}.wayloop_tmp_{pid}_{counter}.tmp");
        let candidate = parent.join(temp_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&candidate)
        {
            Ok(file) => {
                // Enforce exact 0600 mode regardless of process umask.
                if let Err(err) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                    let _ = fs::remove_file(&candidate);
                    return Err(io_err(&candidate, &err));
                }
                return Ok((file, TempFileGuard::new(candidate)));
            }
            Err(err)
                if err.kind() == ErrorKind::AlreadyExists && attempt + 1 < MAX_TEMP_ATTEMPTS =>
            {
                attempt += 1;
            }
            Err(err) => return Err(io_err(&candidate, &err)),
        }
    }
}

fn compute_file_sha256_bounded(path: &Path, max_bytes: u64) -> OcrResult<(u64, String)> {
    let file = File::open(path).map_err(|err| io_err(path, &err))?;
    let meta = file.metadata().map_err(|err| io_err(path, &err))?;
    if !meta.is_file() {
        return Err(OcrError::InstallIo {
            path: path.to_path_buf(),
            reason: "path is not a regular file".to_string(),
        });
    }
    if meta.len() > max_bytes {
        return Err(OcrError::ModelFileTooLarge {
            path: path.to_path_buf(),
            len: meta.len(),
            max: max_bytes,
        });
    }

    let mut bounded = file.take(max_bytes.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    let mut total = 0u64;
    loop {
        let read_n = match bounded.read(&mut buf) {
            Ok(n) => n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(io_err(path, &err)),
        };
        if read_n == 0 {
            return Ok((total, format_sha256_hex(hasher.finalize())));
        }
        total = total.saturating_add(read_n as u64);
        if total > max_bytes {
            return Err(OcrError::ModelFileTooLarge {
                path: path.to_path_buf(),
                len: total,
                max: max_bytes,
            });
        }
        let Some(chunk) = buf.get(..read_n) else {
            return Err(OcrError::InstallIo {
                path: path.to_path_buf(),
                reason: "internal buffer boundary mismatch while hashing".to_string(),
            });
        };
        hasher.update(chunk);
    }
}

fn is_file_verified(path: &Path, spec: &ModelFileSpec) -> bool {
    let Ok((len, sha)) = compute_file_sha256_bounded(path, spec.max_bytes) else {
        return false;
    };
    len == spec.exact_bytes && sha == spec.sha256
}

fn inspect_max_bytes_for_spec(spec: &ModelFileSpec) -> u64 {
    if spec.rel_path.ends_with(".yml") {
        MAX_CONFIG_YAML_BYTES
    } else {
        MAX_CUSTOM_ONNX_BYTES
    }
}

fn install_limit_for_spec(
    spec: &ModelFileSpec,
    skip_verify: bool,
    custom_onnx_max_bytes: u64,
    config_yaml_max_bytes: u64,
) -> u64 {
    if !skip_verify {
        spec.max_bytes
    } else if spec.rel_path.ends_with(".yml") {
        config_yaml_max_bytes
    } else {
        custom_onnx_max_bytes
    }
}

fn target_parent_and_name(dst_path: &Path) -> OcrResult<(&Path, &str)> {
    let parent = dst_path.parent().ok_or_else(|| OcrError::InstallIo {
        path: dst_path.to_path_buf(),
        reason: "destination path has no parent directory".to_string(),
    })?;
    let name = dst_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| OcrError::InstallIo {
            path: dst_path.to_path_buf(),
            reason: "destination filename is not valid UTF-8".to_string(),
        })?;
    Ok((parent, name))
}

/// Downloads and verifies all pinned PP-OCRv5 model files into `models_dir`.
pub fn download_models(
    models_dir: &Path,
    mirror_base_url: &str,
    offline_only: bool,
    transport: &dyn ModelTransport,
    on_progress: &mut dyn FnMut(&str, u64, u64),
) -> OcrResult<()> {
    download_models_with_specs(
        models_dir,
        &PPOCR_V5_CYRILLIC,
        mirror_base_url,
        offline_only,
        transport,
        on_progress,
    )
}

pub(crate) fn download_models_with_specs(
    models_dir: &Path,
    specs: &[ModelFileSpec],
    mirror_base_url: &str,
    offline_only: bool,
    transport: &dyn ModelTransport,
    on_progress: &mut dyn FnMut(&str, u64, u64),
) -> OcrResult<()> {
    if offline_only {
        return Err(OcrError::OfflineModeEnabled);
    }

    // Validate all resolved URLs before touching the filesystem or acquiring locks.
    let mut resolved_urls = Vec::with_capacity(specs.len());
    for spec in specs {
        resolved_urls.push(resolve_file_url(spec, mirror_base_url)?);
    }

    let _lock = acquire_models_lock(models_dir)?;

    for (spec, url) in specs.iter().zip(resolved_urls.iter()) {
        let dst_path = models_dir.join(spec.rel_path);
        if is_file_verified(&dst_path, spec) {
            debug!(
                file = spec.rel_path,
                "Skipping already-verified OCR model file"
            );
            continue;
        }

        let max_usize =
            usize::try_from(spec.max_bytes).map_err(|_| OcrError::ModelFileTooLarge {
                path: dst_path.clone(),
                len: spec.max_bytes,
                max: usize::MAX as u64,
            })?;
        let (parent, name) = target_parent_and_name(&dst_path)?;
        let (mut temp_file, mut guard) = create_secure_temp_file(parent, name)?;
        let safe_url = sanitize_url_for_error(url);

        let mut hasher = Sha256::new();
        let mut downloaded = 0u64;
        transport.fetch_to_writer(url, max_usize, &mut |chunk| {
            let next_total = downloaded.saturating_add(chunk.len() as u64);
            if next_total > spec.max_bytes {
                return Err(OcrError::DownloadFailed {
                    url: safe_url.clone(),
                    reason: format!(
                        "streamed payload exceeds maximum allowed size ({} bytes)",
                        spec.max_bytes
                    ),
                });
            }
            temp_file
                .write_all(chunk)
                .map_err(|err| io_err(&guard.path, &err))?;
            hasher.update(chunk);
            downloaded = next_total;
            on_progress(spec.rel_path, downloaded, spec.exact_bytes);
            Ok(())
        })?;

        temp_file.flush().map_err(|err| io_err(&guard.path, &err))?;
        temp_file
            .sync_all()
            .map_err(|err| io_err(&guard.path, &err))?;
        drop(temp_file);

        let actual_sha = format_sha256_hex(hasher.finalize());
        if actual_sha != spec.sha256 {
            return Err(OcrError::ChecksumMismatch {
                file: spec.rel_path.to_string(),
                expected: spec.sha256.to_string(),
                actual: actual_sha,
            });
        }

        fs::rename(&guard.path, &dst_path).map_err(|err| io_err(&dst_path, &err))?;
        guard.disarm();
    }

    Ok(())
}

/// Installs model files from a local directory into `dst_dir` atomically.
pub fn install_from_dir(src_dir: &Path, dst_dir: &Path, skip_verify: bool) -> OcrResult<()> {
    install_from_dir_with_limits(
        src_dir,
        dst_dir,
        &PPOCR_V5_CYRILLIC,
        skip_verify,
        MAX_CUSTOM_ONNX_BYTES,
        MAX_CONFIG_YAML_BYTES,
    )
}

pub(crate) fn install_from_dir_with_limits(
    src_dir: &Path,
    dst_dir: &Path,
    specs: &[ModelFileSpec],
    skip_verify: bool,
    custom_onnx_max_bytes: u64,
    config_yaml_max_bytes: u64,
) -> OcrResult<()> {
    // Pre-validate every source file before creating dst_dir or staging temp files.
    for spec in specs {
        let src_path = src_dir.join(spec.rel_path);
        let meta = match fs::metadata(&src_path) {
            Ok(m) => m,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                return Err(OcrError::ModelsMissing {
                    dir: src_dir.to_path_buf(),
                });
            }
            Err(err) => return Err(io_err(&src_path, &err)),
        };
        if !meta.is_file() {
            return Err(OcrError::InstallIo {
                path: src_path,
                reason: "source path is not a regular file".to_string(),
            });
        }
        let max_bytes = install_limit_for_spec(
            spec,
            skip_verify,
            custom_onnx_max_bytes,
            config_yaml_max_bytes,
        );
        if meta.len() > max_bytes {
            return Err(OcrError::ModelFileTooLarge {
                path: src_path,
                len: meta.len(),
                max: max_bytes,
            });
        }
        if skip_verify && meta.len() == 0 {
            return Err(OcrError::InstallIo {
                path: src_path,
                reason: "source model file is empty".to_string(),
            });
        }
    }

    let _lock = acquire_models_lock(dst_dir)?;
    let mut staged: Vec<(PathBuf, TempFileGuard)> = Vec::with_capacity(specs.len());
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];

    for spec in specs {
        let src_path = src_dir.join(spec.rel_path);
        let dst_path = dst_dir.join(spec.rel_path);
        let max_bytes = install_limit_for_spec(
            spec,
            skip_verify,
            custom_onnx_max_bytes,
            config_yaml_max_bytes,
        );

        let src_file = File::open(&src_path).map_err(|err| io_err(&src_path, &err))?;
        let src_meta = src_file.metadata().map_err(|err| io_err(&src_path, &err))?;
        if !src_meta.is_file() {
            return Err(OcrError::InstallIo {
                path: src_path,
                reason: "source path is not a regular file".to_string(),
            });
        }
        if src_meta.len() > max_bytes {
            return Err(OcrError::ModelFileTooLarge {
                path: src_path,
                len: src_meta.len(),
                max: max_bytes,
            });
        }

        let (parent, name) = target_parent_and_name(&dst_path)?;
        let (mut temp_file, guard) = create_secure_temp_file(parent, name)?;

        let mut bounded = src_file.take(max_bytes.saturating_add(1));
        let mut hasher = Sha256::new();
        let mut copied = 0u64;
        loop {
            let read_n = match bounded.read(&mut buf) {
                Ok(n) => n,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(io_err(&src_path, &err)),
            };
            if read_n == 0 {
                break;
            }
            copied = copied.saturating_add(read_n as u64);
            if copied > max_bytes {
                return Err(OcrError::ModelFileTooLarge {
                    path: src_path,
                    len: copied,
                    max: max_bytes,
                });
            }
            let Some(chunk) = buf.get(..read_n) else {
                return Err(OcrError::InstallIo {
                    path: src_path,
                    reason: "internal buffer boundary mismatch while copying".to_string(),
                });
            };
            temp_file
                .write_all(chunk)
                .map_err(|err| io_err(&guard.path, &err))?;
            if !skip_verify {
                hasher.update(chunk);
            }
        }

        temp_file.flush().map_err(|err| io_err(&guard.path, &err))?;
        temp_file
            .sync_all()
            .map_err(|err| io_err(&guard.path, &err))?;
        drop(temp_file);

        if skip_verify {
            if copied == 0 {
                return Err(OcrError::InstallIo {
                    path: src_path,
                    reason: "source model file is empty".to_string(),
                });
            }
        } else {
            let actual_sha = format_sha256_hex(hasher.finalize());
            if actual_sha != spec.sha256 {
                return Err(OcrError::ChecksumMismatch {
                    file: spec.rel_path.to_string(),
                    expected: spec.sha256.to_string(),
                    actual: actual_sha,
                });
            }
        }

        staged.push((dst_path, guard));
    }

    for (dst_path, mut guard) in staged {
        fs::rename(&guard.path, &dst_path).map_err(|err| io_err(&dst_path, &err))?;
        guard.disarm();
    }

    Ok(())
}

/// Inspects `models_dir` for pinned manifest files and optionally verifies SHA-256 digests.
#[must_use]
pub fn inspect_models(models_dir: &Path, verify_checksums: bool) -> ModelStatusReport {
    inspect_models_with_specs(models_dir, &PPOCR_V5_CYRILLIC, verify_checksums)
}

pub(crate) fn inspect_models_with_specs(
    models_dir: &Path,
    specs: &[ModelFileSpec],
    verify_checksums: bool,
) -> ModelStatusReport {
    let mut files = Vec::with_capacity(specs.len());
    for spec in specs {
        let path = models_dir.join(spec.rel_path);
        let meta = fs::metadata(&path).ok().filter(|m| m.is_file());
        let exists = meta.is_some();
        let actual_bytes = meta.as_ref().map(fs::Metadata::len);
        let (actual_sha256, checksum_ok) = if exists && verify_checksums {
            match compute_file_sha256_bounded(&path, inspect_max_bytes_for_spec(spec)) {
                Ok((_, sha)) => {
                    let ok = sha == spec.sha256;
                    (Some(sha), Some(ok))
                }
                Err(_) => (None, Some(false)),
            }
        } else {
            (None, None)
        };

        files.push(ModelFileStatus {
            rel_path: spec.rel_path,
            path,
            exists,
            actual_bytes,
            expected_bytes: spec.exact_bytes,
            expected_sha256: spec.sha256,
            actual_sha256,
            checksum_ok,
        });
    }

    let is_complete = files.iter().all(|f| f.exists);
    let all_verified = verify_checksums
        && files
            .iter()
            .all(|f| f.exists && f.checksum_ok == Some(true));

    ModelStatusReport {
        dir: models_dir.to_path_buf(),
        files,
        is_complete,
        all_verified,
    }
}

/// Removes only manifest-listed model files from `models_dir`.
pub fn remove_models(models_dir: &Path) -> OcrResult<usize> {
    remove_models_with_specs(models_dir, &PPOCR_V5_CYRILLIC)
}

pub(crate) fn remove_models_with_specs(
    models_dir: &Path,
    specs: &[ModelFileSpec],
) -> OcrResult<usize> {
    if !models_dir.exists() {
        return Ok(0);
    }

    // Keep `.download.lock` in place after release to avoid POSIX flock unlink races.
    let _lock = acquire_models_lock(models_dir)?;
    let mut removed = 0usize;
    let mut subdirs = HashSet::new();

    for spec in specs {
        let path = models_dir.join(spec.rel_path);
        if let Some(parent) = path.parent()
            && parent != models_dir
        {
            subdirs.insert(parent.to_path_buf());
        }
        match fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(io_err(&path, &err)),
        }
    }

    // Non-recursive removal cleans empty `det/` and `rec/` subdirectories only.
    for subdir in subdirs {
        let _ = fs::remove_dir(&subdir);
    }

    Ok(removed)
}

#[cfg(test)]
#[path = "download_test.rs"]
mod tests;
