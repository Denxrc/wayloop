//! Unit tests for `wayloop_clipboard::history`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use image::{ImageBuffer, Rgba};
use std::os::unix::fs::MetadataExt;
use std::sync::atomic::AtomicUsize;

static TEST_DIR_COUNTER: AtomicUsize = AtomicUsize::new(1);

fn temp_history_path(label: &str) -> PathBuf {
    let id = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!(
            "wayloop_clip_hist_{}_{}_{}",
            std::process::id(),
            label,
            id
        ))
        .join("clipboard_history.bin")
}

fn cleanup_path(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = fs::remove_dir_all(parent);
    }
}

fn make_test_png(width: u32, height: u32) -> Vec<u8> {
    let img = ImageBuffer::from_fn(width, height, |x, y| {
        Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255])
    });
    let mut cursor = Cursor::new(Vec::new());
    img.write_to(&mut cursor, ImageFormat::Png)
        .expect("encode test PNG");
    cursor.into_inner()
}

#[test]
fn test_record_text_and_png_dimensions_and_preview() {
    let history = ClipboardHistory::new(ClipboardConfig::default(), None);

    let multiline = "  hello\n\tworld   from\nwayloop  ";
    assert_eq!(make_text_preview(multiline), "hello world from wayloop");

    let long_cyrillic = "Привет".repeat(40);
    let preview = make_text_preview(&long_cyrillic);
    assert!(preview.ends_with('…'));
    assert_eq!(preview.chars().count(), MAX_PREVIEW_CHARS + 1);

    let text_id = history
        .record(ClipboardPayload::Text(multiline.to_string()))
        .expect("record text");
    let png = make_test_png(64, 32);
    assert_eq!(parse_png_dimensions(&png), Some((64, 32)));
    let png_id = history
        .record(ClipboardPayload::Png(Arc::from(png)))
        .expect("record png");

    let snap = history.list(None);
    assert_eq!(snap.entries.len(), 2);
    assert_eq!(snap.entries[0].id, png_id);
    assert_eq!(snap.entries[0].kind, ClipEntryKind::Image);
    assert_eq!(snap.entries[0].width, Some(64));
    assert_eq!(snap.entries[0].height, Some(32));
    assert_eq!(snap.entries[0].preview, "64x32 PNG");

    assert_eq!(snap.entries[1].id, text_id);
    assert_eq!(snap.entries[1].kind, ClipEntryKind::Text);
    assert_eq!(snap.entries[1].preview, "hello world from wayloop");
}

#[test]
fn test_dedup_promotes_and_preserves_pin() {
    let history = ClipboardHistory::new(ClipboardConfig::default(), None);

    let id1 = history
        .record(ClipboardPayload::Text("first".to_string()))
        .expect("first");
    assert!(history.set_pin(id1, true));
    let id2 = history
        .record(ClipboardPayload::Text("second".to_string()))
        .expect("second");
    let id1_again = history
        .record(ClipboardPayload::Text("first".to_string()))
        .expect("dedup first");

    assert_eq!(id1, id1_again);
    let snap = history.list(None);
    assert_eq!(snap.entries.len(), 2);
    assert_eq!(snap.entries[0].id, id1);
    assert!(snap.entries[0].pinned);
    assert_eq!(snap.entries[1].id, id2);
}

#[test]
fn test_eviction_by_count_and_memory_protects_pinned() {
    let cfg = ClipboardConfig {
        max_entries: 10,
        max_memory_mb: 8,
        max_entry_mb: 2,
        ..ClipboardConfig::default()
    };
    let history = ClipboardHistory::new(cfg, None);

    let pinned_id = history
        .record(ClipboardPayload::Text("keep-me".to_string()))
        .expect("pinned");
    assert!(history.set_pin(pinned_id, true));

    for i in 0..12 {
        history
            .record(ClipboardPayload::Text(format!("item-{i}")))
            .expect("record item");
    }

    let snap = history.list(None);
    assert_eq!(snap.entries.len(), 10);
    assert!(snap.entries.iter().any(|e| e.id == pinned_id && e.pinned));

    // Memory-budget eviction: each chunk is 2 MB, max_memory_mb is 8 MB.
    let mem_cfg = ClipboardConfig {
        max_entries: 20,
        max_memory_mb: 8,
        max_entry_mb: 2,
        ..ClipboardConfig::default()
    };
    let mem_hist = ClipboardHistory::new(mem_cfg, None);
    let pinned_big = mem_hist
        .record(ClipboardPayload::Text("a".repeat(2 * 1024 * 1024)))
        .expect("pinned big");
    assert!(mem_hist.set_pin(pinned_big, true));

    for b in b'b'..=b'f' {
        mem_hist
            .record(ClipboardPayload::Text(
                std::iter::repeat_n(b as char, 2 * 1024 * 1024).collect(),
            ))
            .expect("big item");
    }

    let mem_snap = mem_hist.list(None);
    assert!(mem_snap.total_bytes <= 8 * 1024 * 1024);
    assert!(mem_snap.entries.iter().any(|e| e.id == pinned_big));
}

