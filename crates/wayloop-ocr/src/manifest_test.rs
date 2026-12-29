#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::error::OcrError;

#[test]
fn test_manifest_constants_and_pins() {
    assert_eq!(MAX_CUSTOM_ONNX_BYTES, 64 * 1024 * 1024);
    assert_eq!(MAX_CONFIG_YAML_BYTES, 1024 * 1024);
    assert_eq!(PPOCR_V5_CYRILLIC.len(), 4);

    for spec in &PPOCR_V5_CYRILLIC {
        assert_eq!(spec.commit.len(), 40);
        assert!(
            spec.commit
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_eq!(spec.sha256.len(), 64);
        assert!(
            spec.sha256
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert!(spec.exact_bytes > 0);
        assert!(spec.exact_bytes <= spec.max_bytes);
    }
}

#[test]
fn test_default_urls_use_pinned_commits_and_repo_files() {
    let expected = [
        "https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_det_onnx/resolve/e6f4fa85f00e168c862bc462aebca69eef9b3d3d/inference.onnx",
        "https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_det_onnx/resolve/e6f4fa85f00e168c862bc462aebca69eef9b3d3d/inference.yml",
        "https://huggingface.co/PaddlePaddle/cyrillic_PP-OCRv5_mobile_rec_onnx/resolve/2cef88145434beb8afa9dd82d77d799eb1ad7b29/inference.onnx",
        "https://huggingface.co/PaddlePaddle/cyrillic_PP-OCRv5_mobile_rec_onnx/resolve/2cef88145434beb8afa9dd82d77d799eb1ad7b29/inference.yml",
    ];

    for (spec, expected_url) in PPOCR_V5_CYRILLIC.iter().zip(expected.iter()) {
        let resolved = resolve_file_url(spec, "").expect("default URL should resolve");
        assert_eq!(&resolved, expected_url);
        assert!(resolved.contains(spec.commit));
        assert!(resolved.ends_with(spec.repo_file()));
    }
}

#[test]
fn test_valid_mirror_strips_trailing_slash_and_appends_rel_path() {
    let det_onnx = &PPOCR_V5_CYRILLIC[0];
    let with_slash = resolve_file_url(det_onnx, "https://mirror.example.com/models/")
        .expect("mirror URL with trailing slash should resolve");
    assert_eq!(
        with_slash,
        "https://mirror.example.com/models/det/inference.onnx"
    );

    let without_slash = resolve_file_url(det_onnx, "  https://mirror.example.com/models  ")
        .expect("mirror URL without trailing slash should resolve");
    assert_eq!(
        without_slash,
        "https://mirror.example.com/models/det/inference.onnx"
    );

    let multiple_slashes = resolve_file_url(det_onnx, "https://mirror.example.com/models///")
        .expect("mirror URL with repeated trailing slashes should resolve");
    assert_eq!(
        multiple_slashes,
        "https://mirror.example.com/models/det/inference.onnx"
    );
}

#[test]
fn test_invalid_mirror_urls_are_rejected_without_leaking_secrets() {
    let det_onnx = &PPOCR_V5_CYRILLIC[0];
    let invalid_cases = [
        ("http://mirror.example.com/models", None),
        ("ftp://mirror.example.com/models", None),
        ("https:///models", None),
        ("https://user:pass@host/path", Some("user:pass")),
        (
            "https://mirror.example.com/models?token=abc",
            Some("token=abc"),
        ),
        ("https://mirror.example.com/models#x", Some("#x")),
        ("https://mirror.example.com/models\r\nX-Injected: 1", None),
        ("https://mirror.example.com/models with space", None),
    ];

    for (raw, secret) in invalid_cases {
        let err = resolve_file_url(det_onnx, raw).expect_err("invalid mirror URL must fail");
        match err {
            OcrError::InvalidMirrorUrl { url, reason } => {
                assert!(!reason.is_empty());
                if let Some(tok) = secret {
                    assert!(
                        !url.contains(tok),
                        "sanitized url '{url}' leaked secret '{tok}'"
                    );
                }
            }
            other => panic!("expected InvalidMirrorUrl for '{raw}', got {other:?}"),
        }
    }
}
