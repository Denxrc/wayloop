//! High-level local OCR engine combining preprocessing, DBNet detection, CTC recognition, and postprocessing.

use crate::detect::{
    PixelRect, detect_text_boxes, group_boxes_into_lines, merge_close_boxes_on_line,
    should_use_single_line_fallback,
};
use crate::error::{OcrError, OcrResult};
use crate::manifest::{MAX_CONFIG_YAML_BYTES, MAX_CUSTOM_ONNX_BYTES, PPOCR_V5_CYRILLIC};
use crate::postprocess::{assemble_text, normalize_mixed_script_homoglyphs};
use crate::preprocess::{
    DET_BORDER_PAD, decode_png_bounded, flatten_rgba_to_rgb, median_border_rgb, pad_rgb,
};
use crate::recognize::{load_rec_alphabet, recognize_line};
use image::RgbImage;
use rten::Model;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use wayloop_core::OcrConfig;

const DET_MODEL_REL_PATH: &str = "det/inference.onnx";
const REC_MODEL_REL_PATH: &str = "rec/inference.onnx";
const REC_CONFIG_REL_PATH: &str = "rec/inference.yml";

/// Result of a single local OCR recognition pass over a PNG screenshot.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrOutput {
    /// Assembled recognized text (homoglyph-normalized when configured).
    pub text: String,
    /// Number of non-empty visual lines retained after confidence filtering.
    pub line_count: usize,
    /// Mean CTC confidence across retained recognized spans (`0.0` when empty).
    pub mean_confidence: f32,
    /// Number of DBNet boxes detected prior to line grouping, merging, and filtering.
    pub det_boxes: usize,
    /// Whether recognition bypassed empty detection via the single-line fallback.
    pub fallback_used: bool,
}

/// Pure-Rust PP-OCRv5 inference engine backed by `rten`.
#[derive(Debug)]
pub struct OcrEngine {
    det_model: Model,
    rec_model: Model,
    alphabet: Vec<String>,
    max_side_len: u32,
    min_confidence: f32,
    fix_homoglyphs: bool,
}

pub(crate) fn validate_model_files_with_limits(
    models_dir: &Path,
    max_onnx_bytes: u64,
    max_yaml_bytes: u64,
) -> OcrResult<()> {
    for spec in PPOCR_V5_CYRILLIC {
        let path = models_dir.join(spec.rel_path);
        let meta = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                return Err(OcrError::ModelsMissing {
                    dir: models_dir.to_path_buf(),
                });
            }
            Err(err) => {
                return Err(OcrError::InstallIo {
                    path,
                    reason: err.to_string(),
                });
            }
        };

        if !meta.is_file() {
            return Err(OcrError::ModelsMissing {
                dir: models_dir.to_path_buf(),
            });
        }

        let max_bytes = if spec.rel_path.ends_with(".onnx") {
            max_onnx_bytes
        } else {
            max_yaml_bytes
        };

        if meta.len() > max_bytes {
            return Err(OcrError::ModelFileTooLarge {
                path,
                len: meta.len(),
                max: max_bytes,
            });
        }
    }

    Ok(())
}

fn crop_clamped(padded: &RgbImage, rect: PixelRect) -> Option<RgbImage> {
    let (img_w, img_h) = padded.dimensions();
    let x0 = rect.x0.min(img_w);
    let y0 = rect.y0.min(img_h);
    let x1 = rect.x1.min(img_w);
    let y1 = rect.y1.min(img_h);
    let w = x1.saturating_sub(x0);
    let h = y1.saturating_sub(y0);
    if w == 0 || h == 0 {
        return None;
    }
    Some(image::imageops::crop_imm(padded, x0, y0, w, h).to_image())
}