#[test]
fn test_rejects_empty_invalid_png_and_oversized() {
    let cfg = ClipboardConfig {
        max_entry_mb: 1,
        max_memory_mb: 8,
        ..ClipboardConfig::default()
    };
    let history = ClipboardHistory::new(cfg, None);

    assert!(
        history
            .record(ClipboardPayload::Text(String::new()))
            .is_none()
    );
    assert!(
        history
            .record(ClipboardPayload::Png(Arc::from(Vec::new())))
            .is_none()
    );
    assert!(
        history
            .record(ClipboardPayload::Png(Arc::from(b"not a png".to_vec())))
            .is_none()
    );
    assert!(
        history
            .record(ClipboardPayload::Text("x".repeat(1024 * 1024 + 1)))
            .is_none()
    );
    assert!(history.is_empty());
}

#[test]
fn test_record_from_watcher_suppresses_loopback() {
    let history = ClipboardHistory::new(ClipboardConfig::default(), None);
    let payload = ClipboardPayload::Text("self-published".to_string());

    history.suppress_next_watcher_hash(&payload);
    assert!(history.record_from_watcher(payload.clone()).is_none());
    assert!(history.is_empty());

    // Subsequent identical copy from outside is recorded once suppression is consumed.
    assert!(history.record_from_watcher(payload).is_some());
    assert_eq!(history.len(), 1);
}

#[test]
fn test_rapid_copies_all_suppressed_in_order() {
    let history = ClipboardHistory::new(ClipboardConfig::default(), None);
    let first = ClipboardPayload::Text("copy-one".to_string());
    let second = ClipboardPayload::Text("copy-two".to_string());

    history.suppress_next_watcher_hash(&first);
    history.suppress_next_watcher_hash(&second);

    assert!(history.record_from_watcher(first.clone()).is_none());
    assert!(history.record_from_watcher(second.clone()).is_none());
    assert!(history.is_empty());

    // After both suppressions are consumed, external copies are recorded again.
    assert!(history.record_from_watcher(first).is_some());
    assert_eq!(history.len(), 1);
}

#[test]
fn test_persist_does_not_block_history_reads() {
    let path = temp_history_path("lockfree_persist");
    cleanup_path(&path);
    let cfg = ClipboardConfig {
        persist: true,
        ..ClipboardConfig::default()
    };
    let history = ClipboardHistory::new(cfg, Some(path.clone()));
    assert_eq!(history.len(), 0);
    assert!(history.is_empty());

    let id = history
        .record(ClipboardPayload::Text("persisted".to_string()))
        .expect("record");
    assert_eq!(history.len(), 1);
    assert!(!history.is_empty());

    // Verify BufWriter persistence roundtrip matches exactly.
    let reloaded = ClipboardHistory::new(
        ClipboardConfig {
            persist: true,
            ..ClipboardConfig::default()
        },
        Some(path.clone()),
    );
    assert_eq!(reloaded.len(), 1);
    assert_eq!(reloaded.list(None).entries[0].id, id);
    cleanup_path(&path);
}

