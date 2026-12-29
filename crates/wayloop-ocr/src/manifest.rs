//! Pinned PP-OCRv5 model manifest and strict URL resolution.

use crate::download::{is_https_url, sanitize_url_for_error};
use crate::error::{OcrError, OcrResult};

/// Maximum allowed size for a custom ONNX model installed with `--skip-verify` (64 MiB).
pub const MAX_CUSTOM_ONNX_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum allowed size for a model YAML configuration file (1 MiB).
pub const MAX_CONFIG_YAML_BYTES: u64 = 1024 * 1024;

/// Metadata and integrity pins for a single OCR model artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelFileSpec {
    /// Relative destination path under the configured models directory.
    pub rel_path: &'static str,
    /// Upstream Hugging Face repository identifier (`owner/name`).
    pub repo: &'static str,
    /// Exact pinned upstream Git commit SHA.
    pub commit: &'static str,
    /// Expected exact size in bytes for the pinned artifact.
    pub exact_bytes: u64,
    /// Maximum allowed download size in bytes for the pinned artifact.
    pub max_bytes: u64,
    /// Expected lowercase hex SHA-256 digest.
    pub sha256: &'static str,
}

impl ModelFileSpec {
    /// Returns the filename component within the upstream Hugging Face repository.
    #[must_use]
    pub fn repo_file(&self) -> &str {
        match self.rel_path.rsplit_once('/') {
            Some((_, file)) => file,
            None => self.rel_path,
        }
    }
}

/// Pinned PaddleOCR PP-OCRv5 Cyrillic/Latin mobile detection and recognition models.
pub const PPOCR_V5_CYRILLIC: [ModelFileSpec; 4] = [
    ModelFileSpec {
        rel_path: "det/inference.onnx",
        repo: "PaddlePaddle/PP-OCRv5_mobile_det_onnx",
        commit: "e6f4fa85f00e168c862bc462aebca69eef9b3d3d",
        exact_bytes: 4_826_518,
        max_bytes: 33_554_432,
        sha256: "a431985659dc921974177a95adcfbb90fd9e51989a5e04d70d0b75f597b6e61d",
    },
    ModelFileSpec {
        rel_path: "det/inference.yml",
        repo: "PaddlePaddle/PP-OCRv5_mobile_det_onnx",
        commit: "e6f4fa85f00e168c862bc462aebca69eef9b3d3d",
        exact_bytes: 903,
        max_bytes: 1_048_576,
        sha256: "98069072e1b6b37d727fd9d9f11725faa46d6ea0de012f2ed26caea011c37699",
    },
    ModelFileSpec {
        rel_path: "rec/inference.onnx",
        repo: "PaddlePaddle/cyrillic_PP-OCRv5_mobile_rec_onnx",
        commit: "2cef88145434beb8afa9dd82d77d799eb1ad7b29",
        exact_bytes: 8_048_799,
        max_bytes: 33_554_432,
        sha256: "5371ee1ddaa7983cc62d0818d99e982b6804638c85e4f960d59a574094e172e5",
    },
    ModelFileSpec {
        rel_path: "rec/inference.yml",
        repo: "PaddlePaddle/cyrillic_PP-OCRv5_mobile_rec_onnx",
        commit: "2cef88145434beb8afa9dd82d77d799eb1ad7b29",
        exact_bytes: 6_991,
        max_bytes: 1_048_576,
        sha256: "5c76cc91fa98410178a09f498db10050d0ec1634a660053d3005ab7be581f501",
    },
];

fn invalid_mirror(raw: &str, reason: &str) -> OcrError {
    OcrError::InvalidMirrorUrl {
        url: sanitize_url_for_error(raw),
        reason: reason.to_string(),
    }
}

/// Resolves the download URL for `spec`, optionally overriding with a validated HTTPS mirror.
pub fn resolve_file_url(spec: &ModelFileSpec, mirror_base_url: &str) -> OcrResult<String> {
    let trimmed = mirror_base_url.trim();
    if trimmed.is_empty() {
        return Ok(format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            spec.repo,
            spec.commit,
            spec.repo_file()
        ));
    }

    if trimmed
        .chars()
        .any(|c| c.is_control() || c.is_ascii_whitespace())
    {
        return Err(invalid_mirror(
            trimmed,
            "mirror URL must not contain whitespace or control characters",
        ));
    }

    if !is_https_url(trimmed) {
        return Err(invalid_mirror(trimmed, "mirror URL must use https://"));
    }

    if trimmed.contains('?') || trimmed.contains('#') {
        return Err(invalid_mirror(
            trimmed,
            "mirror URL must not contain query parameters or fragments",
        ));
    }

    let Some((_, after_scheme)) = trimmed.split_once("://") else {
        return Err(invalid_mirror(trimmed, "mirror URL is missing scheme"));
    };
    let authority = after_scheme.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err(invalid_mirror(trimmed, "mirror URL is missing host"));
    }
    if authority.contains('@') {
        return Err(invalid_mirror(
            trimmed,
            "mirror URL must not contain embedded userinfo",
        ));
    }

    let base = trimmed.trim_end_matches('/');
    Ok(format!("{base}/{}", spec.rel_path))
}

#[cfg(test)]
#[path = "manifest_test.rs"]
mod tests;
