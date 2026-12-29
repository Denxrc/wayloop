#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::error::OcrError;
use crate::manifest::{ModelFileSpec, resolve_file_url};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Cursor;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::Mutex;

const DET_ONNX_BYTES: &[u8] = b"fake-det-onnx-model-bytes-0123456789";
const DET_YML_BYTES: &[u8] = b"PreProcess: det\n";
const REC_ONNX_BYTES: &[u8] = b"fake-rec-onnx-model-bytes-abcdef";
const REC_YML_BYTES: &[u8] = b"PostProcess: rec\n";

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn test_specs() -> [ModelFileSpec; 4] {
    let det_onnx_sha = Box::leak(sha256_hex(DET_ONNX_BYTES).into_boxed_str());
    let det_yml_sha = Box::leak(sha256_hex(DET_YML_BYTES).into_boxed_str());
    let rec_onnx_sha = Box::leak(sha256_hex(REC_ONNX_BYTES).into_boxed_str());
    let rec_yml_sha = Box::leak(sha256_hex(REC_YML_BYTES).into_boxed_str());

    [
        ModelFileSpec {
            rel_path: "det/inference.onnx",
            repo: "test/det",
            commit: "0000000000000000000000000000000000000001",
            exact_bytes: DET_ONNX_BYTES.len() as u64,
            max_bytes: 64,
            sha256: det_onnx_sha,
        },
        ModelFileSpec {
            rel_path: "det/inference.yml",
            repo: "test/det",
            commit: "0000000000000000000000000000000000000001",
            exact_bytes: DET_YML_BYTES.len() as u64,
            max_bytes: 32,
            sha256: det_yml_sha,
        },
        ModelFileSpec {
            rel_path: "rec/inference.onnx",
            repo: "test/rec",
            commit: "0000000000000000000000000000000000000002",
            exact_bytes: REC_ONNX_BYTES.len() as u64,
            max_bytes: 64,
            sha256: rec_onnx_sha,
        },
        ModelFileSpec {
            rel_path: "rec/inference.yml",
            repo: "test/rec",
            commit: "0000000000000000000000000000000000000002",
            exact_bytes: REC_YML_BYTES.len() as u64,
            max_bytes: 32,
            sha256: rec_yml_sha,
        },
    ]
}

fn test_payloads() -> [(&'static str, &'static [u8]); 4] {
    [
        ("det/inference.onnx", DET_ONNX_BYTES),
        ("det/inference.yml", DET_YML_BYTES),
        ("rec/inference.onnx", REC_ONNX_BYTES),
        ("rec/inference.yml", REC_YML_BYTES),
    ]
}

struct MockTransport {
    responses: HashMap<String, Vec<u8>>,
    calls: Mutex<Vec<String>>,
    chunk_size: usize,
}

impl MockTransport {
    fn from_specs(specs: &[ModelFileSpec], mirror: &str, chunk_size: usize) -> Self {
        let payloads: HashMap<&str, &[u8]> = test_payloads().into_iter().collect();
        let mut responses = HashMap::new();
        for spec in specs {
            let url = resolve_file_url(spec, mirror).expect("test url must resolve");
            let bytes = payloads.get(spec.rel_path).expect("payload must exist");
            responses.insert(url, bytes.to_vec());
        }
        Self {
            responses,
            calls: Mutex::new(Vec::new()),
            chunk_size,
        }
    }

    fn call_count(&self) -> usize {
        self.calls.lock().expect("lock poisoned").len()
    }
}

impl ModelTransport for MockTransport {
    fn fetch_to_writer(
        &self,
        url: &str,
        _max_bytes: usize,
        on_chunk: &mut dyn FnMut(&[u8]) -> OcrResult<()>,
    ) -> OcrResult<u64> {
        self.calls
            .lock()
            .expect("lock poisoned")
            .push(url.to_string());
        let data = self
            .responses
            .get(url)
            .ok_or_else(|| OcrError::DownloadFailed {
                url: sanitize_url_for_error(url),
                reason: "unexpected url".to_string(),
            })?;
        let mut total = 0u64;
        for chunk in data.chunks(self.chunk_size.max(1)) {
            total += chunk.len() as u64;
            on_chunk(chunk)?;
        }
        Ok(total)
    }
}

