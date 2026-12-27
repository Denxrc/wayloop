//! Unit tests for `wayloop_clipboard`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[derive(Default)]
struct MockBackend {
    callbacks: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
    copied: Mutex<Vec<ClipboardPayload>>,
    fail_next: AtomicBool,
    clear_calls: Mutex<usize>,
}

impl std::fmt::Debug for MockBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockBackend").finish()
    }
}

impl MockBackend {
    fn trigger_clear(&self, index: usize) {
        let mut guard = self.callbacks.lock().expect("mock lock");
        if index < guard.len() {
            let cb = guard.remove(index);
            cb();
        }
    }
}

impl ClipboardBackend for MockBackend {
    fn copy(
        &self,
        payload: ClipboardPayload,
        on_cleared: Box<dyn FnOnce() + Send>,
    ) -> ClipboardResult<()> {
        if self.fail_next.load(Ordering::SeqCst) {
            return Err(ClipboardError::UnsupportedProtocol("mock".to_string()));
        }
        self.copied.lock().expect("copied lock").push(payload);
        self.callbacks.lock().expect("mock lock").push(on_cleared);
        Ok(())
    }

    fn clear(&self) -> ClipboardResult<()> {
        *self.clear_calls.lock().expect("clear lock") += 1;
        Ok(())
    }
}

#[test]
fn test_copy_empty_png_and_text_rejected() {
    let backend = Arc::new(MockBackend::default());
    let manager = ClipboardManager::new(backend);

    assert!(matches!(
        manager.copy_png(Vec::new()),
        Err(ClipboardError::EmptyPayload)
    ));
    assert!(matches!(
        manager.copy_text(String::new()),
        Err(ClipboardError::EmptyPayload)
    ));
    assert!(!manager.has_clipboard_data());
}

#[test]
fn test_generation_guard_prevents_stale_clear() {
    let backend = Arc::new(MockBackend::default());
    let manager = ClipboardManager::new(backend.clone());

    manager
        .copy_png(vec![0x89, b'P', b'N', b'G'])
        .expect("first copy succeeds");
    assert!(manager.has_clipboard_data());

    manager
        .copy_png(vec![0x89, b'P', b'N', b'G', 1])
        .expect("second copy succeeds");
    assert!(manager.has_clipboard_data());

    // Stale clear from first copy must not clear second copy's flag
    backend.trigger_clear(0);
    assert!(
        manager.has_clipboard_data(),
        "stale selection clear must not clear newer selection"
    );

    // Current clear from second copy clears the flag
    backend.trigger_clear(0);
    assert!(!manager.has_clipboard_data());
}

#[test]
fn test_backend_error_resets_flag_only_for_current_generation() {
    let backend = Arc::new(MockBackend::default());
    backend.fail_next.store(true, Ordering::SeqCst);
    let manager = ClipboardManager::new(backend);

    let res = manager.copy_text("hello".to_string());
    assert!(matches!(res, Err(ClipboardError::UnsupportedProtocol(_))));
    assert!(!manager.has_clipboard_data());
}

#[test]
fn test_error_on_second_copy_preserves_first_active_clipboard() {
    let backend = Arc::new(MockBackend::default());
    let manager = ClipboardManager::new(backend.clone());

    manager
        .copy_png(vec![0x89, b'P', b'N', b'G'])
        .expect("first copy succeeds");
    assert!(manager.has_clipboard_data());

    backend.fail_next.store(true, Ordering::SeqCst);
    let res = manager.copy_png(vec![0x89, b'P', b'N', b'G', 2]);
    assert!(matches!(res, Err(ClipboardError::UnsupportedProtocol(_))));
    assert!(
        manager.has_clipboard_data(),
        "failed second copy must not clear active first clipboard selection"
    );

    backend.trigger_clear(0);
    assert!(!manager.has_clipboard_data());
}

#[test]
fn test_wl_backend_options_enable_foreground() {
    assert!(build_copy_options_foreground_enabled());
}

#[derive(Default)]
struct PanicMockBackend {
    callbacks: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
    panic_next: AtomicBool,
}

impl std::fmt::Debug for PanicMockBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PanicMockBackend").finish()
    }
}

