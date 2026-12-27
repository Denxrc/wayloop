#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn test_sanitize_filename_valid() {
    assert_eq!(
        sanitize_filename("wayloop_2026-11-21.png").expect("Valid filename"),
        "wayloop_2026-11-21.png"
    );
    assert_eq!(
        sanitize_filename("  valid.png  ").expect("Trimmed valid filename"),
        "valid.png"
    );
}

#[test]
fn test_sanitize_filename_path_traversal() {
    assert!(sanitize_filename("../../etc/shadow").is_err());
    assert!(sanitize_filename("/etc/passwd").is_err());
    assert!(sanitize_filename("sub/dir/image.png").is_err());
    assert!(sanitize_filename("foo\\bar.png").is_err());
    assert!(sanitize_filename(".").is_err());
    assert!(sanitize_filename("..").is_err());
    assert!(sanitize_filename("...").is_err());
    assert!(sanitize_filename("").is_err());
    assert!(sanitize_filename("   ").is_err());
    assert!(sanitize_filename("image\0.png").is_err());
}

#[test]
fn test_split_filename_edge_cases() {
    assert_eq!(split_filename("shot.png"), ("shot", Some("png")));
    assert_eq!(split_filename("a.b.png"), ("a.b", Some("png")));
    assert_eq!(split_filename("shot"), ("shot", None));
    assert_eq!(split_filename(".hidden"), (".hidden", None));
    assert_eq!(split_filename("trailing."), ("trailing.", None));
}

#[test]
fn test_datetime_formatting() {
    let dt = SimpleDateTime {
        year: 2026,
        month: 11,
        day: 21,
        hour: 18,
        minute: 45,
        second: 30,
    };
    let formatted = dt.format("wayloop_%Y-%m-%d_%H-%M-%S.png");
    assert_eq!(formatted, "wayloop_2026-11-21_18-45-30.png");
}

#[test]
fn test_simple_datetime_from_unix_secs_epoch_and_leap_years() {
    assert_eq!(
        SimpleDateTime::from_unix_secs(0),
        SimpleDateTime {
            year: 1970,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
        }
    );
    // 2000 is divisible by 400 (leap year).
    assert_eq!(
        SimpleDateTime::from_unix_secs(951_782_400),
        SimpleDateTime {
            year: 2000,
            month: 2,
            day: 29,
            hour: 0,
            minute: 0,
            second: 0,
        }
    );
    // 2023 is non-leap.
    assert_eq!(
        SimpleDateTime::from_unix_secs(1_677_628_800),
        SimpleDateTime {
            year: 2023,
            month: 3,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
        }
    );
    // 2024 leap day boundaries.
    assert_eq!(
        SimpleDateTime::from_unix_secs(1_709_164_800),
        SimpleDateTime {
            year: 2024,
            month: 2,
            day: 29,
            hour: 0,
            minute: 0,
            second: 0,
        }
    );
    assert_eq!(
        SimpleDateTime::from_unix_secs(1_709_251_199),
        SimpleDateTime {
            year: 2024,
            month: 2,
            day: 29,
            hour: 23,
            minute: 59,
            second: 59,
        }
    );
    assert_eq!(
        SimpleDateTime::from_unix_secs(1_709_251_200),
        SimpleDateTime {
            year: 2024,
            month: 3,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
        }
    );

    // Extreme u64::MAX must finish instantaneously with valid calendar bounds.
    let max_dt = SimpleDateTime::from_unix_secs(u64::MAX);
    assert_eq!(max_dt.year, i32::MAX);
    assert!((1..=12).contains(&max_dt.month));
    assert!((1..=31).contains(&max_dt.day));
}