fn has_tmp_files(dir: &Path) -> bool {
    if !dir.exists() {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if has_tmp_files(&path) {
                return true;
            }
        } else if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.ends_with(".tmp"))
        {
            return true;
        }
    }
    false
}

fn write_source_dir(dir: &Path, payloads: &[(&str, &[u8])]) {
    for (rel, bytes) in payloads {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create source parent dir");
        }
        fs::write(&path, bytes).expect("write source file");
    }
}

#[test]
fn test_download_models_writes_secure_files_and_skips_verified_on_second_run() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let models_dir = tmp.path().join("models");
    let specs = test_specs();
    let transport = MockTransport::from_specs(&specs, "", 7);
    let mut progress_events = Vec::new();

    download_models_with_specs(
        &models_dir,
        &specs,
        "",
        false,
        &transport,
        &mut |rel, done, total| {
            progress_events.push((rel.to_string(), done, total));
        },
    )
    .expect("first download should succeed");

    assert_eq!(transport.call_count(), 4);
    assert!(!progress_events.is_empty());
    assert!(!has_tmp_files(&models_dir));

    let dir_mode = fs::metadata(&models_dir)
        .expect("models_dir metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700);

    for (rel, expected_bytes) in test_payloads() {
        let file_path = models_dir.join(rel);
        let file_mode = fs::metadata(&file_path)
            .expect("file metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(file_mode, 0o600, "unexpected mode for {rel}");
        assert_eq!(fs::read(&file_path).expect("read model"), expected_bytes);
        let parent_mode = fs::metadata(file_path.parent().expect("parent"))
            .expect("parent metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(parent_mode, 0o700, "unexpected subdir mode for {rel}");
    }

    let report = inspect_models_with_specs(&models_dir, &specs, true);
    assert!(report.is_complete);
    assert!(report.all_verified);
    assert_eq!(report.files.len(), 4);
    assert!(report.files.iter().all(|f| f.checksum_ok == Some(true)));

    let second_transport = MockTransport::from_specs(&specs, "", 7);
    download_models_with_specs(
        &models_dir,
        &specs,
        "",
        false,
        &second_transport,
        &mut |_, _, _| {},
    )
    .expect("second download should skip verified files");
    assert_eq!(second_transport.call_count(), 0);
}

#[test]
fn test_download_models_offline_only_blocks_before_transport() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let models_dir = tmp.path().join("models");
    let specs = test_specs();
    let transport = MockTransport::from_specs(&specs, "", 16);

    let err =
        download_models_with_specs(&models_dir, &specs, "", true, &transport, &mut |_, _, _| {})
            .expect_err("offline_only must fail");

    assert!(matches!(err, OcrError::OfflineModeEnabled));
    assert_eq!(transport.call_count(), 0);
    assert!(!models_dir.exists());
}

#[test]
fn test_download_models_checksum_mismatch_cleans_tmp_and_preserves_existing_file() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let models_dir = tmp.path().join("models");
    let specs = test_specs();
    let det_path = models_dir.join("det/inference.onnx");
    fs::create_dir_all(det_path.parent().expect("parent")).expect("create det dir");
    let previous = b"previously-installed-valid-looking-bytes";
    fs::write(&det_path, previous).expect("write existing file");

    let mut transport = MockTransport::from_specs(&specs, "", 8);
    let det_url = resolve_file_url(&specs[0], "").expect("det url");
    transport
        .responses
        .insert(det_url, b"corrupted-det-payload-same-ish-len!!".to_vec());

    let err = download_models_with_specs(
        &models_dir,
        &specs,
        "",
        false,
        &transport,
        &mut |_, _, _| {},
    )
    .expect_err("checksum mismatch must fail");

    assert!(matches!(
        err,
        OcrError::ChecksumMismatch { ref file, .. } if file == "det/inference.onnx"
    ));
    assert!(!has_tmp_files(&models_dir));
    assert_eq!(fs::read(&det_path).expect("read existing"), previous);
}

#[test]
fn test_download_models_oversized_stream_fails_and_cleans_tmp() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let models_dir = tmp.path().join("models");
    let specs = test_specs();

    let mut transport = MockTransport::from_specs(&specs, "", 16);
    let det_url = resolve_file_url(&specs[0], "").expect("det url");
    transport
        .responses
        .insert(det_url, vec![b'X'; (specs[0].max_bytes as usize) + 5]);

    let err = download_models_with_specs(
        &models_dir,
        &specs,
        "",
        false,
        &transport,
        &mut |_, _, _| {},
    )
    .expect_err("oversized stream must fail");

    assert!(matches!(
        err,
        OcrError::DownloadFailed { ref reason, .. } if reason.contains("exceeds")
    ));
    assert!(!has_tmp_files(&models_dir));
    assert!(!models_dir.join("det/inference.onnx").exists());
}

