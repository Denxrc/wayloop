//! Unit tests for `wayloop::ocr_cli`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use wayloop_core::{Config, ResolvedLanguage, get_messages};

#[test]
fn test_is_ocr_worker_invocation_cases() {
    let to_args = |items: &[&str]| items.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    assert!(is_ocr_worker_invocation(&to_args(&["wayloop", "__ocr"])));
    assert!(is_ocr_worker_invocation(&to_args(&[
        "/usr/bin/wayloop",
        "__ocr",
        "--models-dir",
        "/tmp/models"
    ])));
    assert!(!is_ocr_worker_invocation(&to_args(&[])));
    assert!(!is_ocr_worker_invocation(&to_args(&["wayloop"])));
    assert!(!is_ocr_worker_invocation(&to_args(&["wayloop", "ocr"])));
    assert!(!is_ocr_worker_invocation(&to_args(&[
        "wayloop",
        "__ocr_extra"
    ])));
    assert!(!is_ocr_worker_invocation(&to_args(&[
        "wayloop", "capture", "__ocr"
    ])));
    assert!(!is_ocr_worker_invocation(&to_args(&[
        "wayloop", "--", "__ocr"
    ])));
}

#[cfg(not(feature = "local-ocr"))]
#[test]
fn test_disabled_feature_returns_localized_error() {
    use crate::cli::OcrCommands;

    let cfg = Config::default();
    let en = get_messages(ResolvedLanguage::En);
    let ru = get_messages(ResolvedLanguage::Ru);

    let err_en = run_ocr_command(
        OcrArgs {
            action: OcrCommands::Status { verify: false },
        },
        &cfg,
        en,
    )
    .expect_err("ocr command must fail when local-ocr feature is disabled");
    assert_eq!(err_en.to_string(), en.ocr_feature_disabled);

    let err_ru = run_ocr_worker(
        OcrWorkerArgs {
            models_dir: None,
            max_side_len: None,
            min_confidence: None,
            fix_homoglyphs: None,
            max_input_bytes: None,
        },
        Some(&cfg),
        ru,
    )
    .expect_err("ocr worker must fail when local-ocr feature is disabled");
    assert_eq!(err_ru.to_string(), ru.ocr_feature_disabled);
}

#[cfg(feature = "local-ocr")]
mod local_ocr_tests {
    use super::*;
    use std::fs;
    use std::io::Cursor;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use wayloop_core::PNG_MAGIC;
    use wayloop_ocr::ModelFileStatus;

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "wayloop_ocr_cli_test_{}_{}_{}",
                std::process::id(),
                label,
                seq
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn minimal_png_header_payload() -> Vec<u8> {
        let mut buf = Vec::from(PNG_MAGIC);
        buf.extend_from_slice(&[0u8; 16]);
        buf
    }

    fn populate_dummy_models(dir: &Path) {
        for rel in [
            "det/inference.onnx",
            "det/inference.yml",
            "rec/inference.onnx",
            "rec/inference.yml",
        ] {
            let full = dir.join(rel);
            let parent = full.parent().expect("model file has parent");
            fs::create_dir_all(parent).expect("create model subdir");
            fs::write(&full, b"dummy").expect("write dummy model file");
        }
    }

    fn sample_report(dir: &Path, exists: bool, checksum_ok: Option<bool>) -> ModelStatusReport {
        let files = vec![ModelFileStatus {
            rel_path: "det/inference.onnx",
            path: dir.join("det/inference.onnx"),
            exists,
            actual_bytes: exists.then_some(123),
            expected_bytes: 123,
            expected_sha256: "abc",
            actual_sha256: checksum_ok.map(|_| "abc".to_string()),
            checksum_ok,
        }];
        let is_complete = files.iter().all(|f| f.exists);
        let all_verified = checksum_ok == Some(true) && is_complete;
        ModelStatusReport {
            dir: dir.to_path_buf(),
            files,
            is_complete,
            all_verified,
        }
    }

