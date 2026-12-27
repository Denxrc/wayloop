//! Native Wayland clipboard watcher using `ext-data-control-v1` with `zwlr-data-control-v1` fallback.

use crate::ClipboardPayload;
use crate::error::ClipboardResult;
use crate::history::ClipboardHistory;
use rustix::event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll};
use rustix::io::Errno;
use rustix::pipe::{PipeFlags, pipe_with};
use std::collections::HashMap;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tracing::{debug, warn};
use wayland_client::backend::{ObjectData, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self, ExtDataControlOfferV1},
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1::{self, ZwlrDataControlDeviceV1},
    zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
    zwlr_data_control_offer_v1::{self, ZwlrDataControlOfferV1},
};
use wayloop_core::is_valid_png_header;

/// Well-known password manager sensitivity hint MIME type.
const PASSWORD_HINT_MIME: &str = "x-kde-passwordManagerHint";
/// Marker MIME attached to Wayloop's own clipboard selections so the watcher skips them before `receive()`.
pub const INTERNAL_MARKER_MIME: &str = "application/x-wayloop-internal";
/// Maximum time allowed to read clipboard bytes from a source client pipe.
const PIPE_READ_TIMEOUT: Duration = Duration::from_secs(2);
/// Read chunk size for non-blocking pipe transfers.
const READ_CHUNK_SIZE: usize = 64 * 1024;
/// Upper bound on pending Wayland data offers tracked in memory before clearing stale entries.
const MAX_TRACKED_OFFERS: usize = 64;

/// Selected MIME type and logical payload category for a clipboard offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectedMime {
    /// PNG image MIME type (`image/png`).
    Png(String),
    /// UTF-8 plain text MIME type.
    Text(String),
}

/// Returns `true` when an offer carries Wayloop's internal marker, a password hint, or an ignored MIME.
pub fn should_ignore_offer(
    mimes: &[String],
    ignore_passwords: bool,
    ignore_mime_types: &[String],
) -> bool {
    for mime in mimes {
        if mime.eq_ignore_ascii_case(INTERNAL_MARKER_MIME) {
            return true;
        }
        if ignore_passwords && mime.eq_ignore_ascii_case(PASSWORD_HINT_MIME) {
            return true;
        }
        if ignore_mime_types
            .iter()
            .any(|ignored| !ignored.trim().is_empty() && mime.eq_ignore_ascii_case(ignored.trim()))
        {
            return true;
        }
    }
    false
}

/// Selects the preferred MIME type from an offer using PNG-first, then UTF-8 text priority.
pub fn select_best_mime(mimes: &[String]) -> Option<SelectedMime> {
    if let Some(m) = mimes.iter().find(|m| m.eq_ignore_ascii_case("image/png")) {
        return Some(SelectedMime::Png(m.clone()));
    }
    for candidate in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"] {
        if let Some(m) = mimes.iter().find(|m| m.eq_ignore_ascii_case(candidate)) {
            return Some(SelectedMime::Text(m.clone()));
        }
    }
    None
}

/// Reads from a non-blocking pipe fd up to `max_bytes` before `timeout` expires.
///
/// Returns `Ok(Some(bytes))` on EOF within limits, `Ok(None)` when oversized or timed out.
pub fn read_fd_bounded(
    fd: OwnedFd,
    max_bytes: usize,
    timeout: Duration,
) -> std::io::Result<Option<Vec<u8>>> {
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    let mut chunk = [0u8; READ_CHUNK_SIZE];

    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Ok(None);
        };
        if remaining.is_zero() {
            return Ok(None);
        }

        let ts = Timespec {
            tv_sec: i64::try_from(remaining.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(remaining.subsec_nanos()),
        };
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        match poll(&mut fds, Some(&ts)) {
            Ok(0) => return Ok(None),
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(err) => return Err(std::io::Error::from_raw_os_error(err.raw_os_error())),
        }

        loop {
            match rustix::io::read(&fd, &mut chunk) {
                Ok(0) => {
                    out.shrink_to_fit();
                    return Ok(Some(out));
                }
                Ok(n) => {
                    let next_len = match out.len().checked_add(n) {
                        Some(len) if len <= max_bytes => len,
                        _ => return Ok(None),
                    };
                    out.reserve(next_len.saturating_sub(out.len()));
                    out.extend_from_slice(&chunk[..n]);
                }
                Err(Errno::AGAIN) => break,
                Err(Errno::INTR) => continue,
                Err(err) => return Err(std::io::Error::from_raw_os_error(err.raw_os_error())),
            }
        }
    }
}

