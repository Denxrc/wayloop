//! Wayland layer-shell event loop and input handlers for the clipboard history picker.

use super::controller::{ClipPickerController, now_unix_secs};
use super::ipc::UnixClipIpcClient;
use super::layout::{
    ClipPickerLayout, compute_clip_picker_layout, compute_clip_picker_surface_size,
};
use super::render::render_clip_picker_with_filtered;
use super::{ClipPickerOptions, SCROLL_THRESHOLD};
use crate::error::{OverlayError, OverlayResult};
use crate::render::{
    ShmTargetFormat, blit_pixmap_to_shm, compute_buffer_dimensions, select_shm_format,
};
use crate::text::TextRenderer;
use calloop::{
    EventLoop, LoopHandle, LoopSignal, RegistrationToken,
    signals::{Signal, Signals},
    timer::{TimeoutAction, Timer},
};
use calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_keyboard, delegate_layer, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{BTN_LEFT, BTN_RIGHT, PointerEvent, PointerEventKind, PointerHandler},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{
        Shm, ShmHandler,
        slot::{Buffer, SlotPool},
    },
};
use std::time::{Duration, Instant};
use tiny_skia::{Pixmap, PixmapMut};
use tracing::{debug, trace, warn};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface},
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::{self, WpFractionalScaleManagerV1},
        wp_fractional_scale_v1::{self, WpFractionalScaleV1},
    },
    keyboard_shortcuts_inhibit::zv1::client::{
        zwp_keyboard_shortcuts_inhibit_manager_v1::{self, ZwpKeyboardShortcutsInhibitManagerV1},
        zwp_keyboard_shortcuts_inhibitor_v1::{self, ZwpKeyboardShortcutsInhibitorV1},
    },
    viewporter::client::{
        wp_viewport::{self, WpViewport},
        wp_viewporter::{self, WpViewporter},
    },
};
use wayloop_core::{ClipEntryKind, MaterialPalette, Messages, get_messages, resolve_theme};

struct ClipUiState {
    registry_state: RegistryState,
    output_state: OutputState,
    seat_state: SeatState,
    shm: Shm,
    qh: QueueHandle<Self>,
    loop_handle: LoopHandle<'static, Self>,
    loop_signal: LoopSignal,
    clear_confirm_timer: Option<RegistrationToken>,
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    _fractional_scale: Option<WpFractionalScaleV1>,
    _shortcuts_inhibitor: Option<ZwpKeyboardShortcutsInhibitorV1>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    modifiers: Modifiers,
    pool: Option<SlotPool>,
    pool_size: usize,
    buffer: Option<Buffer>,
    fallback_pixmap: Option<Pixmap>,
    shm_format: ShmTargetFormat,
    default_width: u32,
    default_height: u32,
    logical_width: u32,
    logical_height: u32,
    scale_120: Option<u32>,
    integer_scale: i32,
    configured: bool,
    dirty: bool,
    frame_pending: bool,
    scroll_accum: f64,
    last_activity: Instant,
    idle_timeout_secs: u64,
    msgs: &'static Messages,
    palette: MaterialPalette,
    text_renderer: TextRenderer,
    ipc: UnixClipIpcClient,
    ctrl: ClipPickerController,
    last_layout: Option<ClipPickerLayout>,
}

impl ClipUiState {
    fn touch_activity(&mut self) {
        self.last_activity = Instant::now();
    }

    fn sync_clear_confirm_timer(&mut self) {
        if let Some(token) = self.clear_confirm_timer.take() {
            self.loop_handle.remove(token);
        }
        let Some(remaining) = self.ctrl.clear_confirm_remaining() else {
            return;
        };
        let timer = Timer::from_duration(remaining);
        if let Ok(token) = self.loop_handle.insert_source(timer, |_dl, _meta, st| {
            // Re-arm if calloop/timerfd wakes slightly ahead of CLEAR_CONFIRM_WINDOW.
            if let Some(rem) = st.ctrl.clear_confirm_remaining() {
                return TimeoutAction::ToDuration(rem);
            }
            if st.ctrl.expire_clear_confirm() {
                st.dirty = true;
            }
            st.clear_confirm_timer = None;
            TimeoutAction::Drop
        }) {
            self.clear_confirm_timer = Some(token);
        }
    }

    fn current_max_rows(&self) -> usize {
        self.last_layout
            .as_ref()
            .map(|l| l.max_visible_rows)
            .unwrap_or(6)
    }