    #[test]
    fn test_worker_response_json_round_trip() {
        let cases = [
            (
                OcrWorkerResponse::Ok {
                    text: "Hello Привет".to_string(),
                    line_count: 2,
                    mean_confidence: 0.9375,
                },
                "\"status\":\"ok\"",
            ),
            (OcrWorkerResponse::Empty, "\"status\":\"empty\""),
            (
                OcrWorkerResponse::Error {
                    kind: OcrWorkerErrorKind::ModelsMissing,
                    detail: "models missing".to_string(),
                },
                "\"kind\":\"models_missing\"",
            ),
            (
                OcrWorkerResponse::Error {
                    kind: OcrWorkerErrorKind::PayloadTooLarge,
                    detail: "too large".to_string(),
                },
                "\"kind\":\"payload_too_large\"",
            ),
            (
                OcrWorkerResponse::Error {
                    kind: OcrWorkerErrorKind::InvalidImage,
                    detail: "bad png".to_string(),
                },
                "\"kind\":\"invalid_image\"",
            ),
            (
                OcrWorkerResponse::Error {
                    kind: OcrWorkerErrorKind::ModelLoad,
                    detail: "load failed".to_string(),
                },
                "\"kind\":\"model_load\"",
            ),
            (
                OcrWorkerResponse::Error {
                    kind: OcrWorkerErrorKind::InferenceFailed,
                    detail: "infer failed".to_string(),
                },
                "\"kind\":\"inference_failed\"",
            ),
        ];

        for (expected, needle) in cases {
            let encoded = serde_json::to_string(&expected).expect("serialize worker response");
            assert!(
                encoded.contains(needle),
                "expected '{encoded}' to contain '{needle}'"
            );
            let decoded: OcrWorkerResponse =
                serde_json::from_str(&encoded).expect("deserialize worker response");
            assert_eq!(decoded, expected);
        }
    }

    #[test]
    fn test_run_ocr_worker_from_reader_rejects_empty_oversized_and_bad_png() {
        let tmp = TempDir::new("reject");
        let cfg = OcrConfig::default();

        // Empty input
        let mut out = Vec::new();
        let resp = run_ocr_worker_from_reader(
            Cursor::new(Vec::<u8>::new()),
            &mut out,
            &tmp.path,
            &cfg,
            64,
        )
        .expect("empty input yields structured JSON");
        let parsed: OcrWorkerResponse =
            serde_json::from_slice(out.trim_ascii()).expect("valid JSON on stdout");
        assert_eq!(resp, parsed);
        assert!(matches!(
            parsed,
            OcrWorkerResponse::Error {
                kind: OcrWorkerErrorKind::InvalidImage,
                ..
            }
        ));

        // Oversized input
        let mut out = Vec::new();
        let oversized = vec![0x89_u8; 65];
        let resp =
            run_ocr_worker_from_reader(Cursor::new(oversized), &mut out, &tmp.path, &cfg, 64)
                .expect("oversized input yields structured JSON");
        let parsed: OcrWorkerResponse =
            serde_json::from_slice(out.trim_ascii()).expect("valid JSON on stdout");
        assert_eq!(resp, parsed);
        assert!(matches!(
            parsed,
            OcrWorkerResponse::Error {
                kind: OcrWorkerErrorKind::PayloadTooLarge,
                ..
            }
        ));

        // Invalid PNG magic header
        let mut out = Vec::new();
        let bad_png = b"not a valid png payload".to_vec();
        let resp = run_ocr_worker_from_reader(Cursor::new(bad_png), &mut out, &tmp.path, &cfg, 64)
            .expect("bad png yields structured JSON");
        let parsed: OcrWorkerResponse =
            serde_json::from_slice(out.trim_ascii()).expect("valid JSON on stdout");
        assert_eq!(resp, parsed);
        assert!(matches!(
            parsed,
            OcrWorkerResponse::Error {
                kind: OcrWorkerErrorKind::InvalidImage,
                ..
            }
        ));
    }

