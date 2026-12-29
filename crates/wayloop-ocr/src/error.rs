//! Typed error definitions for `wayloop-ocr`.

use std::path::PathBuf;
use thiserror::Error;

/// Error types for local OCR model management, preprocessing, and inference.
#[derive(Debug, Error)]
pub enum OcrError {
    /// Required model files are missing from the configured directory.
    #[error("OCR models are missing in '{dir}'")]
    ModelsMissing {
        /// Resolved models directory path.
        dir: PathBuf,
    },

    /// A model or config file exceeded its configured safety size limit.
    #[error("OCR model file '{path}' ({len} bytes) exceeds limit ({max} bytes)")]
    ModelFileTooLarge {
        /// Path of the offending file.
        path: PathBuf,
        /// Observed size in bytes.
        len: u64,
        /// Maximum allowed size in bytes.
        max: u64,
    },

    /// Loading an ONNX model graph with `rten` failed.
    #[error("Failed to load OCR model '{path}': {reason}")]
    ModelLoad {
        /// Path to the `.onnx` model file.
        path: PathBuf,
        /// Error detail returned by the loader.
        reason: String,
    },

    /// Parsing or validating `inference.yml` failed.
    #[error("Invalid OCR model configuration '{path}': {reason}")]
    ModelConfigInvalid {
        /// Path to the YAML config file.
        path: PathBuf,
        /// Validation or parse failure reason.
        reason: String,
    },

    /// Recognizer output dimension does not match the dictionary alphabet length.
    #[error(
        "OCR alphabet mismatch: model outputs {model_classes} classes, dictionary provides {dict_classes}"
    )]
    AlphabetMismatch {
        /// Number of classes emitted by the recognizer model.
        model_classes: usize,
        /// Number of classes constructed from `character_dict` plus blank and space.
        dict_classes: usize,
    },

    /// Input image bytes failed validation or decompression limits.
    #[error("Invalid image for OCR: {0}")]
    InvalidImage(String),

    /// Executing OCR inference failed.
    #[error("OCR inference failed: {0}")]
    InferenceFailed(String),

    /// Model downloads are forbidden because `security.offline_only` is enabled.
    #[error("OCR model download blocked because security.offline_only is enabled")]
    OfflineModeEnabled,

    /// User-configured mirror URL failed HTTPS/userinfo/query validation.
    #[error("Invalid OCR mirror URL '{url}': {reason}")]
    InvalidMirrorUrl {
        /// Sanitized mirror URL.
        url: String,
        /// Validation failure reason.
        reason: String,
    },

    /// Fetching a model file over HTTPS failed.
    #[error("Failed to download OCR model from '{url}': {reason}")]
    DownloadFailed {
        /// Sanitized URL without userinfo, query parameters, or fragments.
        url: String,
        /// Transport or limit failure reason.
        reason: String,
    },

    /// Downloaded or installed file did not match the pinned SHA-256 digest.
    #[error("SHA-256 mismatch for OCR model file '{file}': expected {expected}, got {actual}")]
    ChecksumMismatch {
        /// Relative manifest path of the file.
        file: String,
        /// Expected lowercase hex SHA-256 digest.
        expected: String,
        /// Computed lowercase hex SHA-256 digest.
        actual: String,
    },

    /// Filesystem operation failed while locking, installing, or removing models.
    #[error("OCR model filesystem operation failed for '{path}': {reason}")]
    InstallIo {
        /// Target filesystem path.
        path: PathBuf,
        /// OS or I/O error detail.
        reason: String,
    },

    /// Another process currently holds the exclusive models directory lock.
    #[error("OCR models directory is locked by another operation: '{path}'")]
    LockBusy {
        /// Path to the `.download.lock` file.
        path: PathBuf,
    },
}

/// Convenience result alias for `wayloop-ocr`.
pub type OcrResult<T> = Result<T, OcrError>;