    fn render_if_needed(&mut self) {
        if !self.configured || !self.dirty || self.frame_pending {
            return;
        }
        let (still_animating, should_exit) = self.ctrl.tick_animation(Instant::now());
        if should_exit {
            self.loop_signal.stop();
            return;
        }

        let filtered = self.ctrl.filtered_indices_cached().to_vec();
        let layout = compute_clip_picker_layout(
            (self.logical_width.max(1), self.logical_height.max(1)),
            self.ctrl.config.theme.font_size,
            &self.ctrl.entries,
            &filtered,
            self.ctrl.scroll_offset,
        );

        // Lazily fetch PNG thumbnails for visible image rows (cached even on error).
        for row in &layout.visible_rows {
            let is_img = self
                .ctrl
                .entries
                .get(row.entry_index)
                .is_some_and(|e| e.kind == ClipEntryKind::Image);
            if is_img {
                self.ctrl.ensure_preview_loaded(row.entry_id, &self.ipc);
            }
        }

        let has_viewporter = self.viewport.is_some();
        let (buf_w, buf_h) = compute_buffer_dimensions(
            self.logical_width,
            self.logical_height,
            self.scale_120,
            self.integer_scale,
            None,
            has_viewporter,
        );

        let stride = match buf_w.checked_mul(4) {
            Some(s) => s,
            None => return,
        };
        let byte_size = match (stride as usize).checked_mul(buf_h as usize) {
            Some(b) if b > 0 => b,
            _ => return,
        };
        if self.pool.is_none() || self.pool_size < byte_size {
            self.buffer = None;
            match SlotPool::new(byte_size, &self.shm) {
                Ok(pool) => {
                    self.pool = Some(pool);
                    self.pool_size = byte_size;
                }
                Err(err) => {
                    warn!(error = %err, "Failed allocating clipboard picker SHM pool");
                    return;
                }
            }
        }
        let Some(pool) = self.pool.as_mut() else {
            return;
        };

        let buf_w_i32 = buf_w as i32;
        let buf_h_i32 = buf_h as i32;
        let stride_i32 = stride as i32;
        let needs_new_buf = match self.buffer.as_ref() {
            Some(existing) => existing.height() != buf_h_i32 || existing.stride() != stride_i32,
            None => true,
        };
        if needs_new_buf {
            self.buffer = None;
        }
        let buffer = if let Some(buf) = self.buffer.take() {
            buf
        } else {
            match pool.create_buffer(
                buf_w_i32,
                buf_h_i32,
                stride_i32,
                self.shm_format.wl_format(),
            ) {
                Ok((buf, _canvas)) => buf,
                Err(err) => {
                    warn!(error = %err, "Failed creating clipboard picker SHM buffer");
                    return;
                }
            }
        };
        let (active_buf, canvas) = if pool.canvas(&buffer).is_some() {
            let Some(c) = pool.canvas(&buffer) else {
                return;
            };
            (buffer, c)
        } else {
            self.buffer = Some(buffer);
            match pool.create_buffer(
                buf_w_i32,
                buf_h_i32,
                stride_i32,
                self.shm_format.wl_format(),
            ) {
                Ok(pair) => pair,
                Err(err) => {
                    warn!(error = %err, "Failed allocating double-buffer slot for clipboard picker");
                    return;
                }
            }
        };

        let eff_scale = buf_w as f32 / self.logical_width.max(1) as f32;
        let now_unix = now_unix_secs();
        if self.shm_format == ShmTargetFormat::Abgr8888 {
            self.fallback_pixmap = None;
            let Some(slice) = canvas.get_mut(..byte_size) else {
                self.buffer = Some(active_buf);
                return;
            };
            let Some(mut target) = PixmapMut::from_bytes(slice, buf_w.max(1), buf_h.max(1)) else {
                self.buffer = Some(active_buf);
                return;
            };
            render_clip_picker_with_filtered(
                &mut target,
                &layout,
                &self.ctrl,
                &filtered,
                self.palette,
                self.msgs,
                &self.text_renderer,
                eff_scale,
                now_unix,
            );
        } else {
            let needs_pm = match self.fallback_pixmap.as_ref() {
                Some(pm) => pm.width() != buf_w.max(1) || pm.height() != buf_h.max(1),
                None => true,
            };
            if needs_pm {
                self.fallback_pixmap = Pixmap::new(buf_w.max(1), buf_h.max(1));
            }
            let Some(pixmap) = self.fallback_pixmap.as_mut() else {
                self.buffer = Some(active_buf);
                return;
            };
            render_clip_picker_with_filtered(
                &mut pixmap.as_mut(),
                &layout,
                &self.ctrl,
                &filtered,
                self.palette,
                self.msgs,
                &self.text_renderer,
                eff_scale,
                now_unix,
            );
            if let Err(err) = blit_pixmap_to_shm(pixmap, canvas, self.shm_format) {
                warn!(error = %err, "Failed blitting clipboard picker frame to SHM buffer");
                self.buffer = Some(active_buf);
                return;
            }
        }
        self.last_layout = Some(layout);

        let wl_surface = self.layer.wl_surface();
        if let Some(vp) = &self.viewport {
            vp.set_destination(
                self.logical_width.max(1) as i32,
                self.logical_height.max(1) as i32,
            );
        } else {
            wl_surface.set_buffer_scale(self.integer_scale.max(1));
        }

        wl_surface.damage_buffer(0, 0, buf_w_i32, buf_h_i32);
        if active_buf.attach_to(wl_surface).is_ok() {
            if still_animating {
                wl_surface.frame(&self.qh, wl_surface.clone());
                self.frame_pending = true;
                self.dirty = true;
            } else {
                self.dirty = false;
            }
            self.layer.commit();
        }
        self.buffer = Some(active_buf);
    }
}