#[test]
fn test_promote_delete_pin_and_clear_semantics() {
    let path = temp_history_path("clear");
    cleanup_path(&path);

    let cfg = ClipboardConfig {
        persist: true,
        ..ClipboardConfig::default()
    };
    let history = ClipboardHistory::new(cfg, Some(path.clone()));

    let id1 = history
        .record(ClipboardPayload::Text("one".to_string()))
        .expect("one");
    let id2 = history
        .record(ClipboardPayload::Text("two".to_string()))
        .expect("two");
    let id3 = history
        .record(ClipboardPayload::Text("three".to_string()))
        .expect("three");

    assert!(history.set_pin(id1, true));
    assert!(history.promote(id2).is_some());
    assert_eq!(history.list(None).entries[0].id, id2);

    assert!(history.delete(id3));
    assert!(!history.delete(9999));

    let removed = history.clear(false);
    assert_eq!(removed, 1);
    assert_eq!(history.len(), 1);
    assert_eq!(history.list(None).entries[0].id, id1);
    assert!(path.exists());

    let removed_all = history.clear(true);
    assert_eq!(removed_all, 1);
    assert!(history.is_empty());
    assert!(!path.exists());

    cleanup_path(&path);
}

#[test]
fn test_get_preview_png_thumbnails_and_errors() {
    let history = ClipboardHistory::new(ClipboardConfig::default(), None);
    let text_id = history
        .record(ClipboardPayload::Text("hello".to_string()))
        .expect("text");
    let png_id = history
        .record(ClipboardPayload::Png(Arc::from(make_test_png(200, 100))))
        .expect("png");

    let (w, h, bytes) = history
        .get_preview_png(png_id, 64)
        .expect("thumbnail succeeds");
    assert_eq!(w, 64);
    assert_eq!(h, 32);
    assert!(is_valid_png_header(&bytes));

    // Second call with the same max_dim hits the cache and returns identical bytes.
    let (w2, h2, bytes2) = history
        .get_preview_png(png_id, 64)
        .expect("cached thumbnail succeeds");
    assert_eq!((w2, h2, bytes2), (w, h, bytes));

    // Different max_dim regenerates and refreshes the cached preview.
    let (w3, h3, bytes3) = history
        .get_preview_png(png_id, 32)
        .expect("resized thumbnail succeeds");
    assert_eq!(w3, 32);
    assert_eq!(h3, 16);
    assert!(is_valid_png_header(&bytes3));

    assert!(matches!(
        history.get_preview_png(999, 64),
        Err(ClipboardError::EntryNotFound(999))
    ));
    assert!(matches!(
        history.get_preview_png(text_id, 64),
        Err(ClipboardError::ServeFailed(_))
    ));
}

#[test]
fn test_clear_all_shrinks_entries_capacity() {
    let history = ClipboardHistory::new(ClipboardConfig::default(), None);
    for i in 0..32 {
        history
            .record(ClipboardPayload::Text(format!("entry-{i}")))
            .expect("record");
    }
    assert!(history.lock_inner().entries.capacity() >= 32);
    assert_eq!(history.clear(true), 32);
    assert_eq!(history.lock_inner().entries.capacity(), 0);
}

#[test]
fn test_persistence_0600_reload_corrupt_recovery_and_toggle() {
    let path = temp_history_path("persist");
    cleanup_path(&path);

    // Start RAM-only, then enable persistence via update_config.
    let ram_history = ClipboardHistory::new(ClipboardConfig::default(), Some(path.clone()));
    let id = ram_history
        .record(ClipboardPayload::Text("migrated".to_string()))
        .expect("record in RAM");
    assert!(!path.exists());

    let persist_cfg = ClipboardConfig {
        persist: true,
        ..ClipboardConfig::default()
    };
    ram_history.update_config(persist_cfg.clone());
    assert!(path.exists());
    assert_eq!(fs::metadata(&path).expect("meta").mode() & 0o777, 0o600);

    // Reload into a brand-new instance.
    let reloaded = ClipboardHistory::new(persist_cfg.clone(), Some(path.clone()));
    assert_eq!(reloaded.len(), 1);
    assert_eq!(
        reloaded.get_payload(id),
        Some(ClipboardPayload::Text("migrated".to_string()))
    );

    // Corrupt file must recover safely to empty history without panicking.
    fs::write(&path, b"BADMAGIC").expect("write corrupt");
    let recovered = ClipboardHistory::new(persist_cfg.clone(), Some(path.clone()));
    assert!(recovered.is_empty());

    // Truncated valid-magic file must also recover cleanly.
    fs::write(&path, HISTORY_MAGIC).expect("write truncated");
    let recovered_trunc = ClipboardHistory::new(persist_cfg, Some(path.clone()));
    assert!(recovered_trunc.is_empty());

    cleanup_path(&path);
}