impl ClipboardBackend for PanicMockBackend {
    fn copy(
        &self,
        _payload: ClipboardPayload,
        on_cleared: Box<dyn FnOnce() + Send>,
    ) -> ClipboardResult<()> {
        if self.panic_next.swap(false, Ordering::SeqCst) {
            panic!("simulated backend panic during copy");
        }
        self.callbacks.lock().expect("mock lock").push(on_cleared);
        Ok(())
    }
}

#[test]
fn test_backend_panic_does_not_leak_clipboard_state() {
    let backend = Arc::new(PanicMockBackend::default());
    backend.panic_next.store(true, Ordering::SeqCst);
    let manager = Arc::new(ClipboardManager::new(backend.clone()));

    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = manager.copy_text("boom".to_string());
    }));
    assert!(res.is_err());
    assert!(
        !manager.has_clipboard_data(),
        "panic on first copy must roll back has_clipboard_data"
    );

    manager
        .copy_png(vec![0x89, b'P', b'N', b'G'])
        .expect("first healthy copy succeeds");
    assert!(manager.has_clipboard_data());

    backend.panic_next.store(true, Ordering::SeqCst);
    let res2 = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = manager.copy_png(vec![0x89, b'P', b'N', b'G', 2]);
    }));
    assert!(res2.is_err());
    assert!(
        manager.has_clipboard_data(),
        "panic on second copy must preserve first active clipboard selection"
    );

    let cb = backend.callbacks.lock().expect("mock lock").remove(0);
    cb();
    assert!(!manager.has_clipboard_data());
}

#[test]
fn test_copy_records_in_history_and_suppresses_watcher_loopback() {
    let backend = Arc::new(MockBackend::default());
    let history = Arc::new(ClipboardHistory::new(ClipboardConfig::default(), None));
    let manager = ClipboardManager::with_history(backend, Arc::clone(&history));

    manager
        .copy_text("hello history".to_string())
        .expect("copy succeeds");
    assert_eq!(history.len(), 1);

    // Loopback echo from the watcher must be suppressed.
    assert!(
        history
            .record_from_watcher(ClipboardPayload::Text("hello history".to_string()))
            .is_none()
    );
    assert_eq!(history.len(), 1);
}

#[test]
fn test_select_from_history_promotes_and_copies_and_rejects_missing_id() {
    let backend = Arc::new(MockBackend::default());
    let history = Arc::new(ClipboardHistory::new(ClipboardConfig::default(), None));
    let manager = ClipboardManager::with_history(backend.clone(), Arc::clone(&history));

    let id1 = history
        .record(ClipboardPayload::Text("older".to_string()))
        .expect("older");
    let _id2 = history
        .record(ClipboardPayload::Text("newer".to_string()))
        .expect("newer");

    manager.select_from_history(id1).expect("select succeeds");
    assert_eq!(history.list(None).entries[0].id, id1);
    assert_eq!(history.len(), 2);
    assert_eq!(
        backend.copied.lock().expect("copied").last(),
        Some(&ClipboardPayload::Text("older".to_string()))
    );

    assert!(matches!(
        manager.select_from_history(9999),
        Err(ClipboardError::EntryNotFound(9999))
    ));
}

#[test]
fn test_clear_clipboard_calls_backend_and_resets_flag() {
    let backend = Arc::new(MockBackend::default());
    let manager = ClipboardManager::new(backend.clone());

    manager.copy_text("something".to_string()).expect("copy");
    assert!(manager.has_clipboard_data());

    manager.clear_clipboard().expect("clear succeeds");
    assert!(!manager.has_clipboard_data());
    assert_eq!(*backend.clear_calls.lock().expect("clear lock"), 1);
}

#[test]
fn test_failed_copy_does_not_suppress_next_watcher_event() {
    let backend = Arc::new(MockBackend::default());
    backend.fail_next.store(true, Ordering::SeqCst);
    let history = Arc::new(ClipboardHistory::new(ClipboardConfig::default(), None));
    let manager = ClipboardManager::with_history(backend, Arc::clone(&history));

    assert!(manager.copy_text("retry me".to_string()).is_err());
    assert!(
        history
            .record_from_watcher(ClipboardPayload::Text("retry me".to_string()))
            .is_some(),
        "failed backend.copy() must remove its suppressed hash so the next watcher event records"
    );
    assert_eq!(history.len(), 1);
}