/// Runs the short-lived interactive clipboard history picker (`wayloop __clip`).
pub fn run_clip_picker(options: ClipPickerOptions) -> OverlayResult<()> {
    let conn = Connection::connect_to_env()
        .map_err(|err| OverlayError::WaylandConnection(err.to_string()))?;
    let (globals, mut event_queue) = registry_queue_init::<ClipUiState>(&conn).map_err(|err| {
        OverlayError::WaylandConnection(format!("registry initialization failed: {err}"))
    })?;
    let qh = event_queue.handle();

    let compositor = CompositorState::bind(&globals, &qh)
        .map_err(|_| OverlayError::UnsupportedProtocol("wl_compositor"))?;
    let layer_shell = LayerShell::bind(&globals, &qh)
        .map_err(|_| OverlayError::UnsupportedProtocol("zwlr_layer_shell_v1"))?;
    let shm = Shm::bind(&globals, &qh).map_err(|_| OverlayError::UnsupportedProtocol("wl_shm"))?;
    let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, ()).ok();
    let fractional_scale_mgr = globals
        .bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, ())
        .ok();
    let shortcuts_inhibit_mgr = globals
        .bind::<ZwpKeyboardShortcutsInhibitManagerV1, _, _>(&qh, 1..=1, ())
        .ok();

    let mut event_loop: EventLoop<ClipUiState> =
        EventLoop::try_new().map_err(|err| OverlayError::EventLoop(err.to_string()))?;
    let loop_handle = event_loop.handle();
    let loop_signal = event_loop.get_signal();

    let (surf_w, surf_h) = compute_clip_picker_surface_size(options.config.theme.font_size);
    let wl_surface = compositor.create_surface(&qh);
    let layer = layer_shell.create_layer_surface(
        &qh,
        wl_surface.clone(),
        Layer::Overlay,
        Some("wayloop-clip"),
        None,
    );
    layer.set_anchor(Anchor::empty());
    layer.set_exclusive_zone(-1);
    layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    layer.set_size(surf_w, surf_h);
    layer.commit();

    let viewport = viewporter
        .as_ref()
        .map(|vp| vp.get_viewport(&wl_surface, &qh, ()));
    let fractional_scale = fractional_scale_mgr
        .as_ref()
        .map(|fm| fm.get_fractional_scale(&wl_surface, &qh, ()));

    let seat_state = SeatState::new(&globals, &qh);
    let max_payload = options.config.security.effective_max_ipc_payload_bytes();
    let ipc = UnixClipIpcClient::new(options.socket_path, max_payload);
    let mut ctrl = ClipPickerController::new(options.config.clone());
    ctrl.refresh(&ipc);

    let resolved_theme = resolve_theme(&options.config.theme);
    let text_renderer = TextRenderer::load_system_font(&options.config.theme.font_family);
    let msgs = get_messages(options.language);
    let idle_timeout_secs = options.config.security.overlay_idle_timeout_secs;

    let mut state = ClipUiState {
        registry_state: RegistryState::new(&globals),
        output_state: OutputState::new(&globals, &qh),
        seat_state,
        shm,
        qh: qh.clone(),
        loop_handle: loop_handle.clone(),
        loop_signal,
        clear_confirm_timer: None,
        layer,
        viewport,
        _fractional_scale: fractional_scale,
        _shortcuts_inhibitor: None,
        keyboard: None,
        pointer: None,
        modifiers: Modifiers::default(),
        pool: None,
        pool_size: 0,
        buffer: None,
        fallback_pixmap: None,
        shm_format: ShmTargetFormat::Abgr8888,
        default_width: surf_w,
        default_height: surf_h,
        logical_width: 0,
        logical_height: 0,
        scale_120: None,
        integer_scale: 1,
        configured: false,
        dirty: false,
        frame_pending: false,
        scroll_accum: 0.0,
        last_activity: Instant::now(),
        idle_timeout_secs,
        msgs,
        palette: resolved_theme.palette,
        text_renderer,
        ipc,
        ctrl,
        last_layout: None,
    };

    let _ = event_queue.roundtrip(&mut state);
    state.shm_format = select_shm_format(state.shm.formats());

    if options.config.security.inhibit_shortcuts
        && let Some(mgr) = shortcuts_inhibit_mgr.as_ref()
        && let Some(seat) = state.seat_state.seats().next()
    {
        state._shortcuts_inhibitor =
            Some(mgr.inhibit_shortcuts(state.layer.wl_surface(), &seat, &qh, ()));
    }

    WaylandSource::new(conn.clone(), event_queue)
        .insert(loop_handle.clone())
        .map_err(|err| OverlayError::EventLoop(format!("WaylandSource insert failed: {err}")))?;

    let signals = Signals::new(&[Signal::SIGTERM, Signal::SIGINT])
        .map_err(|err| OverlayError::EventLoop(format!("signal source failed: {err}")))?;
    loop_handle
        .insert_source(signals, |event, _meta, st| {
            debug!(signal = ?event.signal(), "Clipboard picker received termination signal");
            st.loop_signal.stop();
        })
        .map_err(|err| OverlayError::EventLoop(format!("signal insert failed: {err}")))?;

    if idle_timeout_secs > 0 {
        let timer = Timer::from_duration(Duration::from_secs(idle_timeout_secs));
        loop_handle
            .insert_source(timer, |_dl, _meta, st| {
                let limit = Duration::from_secs(st.idle_timeout_secs);
                match limit.checked_sub(st.last_activity.elapsed()) {
                    Some(rem) => TimeoutAction::ToDuration(rem),
                    None => {
                        st.loop_signal.stop();
                        TimeoutAction::Drop
                    }
                }
            })
            .map_err(|err| OverlayError::EventLoop(format!("watchdog insert failed: {err}")))?;
    }

    let _ = conn.flush();
    event_loop
        .run(None, &mut state, |st| {
            st.render_if_needed();
        })
        .map_err(|err| OverlayError::EventLoop(format!("event loop dispatch error: {err}")))?;

    Ok(())
}