#[test]
fn test_stale_persist_op_does_not_resurrect_cleared_history() {
    let path = temp_history_path("stale_seq");
    cleanup_path(&path);
    let cfg = ClipboardConfig {
        persist: true,
        ..ClipboardConfig::default()
    };
    let history = ClipboardHistory::new(cfg.clone(), Some(path.clone()));
    assert!(
        history
            .record(ClipboardPayload::Text("old".to_string()))
            .is_some()
    );
    assert!(path.exists());

    assert_eq!(history.clear(true), 1);
    assert!(!path.exists());

    // Simulate a delayed seq=1 snapshot arriving after clear(true) persisted seq=2.
    history.flush_stale_snapshot_for_test(path.clone(), 1, "resurrected");
    assert!(!path.exists());

    let reloaded = ClipboardHistory::new(cfg, Some(path.clone()));
    assert_eq!(reloaded.len(), 0);
    cleanup_path(&path);
}

#[test]
fn test_concurrent_history_mutations_keep_entry_count_and_disk_consistent() {
    let path = temp_history_path("concurrent_seq");
    cleanup_path(&path);
    let cfg = ClipboardConfig {
        persist: true,
        max_entries: 50,
        ..ClipboardConfig::default()
    };
    let history = Arc::new(ClipboardHistory::new(cfg.clone(), Some(path.clone())));

    let mut handles = Vec::new();
    for tid in 0..4u32 {
        let h = Arc::clone(&history);
        handles.push(std::thread::spawn(move || {
            for i in 0..12u32 {
                let text = format!("worker-{tid}-item-{i}");
                if let Some(id) = h.record(ClipboardPayload::Text(text)) {
                    if i % 3 == 0 {
                        let _ = h.set_pin(id, true);
                    }
                    if i % 4 == 0 {
                        let _ = h.delete(id);
                    }
                }
                if i == 6 {
                    let _ = h.clear(false);
                }
                let _ = h.len();
            }
        }));
    }
    for handle in handles {
        handle.join().expect("join history worker");
    }

    let snapshot = history.list(None);
    assert_eq!(history.len(), snapshot.entries.len());

    let reloaded = ClipboardHistory::new(cfg, Some(path.clone()));
    let reloaded_snap = reloaded.list(None);
    assert_eq!(reloaded.len(), snapshot.entries.len());
    let expected_ids: Vec<u64> = snapshot.entries.iter().map(|e| e.id).collect();
    let actual_ids: Vec<u64> = reloaded_snap.entries.iter().map(|e| e.id).collect();
    assert_eq!(actual_ids, expected_ids);

    cleanup_path(&path);
}

#[test]
fn test_save_history_file_retries_on_existing_temp_file() {
    let path = temp_history_path("temp_collision");
    cleanup_path(&path);
    let parent = path.parent().expect("parent");
    fs::create_dir_all(parent).expect("create parent");

    let next_counter = HISTORY_TEMP_COUNTER.load(Ordering::Relaxed);
    let colliding = parent.join(format!(
        ".wayloop_clip_tmp_{}_{}.tmp",
        std::process::id(),
        next_counter
    ));
    fs::write(&colliding, b"occupied").expect("seed colliding temp file");

    let cfg = ClipboardConfig {
        persist: true,
        ..ClipboardConfig::default()
    };
    let history = ClipboardHistory::new(cfg.clone(), Some(path.clone()));
    let id = history
        .record(ClipboardPayload::Text("after-collision".to_string()))
        .expect("record must retry past colliding temp file");

    let reloaded = ClipboardHistory::new(cfg, Some(path.clone()));
    assert_eq!(reloaded.len(), 1);
    assert_eq!(
        reloaded.get_payload(id),
        Some(ClipboardPayload::Text("after-collision".to_string()))
    );

    cleanup_path(&path);
}