    #[test]
    fn test_run_ocr_worker_missing_models_returns_models_missing_json() {
        let tmp = TempDir::new("missing_models");
        let cfg = OcrConfig::default();
        let payload = minimal_png_header_payload();
        let mut out = Vec::new();

        let resp =
            run_ocr_worker_from_reader(Cursor::new(payload), &mut out, &tmp.path, &cfg, 1024)
                .expect("missing models yields structured JSON");
        let parsed: OcrWorkerResponse =
            serde_json::from_slice(out.trim_ascii()).expect("valid JSON on stdout");
        assert_eq!(resp, parsed);
        assert!(matches!(
            parsed,
            OcrWorkerResponse::Error {
                kind: OcrWorkerErrorKind::ModelsMissing,
                ..
            }
        ));
    }

    #[test]
    fn test_ocr_status_exit_code_semantics() {
        let empty = TempDir::new("status_empty");
        let populated = TempDir::new("status_populated");
        populate_dummy_models(&populated.path);

        let en = get_messages(ResolvedLanguage::En);
        let mut empty_cfg = Config::default();
        empty_cfg.ocr.models_dir = empty.path.display().to_string();

        let err_empty = run_ocr_command(
            OcrArgs {
                action: OcrCommands::Status { verify: false },
            },
            &empty_cfg,
            en,
        )
        .expect_err("empty models dir must return non-zero error");
        assert_eq!(err_empty.to_string(), en.ocr_models_missing);

        let mut pop_cfg = Config::default();
        pop_cfg.ocr.models_dir = populated.path.display().to_string();

        run_ocr_command(
            OcrArgs {
                action: OcrCommands::Status { verify: false },
            },
            &pop_cfg,
            en,
        )
        .expect("populated models dir without --verify must succeed");

        let err_bad_sha = run_ocr_command(
            OcrArgs {
                action: OcrCommands::Status { verify: true },
            },
            &pop_cfg,
            en,
        )
        .expect_err("dummy files must fail --verify checksum check");
        assert_eq!(err_bad_sha.to_string(), en.ocr_checksum_failed);

        // Verify positive --verify semantics via ModelStatusReport helper without real 13 MiB weights.
        let verified_report = sample_report(&populated.path, true, Some(true));
        let mut out = Vec::new();
        assert!(
            write_status_report(&verified_report, true, en, &mut out)
                .expect("write verified status report")
        );
        let text = String::from_utf8(out).expect("utf-8 status report");
        assert!(text.contains("SHA256_OK"));
        assert!(text.contains(en.ocr_models_ready));

        let mismatch_report = sample_report(&populated.path, true, Some(false));
        let mut out = Vec::new();
        assert!(
            !write_status_report(&mismatch_report, true, en, &mut out)
                .expect("write mismatch status report")
        );
        let text = String::from_utf8(out).expect("utf-8 status report");
        assert!(text.contains("SHA256_FAIL"));

        let present_report = sample_report(&populated.path, true, None);
        let mut out = Vec::new();
        assert!(
            write_status_report(&present_report, false, en, &mut out)
                .expect("write unverified status report")
        );
        let text = String::from_utf8(out).expect("utf-8 status report");
        assert!(text.contains("PRESENT"));
        assert!(text.contains(en.ocr_models_present));
        assert!(!text.contains(en.ocr_models_ready));
    }

    #[test]
    fn test_ocr_download_respects_offline_only() {
        let tmp = TempDir::new("offline");
        let en = get_messages(ResolvedLanguage::En);
        let mut cfg = Config::default();
        cfg.ocr.models_dir = tmp.path.display().to_string();
        cfg.security.offline_only = true;

        let err = run_ocr_command(
            OcrArgs {
                action: OcrCommands::Download { mirror: None },
            },
            &cfg,
            en,
        )
        .expect_err("offline_only must block download");
        assert_eq!(err.to_string(), en.ocr_offline_blocked);
    }

    #[test]
    fn test_ocr_remove_cleans_manifest_files() {
        let tmp = TempDir::new("remove");
        populate_dummy_models(&tmp.path);
        let en = get_messages(ResolvedLanguage::En);
        let mut cfg = Config::default();
        cfg.ocr.models_dir = tmp.path.display().to_string();

        run_ocr_command(
            OcrArgs {
                action: OcrCommands::Remove,
            },
            &cfg,
            en,
        )
        .expect("remove must succeed");
        assert!(!tmp.path.join("det/inference.onnx").exists());
        assert!(!tmp.path.join("rec/inference.yml").exists());
    }
}