impl CompositorHandler for ClipUiState {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        self.integer_scale = new_factor.max(1);
        self.dirty = true;
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        self.frame_pending = false;
        if !self.ctrl.open_progress.is_settled() || self.ctrl.closing {
            self.dirty = true;
        }
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for ClipUiState {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }
    fn update_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }
    fn output_destroyed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }
}

impl LayerShellHandler for ClipUiState {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _layer: &LayerSurface) {
        self.loop_signal.stop();
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        if configure.new_size.0 > 0 {
            self.logical_width = configure.new_size.0;
        }
        if configure.new_size.1 > 0 {
            self.logical_height = configure.new_size.1;
        }
        if self.logical_width == 0 {
            self.logical_width = self.default_width;
        }
        if self.logical_height == 0 {
            self.logical_height = self.default_height;
        }
        self.configured = true;
        self.dirty = true;
    }
}

impl SeatHandler for ClipUiState {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _seat: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self.seat_state.get_keyboard(qh, &seat, None).ok();
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
        }
    }

    fn remove_capability(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard
            && let Some(kb) = self.keyboard.take()
        {
            kb.release();
        }
        if capability == Capability::Pointer
            && let Some(ptr) = self.pointer.take()
        {
            ptr.release();
        }
    }

    fn remove_seat(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _seat: wl_seat::WlSeat) {
    }
}

