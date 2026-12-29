//! Dictionary loading and greedy CTC decoding for PP-OCRv5 recognition.

use crate::error::{OcrError, OcrResult};
use crate::manifest::MAX_CONFIG_YAML_BYTES;
use crate::preprocess::prepare_rec_tensor;
use image::RgbImage;
use rten::Model;
use rten_tensor::{AsView, Layout, NdTensorView};
use serde::Deserialize;
use std::fs::File;
use std::io::Read;
use std::path::Path;

#[derive(Debug, Deserialize)]
struct RecInferenceConfig {
    #[serde(rename = "PostProcess")]
    post_process: PostProcessConfig,
}

#[derive(Debug, Deserialize)]
struct PostProcessConfig {
    character_dict: Vec<String>,
}

/// Loads the PP-OCRv5 recognition alphabet from `rec/inference.yml` as `[""] + dict + [" "]`.
pub fn load_rec_alphabet(config_path: &Path) -> OcrResult<Vec<String>> {
    let file = File::open(config_path).map_err(|err| OcrError::InstallIo {
        path: config_path.to_path_buf(),
        reason: err.to_string(),
    })?;

    let max_read = MAX_CONFIG_YAML_BYTES.saturating_add(1);
    let mut bytes = Vec::new();
    file.take(max_read)
        .read_to_end(&mut bytes)
        .map_err(|err| OcrError::InstallIo {
            path: config_path.to_path_buf(),
            reason: err.to_string(),
        })?;

    let observed_len = bytes.len() as u64;
    if observed_len > MAX_CONFIG_YAML_BYTES {
        return Err(OcrError::ModelFileTooLarge {
            path: config_path.to_path_buf(),
            len: observed_len,
            max: MAX_CONFIG_YAML_BYTES,
        });
    }

    let parsed: RecInferenceConfig =
        serde_yaml_ng::from_slice(&bytes).map_err(|err| OcrError::ModelConfigInvalid {
            path: config_path.to_path_buf(),
            reason: err.to_string(),
        })?;

    if parsed.post_process.character_dict.is_empty() {
        return Err(OcrError::ModelConfigInvalid {
            path: config_path.to_path_buf(),
            reason: "PostProcess.character_dict must not be empty".to_string(),
        });
    }

    let mut alphabet = Vec::with_capacity(parsed.post_process.character_dict.len() + 2);
    alphabet.push(String::new());
    alphabet.extend(parsed.post_process.character_dict);
    alphabet.push(" ".to_string());
    Ok(alphabet)
}

/// Decodes a `[T, C]` CTC probability matrix greedily, returning `(text, mean_confidence)`.
#[must_use]
pub fn ctc_decode(probs: NdTensorView<'_, f32, 2>, alphabet: &[String]) -> (String, f32) {
    let time_steps = probs.size(0);
    let num_classes = probs.size(1);
    if time_steps == 0 || num_classes == 0 || alphabet.is_empty() {
        return (String::new(), 0.0);
    }

    let mut text = String::new();
    let mut prev_idx: Option<usize> = None;
    let mut score_sum = 0.0_f64;
    let mut char_count = 0_u64;

    for t in 0..time_steps {
        let mut best_idx = 0_usize;
        let mut best_prob = f32::NEG_INFINITY;
        for c in 0..num_classes {
            let Some(&p) = probs.get([t, c]) else {
                continue;
            };
            if p.is_finite() && p > best_prob {
                best_prob = p;
                best_idx = c;
            }
        }
        if !best_prob.is_finite() {
            prev_idx = None;
            continue;
        }

        if best_idx != 0
            && prev_idx != Some(best_idx)
            && let Some(token) = alphabet.get(best_idx)
        {
            text.push_str(token);
            score_sum += f64::from(best_prob);
            char_count = char_count.saturating_add(1);
        }
        prev_idx = Some(best_idx);
    }

    if char_count == 0 {
        return (String::new(), 0.0);
    }

    let mean_conf = (score_sum / char_count as f64) as f32;
    (text, mean_conf)
}

/// Recognizes a single cropped RGB text line and validates the model class count against `alphabet`.
pub fn recognize_line(
    rec_model: &Model,
    alphabet: &[String],
    crop: &RgbImage,
) -> OcrResult<(String, f32)> {
    if crop.width() == 0 || crop.height() == 0 {
        return Err(OcrError::InvalidImage(
            "empty crop passed to text recognizer".to_string(),
        ));
    }

    let (input, _resized_w) = prepare_rec_tensor(crop);
    let output = rec_model
        .run_one(input.view().into(), None)
        .map_err(|err| OcrError::InferenceFailed(format!("recognition model run failed: {err}")))?;

    let view: NdTensorView<'_, f32, 3> = (&output).try_into().map_err(|err| {
        OcrError::InferenceFailed(format!("unexpected recognition output tensor: {err}"))
    })?;

    if view.size(0) != 1 {
        return Err(OcrError::InferenceFailed(format!(
            "unexpected recognition output shape {:?}",
            view.shape()
        )));
    }

    let model_classes = view.size(2);
    if model_classes != alphabet.len() {
        return Err(OcrError::AlphabetMismatch {
            model_classes,
            dict_classes: alphabet.len(),
        });
    }

    let probs = view.slice(0);
    Ok(ctc_decode(probs, alphabet))
}

#[cfg(test)]
#[path = "recognize_test.rs"]
mod tests;