#[test]
fn test_stream_reader_enforces_content_length_and_take_limit() {
    let mut called = 0usize;
    let err = stream_reader_with_limit(
        &mut Cursor::new(b"tiny"),
        Some(100),
        10,
        "https://cdn.example.com/model.onnx",
        &mut |_| {
            called += 1;
            Ok(())
        },
    )
    .expect_err("declared oversized Content-Length must fail");
    assert!(matches!(
        err,
        OcrError::DownloadFailed { ref reason, .. } if reason.contains("exceeds")
    ));
    assert_eq!(called, 0);

    let mut collected = Vec::new();
    let err = stream_reader_with_limit(
        &mut Cursor::new(vec![1u8; 11]),
        None,
        10,
        "https://cdn.example.com/model.onnx",
        &mut |chunk| {
            collected.extend_from_slice(chunk);
            Ok(())
        },
    )
    .expect_err("stream exceeding max_bytes must fail");
    assert!(matches!(
        err,
        OcrError::DownloadFailed { ref reason, .. } if reason.contains("exceeds")
    ));

    let mut ok_buf = Vec::new();
    let read = stream_reader_with_limit(
        &mut Cursor::new(b"0123456789"),
        Some(10),
        10,
        "https://cdn.example.com/model.onnx",
        &mut |chunk| {
            ok_buf.extend_from_slice(chunk);
            Ok(())
        },
    )
    .expect("exact-limit stream should succeed");
    assert_eq!(read, 10);
    assert_eq!(ok_buf, b"0123456789");
}

#[test]
fn test_redirect_resolution_and_https_downgrade_rejection() {
    assert!(is_https_url("https://huggingface.co/file"));
    assert!(is_https_url("HTTPS://cdn.hf.co/file"));
    assert!(!is_https_url("http://huggingface.co/file"));
    assert!(!is_https_url("file:///etc/passwd"));

    let abs = resolve_redirect_url(
        "https://huggingface.co/repo/resolve/abc/inference.onnx",
        "http://evil.example.com/inference.onnx",
    )
    .expect("absolute redirect parses");
    assert!(
        !is_https_url(&abs),
        "https -> http redirect must be rejected"
    );

    let proto_rel =
        resolve_redirect_url("https://huggingface.co/a/b", "//cdn.hf.co/object?token=123")
            .expect("protocol-relative redirect parses");
    assert_eq!(proto_rel, "https://cdn.hf.co/object?token=123");
    assert!(is_https_url(&proto_rel));

    let root_rel = resolve_redirect_url("https://huggingface.co/a/b?x=1", "/c/d/inference.onnx")
        .expect("root-relative redirect parses");
    assert_eq!(root_rel, "https://huggingface.co/c/d/inference.onnx");

    let rel = resolve_redirect_url("https://huggingface.co/a/b/inference.onnx", "mirror.onnx")
        .expect("relative redirect parses");
    assert_eq!(rel, "https://huggingface.co/a/b/mirror.onnx");

    let empty = resolve_redirect_url("https://huggingface.co/a/b", "   ");
    assert!(matches!(empty, Err(OcrError::DownloadFailed { .. })));

    let ctrl = resolve_redirect_url("https://huggingface.co/a/b", "https://cdn.hf.co/\r\nevil");
    assert!(matches!(ctrl, Err(OcrError::DownloadFailed { .. })));
}

#[test]
fn test_sanitize_url_for_error_strips_userinfo_query_and_fragment() {
    assert_eq!(
        sanitize_url_for_error("https://u:p@cdn.hf.co/x/y?token=secret#frag"),
        "https://cdn.hf.co/x/y"
    );
    assert_eq!(
        sanitize_url_for_error("https://token@cdn.hf.co:443?sig=xyz"),
        "https://cdn.hf.co:443"
    );
    assert_eq!(
        sanitize_url_for_error("https://user:a@b@cdn.hf.co/path#h"),
        "https://cdn.hf.co/path"
    );
    assert_eq!(
        sanitize_url_for_error("https://user:p#ss@cdn.hf.co/file?tok=secret#frag"),
        "https://cdn.hf.co/file"
    );
    assert_eq!(
        sanitize_url_for_error("https://user:p?ss@cdn.hf.co/file"),
        "https://cdn.hf.co/file"
    );
    assert_eq!(
        sanitize_url_for_error("not-a-url?secret=1#frag"),
        "not-a-url"
    );
}