impl KeyboardHandler for ClipUiState {
    fn enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _surface: &wl_surface::WlSurface,
        _serial: u32,
        _raw: &[u32],
        _keysyms: &[Keysym],
    ) {
        trace!("Clipboard picker acquired keyboard focus");
    }

    fn leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _surface: &wl_surface::WlSurface,
        _serial: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        event: KeyEvent,
    ) {
        self.touch_activity();
        let vis = self.current_max_rows();

        match event.keysym {
            Keysym::Escape => {
                if self.ctrl.closing {
                    self.loop_signal.stop();
                } else if !self.ctrl.query.is_empty() {
                    self.ctrl.clear_query();
                    self.dirty = true;
                } else {
                    self.ctrl.begin_close();
                    self.dirty = true;
                }
            }
            Keysym::Return | Keysym::KP_Enter => {
                if self.ctrl.select_current(&self.ipc) {
                    self.ctrl.begin_close();
                    self.dirty = true;
                } else {
                    self.dirty = true;
                }
            }
            Keysym::Up => {
                self.ctrl.move_selection(-1, vis);
                self.dirty = true;
            }
            Keysym::Down => {
                self.ctrl.move_selection(1, vis);
                self.dirty = true;
            }
            Keysym::Page_Up => {
                self.ctrl.move_selection(-(vis as i32), vis);
                self.dirty = true;
            }
            Keysym::Page_Down => {
                self.ctrl.move_selection(vis as i32, vis);
                self.dirty = true;
            }
            Keysym::Tab => {
                let next = self.ctrl.filter.cycle(1);
                self.ctrl.set_filter(next);
                self.dirty = true;
            }
            Keysym::ISO_Left_Tab => {
                let next = self.ctrl.filter.cycle(-1);
                self.ctrl.set_filter(next);
                self.dirty = true;
            }
            Keysym::Delete => {
                self.ctrl.delete_selected(&self.ipc);
                self.dirty = true;
            }
            Keysym::BackSpace => {
                if self.modifiers.ctrl {
                    self.ctrl.clear_query();
                } else {
                    self.ctrl.pop_query_char();
                }
                self.dirty = true;
            }
            Keysym::p | Keysym::P if self.modifiers.ctrl => {
                self.ctrl.toggle_pin_selected(&self.ipc);
                self.dirty = true;
            }
            Keysym::u | Keysym::U if self.modifiers.ctrl => {
                self.ctrl.clear_query();
                self.dirty = true;
            }
            _ => {
                if !self.modifiers.ctrl
                    && !self.modifiers.alt
                    && let Some(utf8) = event.utf8.as_deref()
                {
                    self.ctrl.push_query_text(utf8);
                    self.dirty = true;
                }
            }
        }
    }

    fn repeat_key(
        &mut self,
        conn: &Connection,
        qh: &QueueHandle<Self>,
        keyboard: &wl_keyboard::WlKeyboard,
        serial: u32,
        event: KeyEvent,
    ) {
        self.press_key(conn, qh, keyboard, serial, event);
    }

    fn release_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        _event: KeyEvent,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        modifiers: Modifiers,
        _raw_modifiers: RawModifiers,
        _layout: u32,
    ) {
        self.modifiers = modifiers;
    }
}

