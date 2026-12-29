//! Pure-Rust local OCR crate powered by `rten` and pinned PP-OCRv5 models.

#![forbid(unsafe_code)]

pub mod download;
pub mod error;
pub mod manifest;

pub use download::{
    HttpModelTransport, ModelFileStatus, ModelStatusReport, ModelTransport, download_models,
    inspect_models, install_from_dir, remove_models, sanitize_url_for_error,
};
pub use error::{OcrError, OcrResult};
pub use manifest::{
    MAX_CONFIG_YAML_BYTES, MAX_CUSTOM_ONNX_BYTES, ModelFileSpec, PPOCR_V5_CYRILLIC,
    resolve_file_url,
};