#[test]
fn test_install_from_dir_verification_and_custom_size_limits() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let specs = test_specs();

    // Valid verified copy succeeds.
    let src_ok = tmp.path().join("src_ok");
    let dst_ok = tmp.path().join("dst_ok");
    write_source_dir(&src_ok, &test_payloads());
    install_from_dir_with_limits(&src_ok, &dst_ok, &specs, false, 128, 32)
        .expect("verified install should succeed");
    let report = inspect_models_with_specs(&dst_ok, &specs, true);
    assert!(report.is_complete);
    assert!(report.all_verified);
    assert!(!has_tmp_files(&dst_ok));
    let mode = fs::metadata(dst_ok.join("det/inference.onnx"))
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);

    // Missing file errors cleanly.
    let src_missing = tmp.path().join("src_missing");
    let dst_missing = tmp.path().join("dst_missing");
    write_source_dir(&src_missing, &test_payloads()[..3]);
    let err = install_from_dir_with_limits(&src_missing, &dst_missing, &specs, false, 128, 32)
        .expect_err("missing file must fail");
    assert!(matches!(err, OcrError::ModelsMissing { .. }));
    assert!(!dst_missing.exists());

    // Bad checksum errors when skip_verify == false.
    let src_bad = tmp.path().join("src_bad");
    let dst_bad = tmp.path().join("dst_bad");
    let bad_payloads = [
        ("det/inference.onnx", b"wrong-bytes-for-det".as_slice()),
        ("det/inference.yml", DET_YML_BYTES),
        ("rec/inference.onnx", REC_ONNX_BYTES),
        ("rec/inference.yml", REC_YML_BYTES),
    ];
    write_source_dir(&src_bad, &bad_payloads);
    let err = install_from_dir_with_limits(&src_bad, &dst_bad, &specs, false, 128, 32)
        .expect_err("bad checksum must fail when skip_verify is false");
    assert!(matches!(err, OcrError::ChecksumMismatch { .. }));
    assert!(!has_tmp_files(&dst_bad));
    assert!(!dst_bad.join("det/inference.onnx").exists());

    // Custom file > manifest limit (64, representing 32 MiB) is rejected when skip_verify == false
    // and accepted up to custom_onnx_max_bytes (128, representing 64 MiB) when skip_verify == true.
    let src_custom = tmp.path().join("src_custom");
    let dst_custom = tmp.path().join("dst_custom");
    let custom_bytes = vec![0x42u8; 80];
    let custom_payloads = [
        ("det/inference.onnx", custom_bytes.as_slice()),
        ("det/inference.yml", DET_YML_BYTES),
        ("rec/inference.onnx", REC_ONNX_BYTES),
        ("rec/inference.yml", REC_YML_BYTES),
    ];
    write_source_dir(&src_custom, &custom_payloads);

    let err_strict = install_from_dir_with_limits(&src_custom, &dst_custom, &specs, false, 128, 32)
        .expect_err("oversized file must fail when skip_verify is false");
    assert!(matches!(
        err_strict,
        OcrError::ModelFileTooLarge {
            len: 80,
            max: 64,
            ..
        }
    ));

    install_from_dir_with_limits(&src_custom, &dst_custom, &specs, true, 128, 32)
        .expect("custom file within 64 MiB equivalent should succeed when skip_verify is true");
    assert_eq!(
        fs::read(dst_custom.join("det/inference.onnx")).expect("read custom"),
        custom_bytes
    );

    // Custom file exceeding custom_onnx_max_bytes is rejected even when skip_verify == true.
    let src_too_big = tmp.path().join("src_too_big");
    let dst_too_big = tmp.path().join("dst_too_big");
    let huge_bytes = vec![0x42u8; 140];
    let huge_payloads = [
        ("det/inference.onnx", huge_bytes.as_slice()),
        ("det/inference.yml", DET_YML_BYTES),
        ("rec/inference.onnx", REC_ONNX_BYTES),
        ("rec/inference.yml", REC_YML_BYTES),
    ];
    write_source_dir(&src_too_big, &huge_payloads);
    let err_huge = install_from_dir_with_limits(&src_too_big, &dst_too_big, &specs, true, 128, 32)
        .expect_err("file exceeding custom_onnx_max_bytes must fail even with skip_verify");
    assert!(matches!(
        err_huge,
        OcrError::ModelFileTooLarge {
            len: 140,
            max: 128,
            ..
        }
    ));
}

