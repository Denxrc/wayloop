#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::error::OcrError;
use rten_tensor::NdTensor;
use std::fs;
use tempfile::TempDir;

#[test]
fn test_load_rec_alphabet_adds_blank_and_space() {
    let dir = TempDir::new().unwrap();
    let cfg_path = dir.path().join("inference.yml");
    fs::write(
        &cfg_path,
        "PostProcess:\n  name: CTCLabelDecode\n  character_dict:\n    - \"a\"\n    - \"Б\"\n    - \"!\"\n",
    )
    .unwrap();

    let alphabet = load_rec_alphabet(&cfg_path).unwrap();
    assert_eq!(alphabet, vec!["", "a", "Б", "!", " "]);

    let malformed_path = dir.path().join("bad.yml");
    fs::write(&malformed_path, "PostProcess: [unclosed").unwrap();
    let err = load_rec_alphabet(&malformed_path).unwrap_err();
    assert!(
        matches!(err, OcrError::ModelConfigInvalid { .. }),
        "expected ModelConfigInvalid, got {err:?}"
    );

    let missing_dict_path = dir.path().join("missing_dict.yml");
    fs::write(&missing_dict_path, "Global:\n  use_gpu: false\n").unwrap();
    let err = load_rec_alphabet(&missing_dict_path).unwrap_err();
    assert!(
        matches!(err, OcrError::ModelConfigInvalid { .. }),
        "expected ModelConfigInvalid, got {err:?}"
    );

    let empty_dict_path = dir.path().join("empty_dict.yml");
    fs::write(&empty_dict_path, "PostProcess:\n  character_dict: []\n").unwrap();
    let err = load_rec_alphabet(&empty_dict_path).unwrap_err();
    assert!(
        matches!(err, OcrError::ModelConfigInvalid { .. }),
        "expected ModelConfigInvalid, got {err:?}"
    );
}

#[test]
fn test_ctc_decode_collapses_repeats_and_blanks() {
    let alphabet = vec![
        "".to_string(),
        "a".to_string(),
        "b".to_string(),
        " ".to_string(),
    ];
    // Sequence of winners: [0, 1, 1, 0, 1, 2, 2, 3, 1, 0] -> "aab a"
    let winners: &[(usize, f32)] = &[
        (0, 0.99),
        (1, 0.80),
        (1, 0.60),
        (0, 0.95),
        (1, 0.90),
        (2, 0.70),
        (2, 0.50),
        (3, 1.00),
        (1, 0.60),
        (0, 0.90),
    ];
    let mut probs = NdTensor::<f32, 2>::zeros([winners.len(), alphabet.len()]);
    for (t, &(cls, prob)) in winners.iter().enumerate() {
        probs[[t, cls]] = prob;
    }

    let (text, mean_conf) = ctc_decode(probs.view(), &alphabet);
    assert_eq!(text, "aab a");
    let expected_mean = (0.80 + 0.90 + 0.70 + 1.00 + 0.60) / 5.0;
    assert!((mean_conf - expected_mean).abs() < 1e-5);

    // Empty timesteps
    let empty = NdTensor::<f32, 2>::zeros([0, alphabet.len()]);
    assert_eq!(ctc_decode(empty.view(), &alphabet), (String::new(), 0.0));

    // All-blank timesteps
    let mut all_blank = NdTensor::<f32, 2>::zeros([5, alphabet.len()]);
    for t in 0..5 {
        all_blank[[t, 0]] = 0.99;
    }
    assert_eq!(
        ctc_decode(all_blank.view(), &alphabet),
        (String::new(), 0.0)
    );

    // Non-finite row should be skipped safely without panicking
    let mut with_nan = NdTensor::<f32, 2>::zeros([3, alphabet.len()]);
    with_nan[[0, 1]] = 0.85;
    for c in 0..alphabet.len() {
        with_nan[[1, c]] = f32::NAN;
    }
    with_nan[[2, 1]] = 0.75;
    let (nan_text, nan_conf) = ctc_decode(with_nan.view(), &alphabet);
    assert_eq!(nan_text, "aa");
    assert!((nan_conf - 0.80).abs() < 1e-5);
}
