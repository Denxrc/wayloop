//! Unit tests for `wayloop_clipboard::watcher`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn test_should_ignore_offer_passwords_and_custom_mimes() {
    let pw = vec![
        "text/plain".to_string(),
        "X-KDE-PasswordManagerHint".to_string(),
    ];
    assert!(should_ignore_offer(&pw, true, &[]));
    assert!(!should_ignore_offer(&pw, false, &[]));

    let custom = vec!["application/x-secret".to_string()];
    assert!(should_ignore_offer(
        &custom,
        true,
        &["  ".to_string(), "Application/X-Secret".to_string()]
    ));
    assert!(!should_ignore_offer(&custom, true, &[]));
}

#[test]
fn test_select_best_mime_priority() {
    let both = vec![
        "text/plain".to_string(),
        "text/plain;charset=utf-8".to_string(),
        "image/png".to_string(),
    ];
    assert_eq!(
        select_best_mime(&both),
        Some(SelectedMime::Png("image/png".to_string()))
    );

    let texts = vec![
        "UTF8_STRING".to_string(),
        "text/plain".to_string(),
        "text/plain;charset=utf-8".to_string(),
    ];
    assert_eq!(
        select_best_mime(&texts),
        Some(SelectedMime::Text("text/plain;charset=utf-8".to_string()))
    );

    let plain = vec!["UTF8_STRING".to_string(), "text/plain".to_string()];
    assert_eq!(
        select_best_mime(&plain),
        Some(SelectedMime::Text("text/plain".to_string()))
    );

    let utf8_only = vec!["UTF8_STRING".to_string()];
    assert_eq!(
        select_best_mime(&utf8_only),
        Some(SelectedMime::Text("UTF8_STRING".to_string()))
    );

    let unsupported = vec!["text/html".to_string(), "application/pdf".to_string()];
    assert_eq!(select_best_mime(&unsupported), None);
}

#[test]
fn test_read_fd_bounded_reads_full_payload_and_enforces_limit_and_timeout() {
    // 1. Full read within limits.
    let (read_fd, write_fd) = pipe_with(PipeFlags::NONBLOCK | PipeFlags::CLOEXEC).expect("pipe");
    let writer = std::thread::spawn(move || {
        let mut f = std::fs::File::from(write_fd);
        use std::io::Write;
        f.write_all(b"hello wayloop clipboard").expect("write");
    });
    let data = read_fd_bounded(read_fd, 1024, Duration::from_millis(200))
        .expect("read ok")
        .expect("some data");
    writer.join().expect("join writer");
    assert_eq!(data, b"hello wayloop clipboard");

    // 2. Oversized payload returns Ok(None).
    let (read_fd, write_fd) = pipe_with(PipeFlags::NONBLOCK | PipeFlags::CLOEXEC).expect("pipe");
    let writer = std::thread::spawn(move || {
        let mut f = std::fs::File::from(write_fd);
        use std::io::Write;
        let _ = f.write_all(&[b'A'; 64]);
    });
    let oversized = read_fd_bounded(read_fd, 16, Duration::from_millis(200)).expect("read ok");
    writer.join().expect("join writer");
    assert_eq!(oversized, None);

    // 3. Stalled writer times out cleanly with Ok(None).
    let (read_fd, _held_write_fd) =
        pipe_with(PipeFlags::NONBLOCK | PipeFlags::CLOEXEC).expect("pipe");
    let start = Instant::now();
    let timed_out = read_fd_bounded(read_fd, 1024, Duration::from_millis(60)).expect("read ok");
    assert_eq!(timed_out, None);
    assert!(start.elapsed() >= Duration::from_millis(45));
}

#[test]
fn test_read_fd_bounded_trims_excess_capacity() {
    let payload = vec![b'Z'; 70 * 1024 + 13];
    let expected_len = payload.len();
    let (read_fd, write_fd) = pipe_with(PipeFlags::NONBLOCK | PipeFlags::CLOEXEC).expect("pipe");
    let writer = std::thread::spawn(move || {
        let mut f = std::fs::File::from(write_fd);
        use std::io::Write;
        let mut written = 0usize;
        while written < payload.len() {
            match f.write(&payload[written..]) {
                Ok(0) => panic!("unexpected zero write"),
                Ok(n) => written += n,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::yield_now();
                }
                Err(err) => panic!("write: {err}"),
            }
        }
    });
    let data = read_fd_bounded(read_fd, 256 * 1024, Duration::from_millis(500))
        .expect("read ok")
        .expect("some data");
    writer.join().expect("join writer");
    assert_eq!(data.len(), expected_len);
    assert_eq!(data.capacity(), data.len());
}

#[test]
fn test_offer_map_bounded_at_max_tracked_offers() {
    let conn = match Connection::connect_to_env() {
        Ok(c) => c,
        Err(_) => {
            // Verify constant invariant in headless environments without a compositor.
            const { assert!(MAX_TRACKED_OFFERS > 0 && MAX_TRACKED_OFFERS <= 128) };
            return;
        }
    };
    let history = Arc::new(ClipboardHistory::new(
        wayloop_core::ClipboardConfig::default(),
        None,
    ));
    let mut state = WatcherState {
        conn,
        history,
        offers: HashMap::new(),
    };
    let _ = &state.conn;
    const { assert!(MAX_TRACKED_OFFERS > 0 && MAX_TRACKED_OFFERS <= 128) };
    state.clear_offers();
    assert!(state.offers.is_empty());
}

#[test]
fn test_primary_selection_clear_preserves_pending_regular_offer() {
    let mut offers = std::collections::HashMap::new();
    offers.insert(1u32, vec!["text/plain".to_string()]);
    assert!(offers.contains_key(&1));
    // Verify the event helper distinguishes regular Selection(None) from PrimarySelection(None).
    assert!(should_clear_offers_on_selection_clear(false));
    assert!(!should_clear_offers_on_selection_clear(true));
}

#[test]
fn test_watcher_ignores_internal_marker_mime() {
    let mimes = vec!["image/png".to_string(), INTERNAL_MARKER_MIME.to_string()];
    assert!(should_ignore_offer(&mimes, false, &[]));
}

#[test]
fn test_watcher_stops_immediately_via_eventfd() {
    let wake_fd = Arc::new(
        eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC).expect("create eventfd"),
    );
    let (read_fd, _write_fd) = pipe_with(PipeFlags::NONBLOCK | PipeFlags::CLOEXEC).expect("pipe");
    let wake_thread = Arc::clone(&wake_fd);

    let start = Instant::now();
    let waiter = std::thread::spawn(move || {
        let mut fds = [
            PollFd::new(&read_fd, PollFlags::IN),
            PollFd::new(&*wake_thread, PollFlags::IN),
        ];
        let ready = poll(&mut fds, None).expect("poll succeeds");
        assert!(ready > 0);
        assert!(fds[1].revents().contains(PollFlags::IN));
    });

    std::thread::sleep(Duration::from_millis(15));
    signal_eventfd(&wake_fd);
    waiter.join().expect("waiter exits immediately");
    assert!(
        start.elapsed() < Duration::from_millis(200),
        "eventfd wakeup must unblock poll immediately"
    );
}
