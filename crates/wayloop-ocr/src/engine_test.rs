#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::error::OcrError;
use crate::manifest::PPOCR_V5_CYRILLIC;
use std::fs;
use tempfile::TempDir;
use wayloop_core::OcrConfig;

fn write_stub_models(dir: &Path) {
    for spec in PPOCR_V5_CYRILLIC {
        let path = dir.join(spec.rel_path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"stub").unwrap();
    }
}

#[test]
fn test_engine_load_missing_models_returns_models_missing() {
    let dir = TempDir::new().unwrap();
    let cfg = OcrConfig::default();

    let err = OcrEngine::load(dir.path(), &cfg).unwrap_err();
    match err {
        OcrError::ModelsMissing { dir: missing_dir } => assert_eq!(missing_dir, dir.path()),
        other => panic!("expected ModelsMissing, got {other:?}"),
    }

    // Remove one file from an otherwise populated directory
    write_stub_models(dir.path());
    fs::remove_file(dir.path().join("rec/inference.yml")).unwrap();
    let err = OcrEngine::load(dir.path(), &cfg).unwrap_err();
    assert!(matches!(err, OcrError::ModelsMissing { .. }));

    // Replace a model file with a directory
    fs::create_dir_all(dir.path().join("rec/inference.yml")).unwrap();
    let err = OcrEngine::load(dir.path(), &cfg).unwrap_err();
    assert!(matches!(err, OcrError::ModelsMissing { .. }));

    // All 4 files present as regular files, but invalid ONNX bytes yield ModelLoad
    fs::remove_dir_all(dir.path().join("rec/inference.yml")).unwrap();
    fs::write(dir.path().join("rec/inference.yml"), b"stub").unwrap();
    let err = OcrEngine::load(dir.path(), &cfg).unwrap_err();
    match err {
        OcrError::ModelLoad { path, .. } => assert_eq!(path, dir.path().join("det/inference.onnx")),
        other => panic!("expected ModelLoad, got {other:?}"),
    }
}

#[test]
fn test_engine_load_rejects_oversized_onnx_and_yml() {
    let dir = TempDir::new().unwrap();
    write_stub_models(dir.path());

    // All stub files (4 bytes each) fit within limits
    assert!(validate_model_files_with_limits(dir.path(), 16, 8).is_ok());

    // Oversized ONNX file
    let det_onnx = dir.path().join("det/inference.onnx");
    fs::write(&det_onnx, [0_u8; 17]).unwrap();
    let err = validate_model_files_with_limits(dir.path(), 16, 8).unwrap_err();
    match err {
        OcrError::ModelFileTooLarge { path, len, max } => {
            assert_eq!(path, det_onnx);
            assert_eq!(len, 17);
            assert_eq!(max, 16);
        }
        other => panic!("expected ModelFileTooLarge for ONNX, got {other:?}"),
    }

    // Restore ONNX, make YAML oversized
    fs::write(&det_onnx, b"stub").unwrap();
    let rec_yml = dir.path().join("rec/inference.yml");
    fs::write(&rec_yml, [b'a'; 9]).unwrap();
    let err = validate_model_files_with_limits(dir.path(), 16, 8).unwrap_err();
    match err {
        OcrError::ModelFileTooLarge { path, len, max } => {
            assert_eq!(path, rec_yml);
            assert_eq!(len, 9);
            assert_eq!(max, 8);
        }
        other => panic!("expected ModelFileTooLarge for YAML, got {other:?}"),
    }
}