fn signal_eventfd(fd: &OwnedFd) {
    let val = 1u64.to_ne_bytes();
    let _ = rustix::io::write(fd, &val);
}

/// Handle controlling the lifetime of the background Wayland clipboard watcher thread.
#[derive(Debug)]
pub struct WatcherHandle {
    stop_flag: Arc<AtomicBool>,
    wake_fd: Arc<OwnedFd>,
    join: Option<JoinHandle<()>>,
}

impl WatcherHandle {
    /// Signals the watcher thread to stop immediately via `eventfd`.
    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Release);
        signal_eventfd(&self.wake_fd);
    }

    /// Signals stop and waits for the watcher thread to exit.
    pub fn stop_and_join(mut self) {
        self.stop();
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WatcherHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Spawns the dedicated background OS thread watching regular Wayland clipboard selections.
pub fn spawn_clipboard_watcher(history: Arc<ClipboardHistory>) -> ClipboardResult<WatcherHandle> {
    let stop_flag = Arc::new(AtomicBool::new(false));
    let wake_fd = Arc::new(
        eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC)
            .map_err(|err| std::io::Error::from_raw_os_error(err.raw_os_error()))?,
    );
    let thread_stop = Arc::clone(&stop_flag);
    let thread_wake = Arc::clone(&wake_fd);

    let join = std::thread::Builder::new()
        .name("wayloop-clip-watch".to_string())
        .spawn(move || {
            run_watcher_loop(history, thread_stop, thread_wake);
        })?;

    Ok(WatcherHandle {
        stop_flag,
        wake_fd,
        join: Some(join),
    })
}

/// Returns `true` only when the regular `Selection` (not `PrimarySelection`) was cleared.
pub(super) const fn should_clear_offers_on_selection_clear(is_primary: bool) -> bool {
    !is_primary
}

enum OfferProxy {
    Ext(ExtDataControlOfferV1),
    Wlr(ZwlrDataControlOfferV1),
}

impl OfferProxy {
    fn destroy(self) {
        match self {
            Self::Ext(offer) => offer.destroy(),
            Self::Wlr(offer) => offer.destroy(),
        }
    }
}

struct TrackedOffer {
    proxy: OfferProxy,
    mimes: Vec<String>,
}

struct WatcherState {
    conn: Connection,
    history: Arc<ClipboardHistory>,
    offers: HashMap<ObjectId, TrackedOffer>,
}

impl WatcherState {
    fn register_offer(&mut self, id: ObjectId, proxy: OfferProxy) {
        if self.offers.len() >= MAX_TRACKED_OFFERS {
            self.clear_offers();
        }
        if let Some(prev) = self.offers.insert(
            id,
            TrackedOffer {
                proxy,
                mimes: Vec::new(),
            },
        ) {
            prev.proxy.destroy();
        }
    }

    fn clear_offers(&mut self) {
        for (_, tracked) in self.offers.drain() {
            tracked.proxy.destroy();
        }
        if self.offers.capacity() > 16 {
            self.offers.shrink_to_fit();
        }
    }

    fn handle_offer_mime(&mut self, id: &ObjectId, mime_type: String) {
        if let Some(tracked) = self.offers.get_mut(id) {
            tracked.mimes.push(mime_type);
        }
    }

    fn take_selected_mime(&mut self, id: &ObjectId) -> Option<(SelectedMime, usize)> {
        let tracked = self.offers.remove(id)?;
        let cfg = self.history.config_snapshot();
        if !cfg.enabled {
            return None;
        }
        if should_ignore_offer(&tracked.mimes, cfg.ignore_passwords, &cfg.ignore_mime_types) {
            debug!("Ignoring sensitive or excluded clipboard offer");
            return None;
        }
        let selected = select_best_mime(&tracked.mimes)?;
        let max_bytes = cfg
            .effective_max_entry_bytes()
            .min(cfg.effective_max_memory_bytes());
        Some((selected, max_bytes))
    }

    fn record_bytes(&self, selected: SelectedMime, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        match selected {
            SelectedMime::Png(_) => {
                if is_valid_png_header(&bytes) {
                    let _ = self
                        .history
                        .record_from_watcher(ClipboardPayload::Png(Arc::from(bytes)));
                }
            }
            SelectedMime::Text(_) => {
                if let Ok(text) = String::from_utf8(bytes)
                    && !text.is_empty()
                {
                    let _ = self
                        .history
                        .record_from_watcher(ClipboardPayload::Text(text));
                }
            }
        }
    }
}