impl OcrEngine {
    /// Validates and loads the PP-OCRv5 detector, recognizer, and dictionary from `models_dir`.
    pub fn load(models_dir: &Path, config: &OcrConfig) -> OcrResult<Self> {
        validate_model_files_with_limits(models_dir, MAX_CUSTOM_ONNX_BYTES, MAX_CONFIG_YAML_BYTES)?;

        let det_path = models_dir.join(DET_MODEL_REL_PATH);
        let rec_path = models_dir.join(REC_MODEL_REL_PATH);
        let rec_cfg_path = models_dir.join(REC_CONFIG_REL_PATH);

        let det_model = Model::load_file(&det_path).map_err(|err| OcrError::ModelLoad {
            path: det_path,
            reason: err.to_string(),
        })?;
        let rec_model = Model::load_file(&rec_path).map_err(|err| OcrError::ModelLoad {
            path: rec_path,
            reason: err.to_string(),
        })?;
        let alphabet = load_rec_alphabet(&rec_cfg_path)?;

        Ok(Self {
            det_model,
            rec_model,
            alphabet,
            max_side_len: config.effective_max_side_len(),
            min_confidence: config.effective_min_confidence(),
            fix_homoglyphs: config.fix_homoglyphs,
        })
    }

    /// Decodes a bounded PNG payload and executes detection, recognition, and text assembly.
    pub fn recognize_png(&self, png_bytes: &[u8]) -> OcrResult<OcrOutput> {
        let rgba = decode_png_bounded(png_bytes)?;
        let (orig_w, orig_h) = rgba.dimensions();
        let bg = median_border_rgb(&rgba);
        let flat = flatten_rgba_to_rgb(&rgba, bg);
        let padded = pad_rgb(&flat, DET_BORDER_PAD, bg);

        let boxes = detect_text_boxes(&self.det_model, &padded, self.max_side_len)?;
        let det_boxes = boxes.len();

        if should_use_single_line_fallback(det_boxes, orig_w, orig_h) {
            let (raw_text, score) = recognize_line(&self.rec_model, &self.alphabet, &flat)?;
            let trimmed = raw_text.trim();
            if trimmed.is_empty() || !score.is_finite() || score < self.min_confidence {
                return Ok(OcrOutput {
                    text: String::new(),
                    line_count: 0,
                    mean_confidence: 0.0,
                    det_boxes: 0,
                    fallback_used: true,
                });
            }

            let text = if self.fix_homoglyphs {
                normalize_mixed_script_homoglyphs(trimmed)
            } else {
                trimmed.to_string()
            };

            return Ok(OcrOutput {
                text,
                line_count: 1,
                mean_confidence: score,
                det_boxes: 0,
                fallback_used: true,
            });
        }

        let grouped_lines = group_boxes_into_lines(boxes);
        let mut assembled_lines = Vec::new();
        let mut conf_sum = 0.0_f64;
        let mut span_count = 0_u64;

        for line in grouped_lines {
            let merged = merge_close_boxes_on_line(line);
            let mut line_spans = Vec::new();

            for text_box in merged {
                let Some(crop) = crop_clamped(&padded, text_box.crop) else {
                    continue;
                };
                let (raw_text, score) = recognize_line(&self.rec_model, &self.alphabet, &crop)?;
                let trimmed = raw_text.trim();
                if trimmed.is_empty() || !score.is_finite() || score < self.min_confidence {
                    continue;
                }
                line_spans.push(trimmed.to_string());
                conf_sum += f64::from(score);
                span_count = span_count.saturating_add(1);
            }

            if !line_spans.is_empty() {
                assembled_lines.push(line_spans);
            }
        }

        let line_count = assembled_lines.len();
        let mut text = assemble_text(&assembled_lines);
        if self.fix_homoglyphs && !text.is_empty() {
            text = normalize_mixed_script_homoglyphs(&text);
        }

        let mean_confidence = if span_count > 0 {
            (conf_sum / span_count as f64) as f32
        } else {
            0.0
        };

        Ok(OcrOutput {
            text,
            line_count,
            mean_confidence,
            det_boxes,
            fallback_used: false,
        })
    }
}

#[cfg(test)]
#[path = "engine_test.rs"]
mod tests;
