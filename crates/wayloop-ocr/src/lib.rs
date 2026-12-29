//! Pure-Rust local OCR crate powered by `rten` and pinned PP-OCRv5 models.

#![forbid(unsafe_code)]

pub mod download;
pub mod error;
pub mod manifest;
pub mod postprocess;
pub mod preprocess;

pub use download::{
    HttpModelTransport, ModelFileStatus, ModelStatusReport, ModelTransport, download_models,
    inspect_models, install_from_dir, remove_models, sanitize_url_for_error,
};
pub use error::{OcrError, OcrResult};
pub use manifest::{
    MAX_CONFIG_YAML_BYTES, MAX_CUSTOM_ONNX_BYTES, ModelFileSpec, PPOCR_V5_CYRILLIC,
    resolve_file_url,
};
pub use postprocess::{assemble_text, normalize_mixed_script_homoglyphs};
pub use preprocess::{
    DET_BORDER_PAD, MAX_IMAGE_PIXELS, REC_INPUT_HEIGHT, REC_MAX_INPUT_WIDTH, REC_MIN_INPUT_WIDTH,
    decode_png_bounded, flatten_rgba_to_rgb, median_border_rgb, pad_rgb, prepare_det_tensor,
    prepare_rec_tensor,
};
