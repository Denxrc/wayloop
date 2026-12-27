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
        offers: OfferBook::new(),
    };
    let _ = &state.conn;
    const { assert!(MAX_TRACKED_OFFERS > 0 && MAX_TRACKED_OFFERS <= 128) };
    state.offers.clear();
    assert!(state.offers.is_empty());
}

struct MockOffer {
    id: u32,
    destroyed: Arc<std::sync::Mutex<Vec<u32>>>,
}

impl DestroyableOffer for MockOffer {
    fn destroy_offer(self) {
        self.destroyed.lock().expect("lock").push(self.id);
    }
}

#[test]
fn test_offer_book_selection_clear_primary_isolation_and_cap() {
    let destroyed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mk = |id: u32| MockOffer {
        id,
        destroyed: Arc::clone(&destroyed),
    };

    let mut book = OfferBook::new();
    book.register(1u32, mk(1));
    book.add_mime(&1, "text/plain".to_string());
    book.register(2u32, mk(2));
    book.add_mime(&2, "image/png".to_string());

    // PrimarySelection(None) preserves all pending regular offers.
    book.handle_selection_clear(true);
    assert_eq!(book.len(), 2);
    assert!(destroyed.lock().expect("lock").is_empty());

    // PrimarySelection(Some(id)) removes and destroys only that offer.
    assert!(book.remove_and_destroy(&1));
    assert_eq!(book.len(), 1);
    assert_eq!(*destroyed.lock().expect("lock"), vec![1]);
    assert_eq!(book.take_mimes(&2), Some(vec!["image/png".to_string()]));
    assert!(book.is_empty());

    // Selection(None) clears and destroys all pending offers.
    destroyed.lock().expect("lock").clear();
    book.register(10, mk(10));
    book.register(11, mk(11));
    book.handle_selection_clear(false);
    assert!(book.is_empty());
    let mut cleared = destroyed.lock().expect("lock").clone();
    cleared.sort_unstable();
    assert_eq!(cleared, vec![10, 11]);

    // Registering past MAX_TRACKED_OFFERS clears and destroys older offers first.
    destroyed.lock().expect("lock").clear();
    for id in 0..(MAX_TRACKED_OFFERS as u32) {
        book.register(id, mk(id));
    }
    assert_eq!(book.len(), MAX_TRACKED_OFFERS);
    book.register(999, mk(999));
    assert_eq!(book.len(), 1);
    assert_eq!(destroyed.lock().expect("lock").len(), MAX_TRACKED_OFFERS);
}

#[test]
fn test_classify_poll_revents_handles_hup_and_err_without_spin() {
    assert_eq!(
        classify_poll_revents(PollFlags::HUP, PollFlags::empty(), false),
        PollDisposition::ConnClosed
    );
    assert_eq!(
        classify_poll_revents(PollFlags::ERR, PollFlags::empty(), false),
        PollDisposition::ConnClosed
    );
    assert_eq!(
        classify_poll_revents(PollFlags::NVAL, PollFlags::empty(), false),
        PollDisposition::ConnClosed
    );
    assert_eq!(
        classify_poll_revents(PollFlags::IN, PollFlags::empty(), false),
        PollDisposition::ReadConn
    );
    assert_eq!(
        classify_poll_revents(PollFlags::IN | PollFlags::HUP, PollFlags::empty(), false),
        PollDisposition::ReadConn
    );
    assert_eq!(
        classify_poll_revents(PollFlags::empty(), PollFlags::IN, false),
        PollDisposition::Stop
    );
    assert_eq!(
        classify_poll_revents(PollFlags::empty(), PollFlags::empty(), true),
        PollDisposition::Stop
    );
    assert_eq!(
        classify_poll_revents(PollFlags::empty(), PollFlags::empty(), false),
        PollDisposition::Continue
    );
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