#[test]
fn test_remove_models_deletes_only_manifest_files_and_leaves_unrelated_files() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let models_dir = tmp.path().join("models");
    let specs = test_specs();

    // Removing non-existent directory succeeds with 0.
    assert_eq!(
        remove_models_with_specs(&models_dir, &specs).expect("noop"),
        0
    );

    let transport = MockTransport::from_specs(&specs, "", 16);
    download_models_with_specs(
        &models_dir,
        &specs,
        "",
        false,
        &transport,
        &mut |_, _, _| {},
    )
    .expect("download should succeed");

    let notes_path = models_dir.join("notes.txt");
    fs::write(&notes_path, b"keep me").expect("write notes");

    let removed = remove_models_with_specs(&models_dir, &specs).expect("remove should succeed");
    assert_eq!(removed, 4);
    assert!(notes_path.exists());
    assert_eq!(fs::read(&notes_path).expect("read notes"), b"keep me");
    for spec in &specs {
        assert!(!models_dir.join(spec.rel_path).exists());
    }
    assert!(!models_dir.join("det").exists());
    assert!(!models_dir.join("rec").exists());

    assert_eq!(
        remove_models_with_specs(&models_dir, &specs).expect("second"),
        0
    );
}

#[test]
fn test_flock_busy_returns_lock_busy_error() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let models_dir = tmp.path().join("models");
    fs::create_dir_all(&models_dir).expect("create models dir");
    let lock_path = models_dir.join(".download.lock");
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&lock_path)
        .expect("open lock file");
    rustix::fs::flock(
        &lock_file,
        rustix::fs::FlockOperation::NonBlockingLockExclusive,
    )
    .expect("acquire exclusive flock");

    let specs = test_specs();
    let transport = MockTransport::from_specs(&specs, "", 16);
    let err = download_models_with_specs(
        &models_dir,
        &specs,
        "",
        false,
        &transport,
        &mut |_, _, _| {},
    )
    .expect_err("locked dir must return LockBusy");
    assert!(matches!(err, OcrError::LockBusy { .. }));

    let rem_err = remove_models_with_specs(&models_dir, &specs)
        .expect_err("locked remove must return LockBusy");
    assert!(matches!(rem_err, OcrError::LockBusy { .. }));
}

#[test]
fn test_inspect_models_without_verify_and_with_corruption() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let models_dir = tmp.path().join("models");
    let specs = test_specs();

    let empty = inspect_models_with_specs(&models_dir, &specs, false);
    assert!(!empty.is_complete);
    assert!(!empty.all_verified);
    assert_eq!(empty.files.len(), 4);
    assert!(
        empty
            .files
            .iter()
            .all(|f| !f.exists && f.checksum_ok.is_none())
    );

    let transport = MockTransport::from_specs(&specs, "", 16);
    download_models_with_specs(
        &models_dir,
        &specs,
        "",
        false,
        &transport,
        &mut |_, _, _| {},
    )
    .expect("download should succeed");

    let unverified = inspect_models_with_specs(&models_dir, &specs, false);
    assert!(unverified.is_complete);
    assert!(!unverified.all_verified);
    assert!(unverified.files.iter().all(|f| f.checksum_ok.is_none()));

    fs::write(models_dir.join("rec/inference.yml"), b"tampered").expect("tamper file");
    let tampered = inspect_models_with_specs(&models_dir, &specs, true);
    assert!(tampered.is_complete);
    assert!(!tampered.all_verified);
    let rec_yml = tampered
        .files
        .iter()
        .find(|f| f.rel_path == "rec/inference.yml")
        .expect("rec/inference.yml entry");
    assert_eq!(rec_yml.checksum_ok, Some(false));
    assert_eq!(rec_yml.actual_bytes, Some(8));
}