#[test]
fn test_resolve_unique_target_path() {
    let temp_dir = std::env::temp_dir().join(format!("wayloop_test_{}", std::process::id()));
    let _ = fs::create_dir_all(&temp_dir);

    let file1 = temp_dir.join("test.png");
    fs::write(&file1, b"first").expect("First file creation");

    let resolved = resolve_unique_target_path(&temp_dir, "test.png");
    assert_eq!(resolved, temp_dir.join("test_1.png"));

    fs::write(&resolved, b"second").expect("Second file creation");
    let resolved_2 = resolve_unique_target_path(&temp_dir, "test.png");
    assert_eq!(resolved_2, temp_dir.join("test_2.png"));

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_save_image_atomically() {
    let temp_dir = std::env::temp_dir().join(format!("wayloop_atomic_{}", std::process::id()));
    let data = b"PNG_TEST_IMAGE_DATA_BYTES";

    let path =
        save_image_atomically(&temp_dir, "shot_%Y.png", data).expect("Atomic save must succeed");

    assert!(path.exists());
    let read_data = fs::read(&path).expect("Reading saved file");
    assert_eq!(read_data, data);

    // Verify mode 0600
    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(&path).expect("File metadata query");
    assert_eq!(meta.mode() & 0o777, 0o600);

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_save_image_atomically_rejects_traversal_without_leaving_tmp() {
    let temp_dir = std::env::temp_dir().join(format!("wayloop_traversal_{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp_dir);
    fs::create_dir_all(&temp_dir).expect("create temp dir");

    let err = save_image_atomically(&temp_dir, "../escape.png", b"x");
    assert!(matches!(err, Err(CoreError::PathSecurity(_))));

    let leftover: Vec<_> = fs::read_dir(&temp_dir).expect("read temp dir").collect();
    assert!(leftover.is_empty(), "expected zero leftover files");

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_concurrent_save_image_atomically_never_overwrites() {
    let temp_dir = std::env::temp_dir().join(format!("wayloop_concurrent_{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp_dir);
    fs::create_dir_all(&temp_dir).expect("create test dir");

    let threads = 8usize;
    let handles: Vec<_> = (0..threads)
        .map(|idx| {
            let dir = temp_dir.clone();
            std::thread::spawn(move || {
                let payload = format!("PNG_PAYLOAD_{}", idx).into_bytes();
                let saved = save_image_atomically(&dir, "concurrent.png", &payload)
                    .expect("concurrent atomic save succeeds");
                (saved, payload)
            })
        })
        .collect();

    let mut paths = std::collections::HashSet::new();
    for handle in handles {
        let (saved, expected_payload) = handle.join().expect("thread join");
        assert!(
            paths.insert(saved.clone()),
            "duplicate path {:?} returned",
            saved
        );
        assert_eq!(fs::read(&saved).expect("read saved"), expected_payload);
    }
    assert_eq!(paths.len(), threads);

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_atomic_save_retries_on_existing_temp_file() {
    let temp_dir =
        std::env::temp_dir().join(format!("wayloop_storage_retry_{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp_dir);
    fs::create_dir_all(&temp_dir).expect("create temp dir");

    let next_counter = TEMP_FILE_COUNTER.load(Ordering::Relaxed);
    let collision_path = temp_dir.join(format!(
        ".wayloop_tmp_{}_{}.tmp",
        std::process::id(),
        next_counter
    ));
    fs::write(&collision_path, b"stale").expect("pre-create collision temp file");

    let saved = save_image_atomically(&temp_dir, "retry_%Y-%m-%d_%H-%M-%S.png", b"payload")
        .expect("atomic save must retry past existing temp file");
    assert_eq!(fs::read(&saved).expect("read saved"), b"payload");
    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
#[ignore]
fn bench_from_unix_secs_far_future() {
    let ts = 1_000_000_000_000u64;
    let iters = 1_000u32;
    let start = std::time::Instant::now();
    for _ in 0..iters {
        let dt = SimpleDateTime::from_unix_secs(std::hint::black_box(ts));
        let _ = std::hint::black_box(dt);
    }
    let elapsed = start.elapsed();
    let per_call_us = elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iters);
    println!(
        "bench_from_unix_secs_far_future: avg={per_call_us:.4} us/call ({iters} iters, total={elapsed:?})"
    );
}