fn receive_from_offer<F>(
    conn: &Connection,
    mime: &str,
    max_bytes: usize,
    send_receive: F,
) -> Option<Vec<u8>>
where
    F: FnOnce(String, std::os::fd::BorrowedFd<'_>),
{
    let (read_fd, write_fd) = pipe_with(PipeFlags::NONBLOCK | PipeFlags::CLOEXEC).ok()?;
    send_receive(mime.to_string(), write_fd.as_fd());
    drop(write_fd);
    let _ = conn.flush();

    match read_fd_bounded(read_fd, max_bytes, PIPE_READ_TIMEOUT) {
        Ok(Some(bytes)) => Some(bytes),
        Ok(None) => {
            debug!(
                mime,
                max_bytes, "Skipped oversized or timed-out clipboard offer"
            );
            None
        }
        Err(err) => {
            warn!(mime, error = %err, "Failed reading clipboard offer pipe");
            None
        }
    }
}

fn run_watcher_loop(
    history: Arc<ClipboardHistory>,
    stop_flag: Arc<AtomicBool>,
    wake_fd: Arc<OwnedFd>,
) {
    let conn = match Connection::connect_to_env() {
        Ok(c) => c,
        Err(err) => {
            warn!(error = %err, "Clipboard watcher could not connect to Wayland display");
            return;
        }
    };

    let (globals, mut queue) = match registry_queue_init::<WatcherState>(&conn) {
        Ok(pair) => pair,
        Err(err) => {
            warn!(error = %err, "Clipboard watcher registry initialization failed");
            return;
        }
    };
    let qh = queue.handle();

    let Ok(seat) = globals.bind::<WlSeat, _, _>(&qh, 1..=9, ()) else {
        warn!("Clipboard watcher found no wl_seat global");
        return;
    };

    let ext_mgr = globals
        .bind::<ExtDataControlManagerV1, _, _>(&qh, 1..=1, ())
        .ok();
    let mut _ext_device = None;
    let mut _wlr_device = None;

    if let Some(mgr) = &ext_mgr {
        _ext_device = Some(mgr.get_data_device(&seat, &qh, ()));
        debug!("Clipboard watcher attached via ext-data-control-v1");
    } else if let Ok(mgr) = globals.bind::<ZwlrDataControlManagerV1, _, _>(&qh, 1..=2, ()) {
        _wlr_device = Some(mgr.get_data_device(&seat, &qh, ()));
        debug!("Clipboard watcher attached via zwlr-data-control-v1");
    } else {
        warn!("Compositor exposes neither ext-data-control-v1 nor zwlr-data-control-v1");
        return;
    }

    let mut state = WatcherState {
        conn: conn.clone(),
        history,
        offers: HashMap::new(),
    };

    let _ = queue.roundtrip(&mut state);

    while !stop_flag.load(Ordering::Acquire) {
        if let Err(err) = queue.flush() {
            warn!(error = %err, "Clipboard watcher flush failed");
            break;
        }
        if let Err(err) = queue.dispatch_pending(&mut state) {
            warn!(error = %err, "Clipboard watcher dispatch failed");
            break;
        }
        if let Some(guard) = queue.prepare_read() {
            let conn_fd = guard.connection_fd();
            // Block indefinitely with zero idle CPU wakeups until Wayland data or eventfd stop arrives.
            let mut fds = [
                PollFd::new(&conn_fd, PollFlags::IN),
                PollFd::new(&*wake_fd, PollFlags::IN),
            ];
            match poll(&mut fds, None) {
                Ok(_) => {
                    let wake_ready = fds[1].revents().contains(PollFlags::IN);
                    let conn_ready = fds[0].revents().contains(PollFlags::IN);
                    if wake_ready || stop_flag.load(Ordering::Acquire) {
                        drop(guard);
                        break;
                    }
                    if conn_ready {
                        if let Err(err) = guard.read() {
                            warn!(error = %err, "Clipboard watcher socket read failed");
                            break;
                        }
                    } else {
                        drop(guard);
                    }
                }
                Err(Errno::INTR) => {
                    drop(guard);
                }
                Err(err) => {
                    drop(guard);
                    warn!(error = %err, "Clipboard watcher poll failed");
                    break;
                }
            }
        }
    }

    debug!("Clipboard watcher thread exiting");
}

impl Dispatch<WlRegistry, GlobalListContents> for WatcherState {
    fn event(
        _state: &mut Self,
        _proxy: &WlRegistry,
        _event: wayland_client::protocol::wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for WatcherState {
    fn event(
        _state: &mut Self,
        _proxy: &WlSeat,
        _event: wayland_client::protocol::wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlManagerV1, ()> for WatcherState {
    fn event(
        _state: &mut Self,
        _proxy: &ExtDataControlManagerV1,
        _event: wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for WatcherState {
    fn event_created_child(opcode: u16, qhandle: &QueueHandle<Self>) -> Arc<dyn ObjectData> {
        if opcode == ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE {
            qhandle.make_data::<ExtDataControlOfferV1, _>(())
        } else {
            warn!(
                opcode,
                "Unexpected child opcode on ext_data_control_device_v1"
            );
            qhandle.make_data::<ExtDataControlOfferV1, _>(())
        }
    }

    fn event(
        state: &mut Self,
        _proxy: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_device_v1::Event::DataOffer { id } => {
                state.register_offer(id.id(), OfferProxy::Ext(id));
            }
            ext_data_control_device_v1::Event::Selection { id: Some(offer) } => {
                let obj_id = offer.id();
                if let Some((selected, max_bytes)) = state.take_selected_mime(&obj_id) {
                    let mime = match &selected {
                        SelectedMime::Png(m) | SelectedMime::Text(m) => m.as_str(),
                    };
                    if let Some(bytes) =
                        receive_from_offer(&state.conn, mime, max_bytes, |m, fd| {
                            offer.receive(m, fd);
                        })
                    {
                        state.record_bytes(selected, bytes);
                    }
                }
                offer.destroy();
            }
            ext_data_control_device_v1::Event::Selection { id: None } => {
                if should_clear_offers_on_selection_clear(false) {
                    state.clear_offers();
                }
            }
            ext_data_control_device_v1::Event::PrimarySelection { id: None } => {
                if should_clear_offers_on_selection_clear(true) {
                    state.clear_offers();
                }
            }
            ext_data_control_device_v1::Event::PrimarySelection { id: Some(offer) } => {
                if let Some(tracked) = state.offers.remove(&offer.id()) {
                    tracked.proxy.destroy();
                } else {
                    offer.destroy();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtDataControlOfferV1, ()> for WatcherState {
    fn event(
        state: &mut Self,
        proxy: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event {
            state.handle_offer_mime(&proxy.id(), mime_type);
        }
    }
}

impl Dispatch<ZwlrDataControlManagerV1, ()> for WatcherState {
    fn event(
        _state: &mut Self,
        _proxy: &ZwlrDataControlManagerV1,
        _event: wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrDataControlDeviceV1, ()> for WatcherState {
    fn event_created_child(opcode: u16, qhandle: &QueueHandle<Self>) -> Arc<dyn ObjectData> {
        if opcode == zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE {
            qhandle.make_data::<ZwlrDataControlOfferV1, _>(())
        } else {
            warn!(
                opcode,
                "Unexpected child opcode on zwlr_data_control_device_v1"
            );
            qhandle.make_data::<ZwlrDataControlOfferV1, _>(())
        }
    }

    fn event(
        state: &mut Self,
        _proxy: &ZwlrDataControlDeviceV1,
        event: zwlr_data_control_device_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_data_control_device_v1::Event::DataOffer { id } => {
                state.register_offer(id.id(), OfferProxy::Wlr(id));
            }
            zwlr_data_control_device_v1::Event::Selection { id: Some(offer) } => {
                let obj_id = offer.id();
                if let Some((selected, max_bytes)) = state.take_selected_mime(&obj_id) {
                    let mime = match &selected {
                        SelectedMime::Png(m) | SelectedMime::Text(m) => m.as_str(),
                    };
                    if let Some(bytes) =
                        receive_from_offer(&state.conn, mime, max_bytes, |m, fd| {
                            offer.receive(m, fd);
                        })
                    {
                        state.record_bytes(selected, bytes);
                    }
                }
                offer.destroy();
            }
            zwlr_data_control_device_v1::Event::Selection { id: None } => {
                if should_clear_offers_on_selection_clear(false) {
                    state.clear_offers();
                }
            }
            zwlr_data_control_device_v1::Event::PrimarySelection { id: None } => {
                if should_clear_offers_on_selection_clear(true) {
                    state.clear_offers();
                }
            }
            zwlr_data_control_device_v1::Event::PrimarySelection { id: Some(offer) } => {
                if let Some(tracked) = state.offers.remove(&offer.id()) {
                    tracked.proxy.destroy();
                } else {
                    offer.destroy();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrDataControlOfferV1, ()> for WatcherState {
    fn event(
        state: &mut Self,
        proxy: &ZwlrDataControlOfferV1,
        event: zwlr_data_control_offer_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zwlr_data_control_offer_v1::Event::Offer { mime_type } = event {
            state.handle_offer_mime(&proxy.id(), mime_type);
        }
    }
}

#[cfg(test)]
#[path = "watcher_test.rs"]
mod tests;