impl PointerHandler for ClipUiState {
    fn pointer_frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            match event.kind {
                PointerEventKind::Motion { .. } => {
                    self.touch_activity();
                    let (px, py) = event.position;
                    let mut next_row = None;
                    let mut next_btn = None;
                    if let Some(ref layout) = self.last_layout {
                        for row in &layout.visible_rows {
                            if row.row_rect.contains(px, py) {
                                next_row = Some(row.entry_id);
                                if row.pin_btn_rect.contains(px, py) {
                                    next_btn = Some((row.entry_id, false));
                                } else if row.delete_btn_rect.contains(px, py) {
                                    next_btn = Some((row.entry_id, true));
                                }
                                break;
                            }
                        }
                    }
                    if next_row != self.ctrl.hovered_entry_id
                        || next_btn != self.ctrl.hovered_row_btn
                    {
                        self.ctrl.hovered_entry_id = next_row;
                        self.ctrl.hovered_row_btn = next_btn;
                        self.dirty = true;
                    }
                }
                PointerEventKind::Press { button, .. } => {
                    self.touch_activity();
                    let (px, py) = event.position;
                    if button == BTN_RIGHT {
                        self.ctrl.begin_close();
                        self.dirty = true;
                        continue;
                    }
                    if button != BTN_LEFT {
                        continue;
                    }
                    let Some(layout) = self.last_layout.clone() else {
                        continue;
                    };
                    if !layout.card_rect.contains(px, py) {
                        self.ctrl.begin_close();
                        self.dirty = true;
                        continue;
                    }
                    if layout.close_btn_rect.contains(px, py) {
                        self.ctrl.begin_close();
                        self.dirty = true;
                        continue;
                    }
                    let mut handled = false;
                    for (filter, rect) in layout.filter_rects {
                        if rect.contains(px, py) {
                            self.ctrl.set_filter(filter);
                            self.dirty = true;
                            handled = true;
                            break;
                        }
                    }
                    if handled {
                        continue;
                    }
                    if layout.storage_badge_rect.contains(px, py) {
                        self.ctrl.toggle_persist(&self.ipc);
                        self.dirty = true;
                        continue;
                    }
                    if layout.clear_btn_rect.contains(px, py) {
                        self.ctrl.trigger_clear(self.modifiers.shift, &self.ipc);
                        self.sync_clear_confirm_timer();
                        self.dirty = true;
                        continue;
                    }
                    for row in &layout.visible_rows {
                        if row.pin_btn_rect.contains(px, py) {
                            self.ctrl.toggle_pin_by_id(row.entry_id, &self.ipc);
                            self.dirty = true;
                            break;
                        }
                        if row.delete_btn_rect.contains(px, py) {
                            self.ctrl.delete_by_id(row.entry_id, &self.ipc);
                            self.dirty = true;
                            break;
                        }
                        if row.row_rect.contains(px, py) {
                            if self.ctrl.select_by_id(row.entry_id, &self.ipc) {
                                self.ctrl.begin_close();
                            }
                            self.dirty = true;
                            break;
                        }
                    }
                }
                PointerEventKind::Axis { vertical, .. } => {
                    self.touch_activity();
                    let step = if vertical.discrete != 0 {
                        if vertical.discrete > 0 { 1 } else { -1 }
                    } else {
                        self.scroll_accum += vertical.absolute;
                        if self.scroll_accum >= SCROLL_THRESHOLD {
                            self.scroll_accum = 0.0;
                            1
                        } else if self.scroll_accum <= -SCROLL_THRESHOLD {
                            self.scroll_accum = 0.0;
                            -1
                        } else {
                            0
                        }
                    };
                    if step != 0 {
                        let vis = self.current_max_rows();
                        self.ctrl.scroll_by(step, vis);
                        self.dirty = true;
                    }
                }
                _ => {}
            }
        }
    }
}

impl ShmHandler for ClipUiState {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl Dispatch<WpViewporter, ()> for ClipUiState {
    fn event(
        _state: &mut Self,
        _proxy: &WpViewporter,
        _event: wp_viewporter::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpViewport, ()> for ClipUiState {
    fn event(
        _state: &mut Self,
        _proxy: &WpViewport,
        _event: wp_viewport::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpFractionalScaleManagerV1, ()> for ClipUiState {
    fn event(
        _state: &mut Self,
        _proxy: &WpFractionalScaleManagerV1,
        _event: wp_fractional_scale_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for ClipUiState {
    fn event(
        state: &mut Self,
        _proxy: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.scale_120 = Some(scale);
            state.dirty = true;
        }
    }
}

impl Dispatch<ZwpKeyboardShortcutsInhibitManagerV1, ()> for ClipUiState {
    fn event(
        _state: &mut Self,
        _proxy: &ZwpKeyboardShortcutsInhibitManagerV1,
        _event: zwp_keyboard_shortcuts_inhibit_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwpKeyboardShortcutsInhibitorV1, ()> for ClipUiState {
    fn event(
        _state: &mut Self,
        _proxy: &ZwpKeyboardShortcutsInhibitorV1,
        _event: zwp_keyboard_shortcuts_inhibitor_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

delegate_compositor!(ClipUiState);
delegate_output!(ClipUiState);
delegate_shm!(ClipUiState);
delegate_seat!(ClipUiState);
delegate_keyboard!(ClipUiState);
delegate_pointer!(ClipUiState);
delegate_layer!(ClipUiState);
delegate_registry!(ClipUiState);

impl ProvidesRegistryState for ClipUiState {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}
