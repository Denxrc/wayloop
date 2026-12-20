//! Wayland layer-shell state management, multi-monitor surfaces, and event handlers.

use crate::error::{OverlayError, OverlayResult};
use crate::render::{
    ShmTargetFormat, bake_dimmed_pixmap, bake_solid_dimmed_pixmap, blit_pixmap_to_shm,
    compute_buffer_dimensions, match_captured_output, select_shm_format,
};
use crate::{OverlayOptions, OverlayOutcome};
use calloop::LoopSignal;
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
        pointer::{BTN_RIGHT, PointerEvent, PointerEventKind, PointerHandler},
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
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
use tracing::{debug, trace, warn};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle,
    backend::ObjectId,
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
use wayloop_capture::CapturedOutput;

/// Default initial slot pool size (bytes) prior to the first layer-shell configure event.
const INITIAL_POOL_BYTES: usize = 256 * 256 * 4;

/// Per-output layer-shell surface and cached CPU rendering state.
struct OverlaySurface {
    output: wl_output::WlOutput,
    output_name: Option<String>,
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    fractional_scale: Option<WpFractionalScaleV1>,
    shortcuts_inhibitor: Option<ZwpKeyboardShortcutsInhibitorV1>,
    pool: SlotPool,
    buffer: Option<Buffer>,
    dimmed_bg: Pixmap,
    captured_dims: Option<(u32, u32)>,
    logical_width: u32,
    logical_height: u32,
    integer_scale: i32,
    scale_120: Option<u32>,
    configured: bool,
    frame_pending: bool,
    dirty: bool,
}

impl Drop for OverlaySurface {
    fn drop(&mut self) {
        if let Some(inh) = self.shortcuts_inhibitor.take() {
            inh.destroy();
        }
        if let Some(fs) = self.fractional_scale.take() {
            fs.destroy();
        }
        if let Some(vp) = self.viewport.take() {
            vp.destroy();
        }
    }
}

/// Global Wayland state driving all multi-monitor overlay surfaces inside `calloop`.
pub(crate) struct OverlayState {
    pub(crate) registry_state: RegistryState,
    pub(crate) output_state: OutputState,
    pub(crate) seat_state: SeatState,
    pub(crate) compositor: CompositorState,
    pub(crate) layer_shell: LayerShell,
    pub(crate) shm: Shm,
    pub(crate) viewporter: Option<WpViewporter>,
    pub(crate) fractional_scale_mgr: Option<WpFractionalScaleManagerV1>,
    pub(crate) shortcuts_inhibit_mgr: Option<ZwpKeyboardShortcutsInhibitManagerV1>,
    pub(crate) qh: QueueHandle<Self>,
    pub(crate) loop_signal: LoopSignal,

    pub(crate) options: OverlayOptions,
    pub(crate) captured_outputs: Vec<CapturedOutput>,
    pub(crate) shm_format: ShmTargetFormat,

    surfaces: Vec<OverlaySurface>,
    primary_seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    active_surface_id: Option<ObjectId>,
    pointer_pos: Option<(f64, f64)>,

    pub(crate) exit: bool,
    pub(crate) outcome: Option<OverlayOutcome>,
    initializing_outputs: bool,
}

impl std::fmt::Debug for OverlayState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OverlayState")
            .field("surfaces", &self.surfaces.len())
            .field("shm_format", &self.shm_format)
            .field("active_surface_id", &self.active_surface_id)
            .field("exit", &self.exit)
            .field("outcome", &self.outcome)
            .finish()
    }
}

impl OverlayState {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        registry_state: RegistryState,
        output_state: OutputState,
        seat_state: SeatState,
        compositor: CompositorState,
        layer_shell: LayerShell,
        shm: Shm,
        viewporter: Option<WpViewporter>,
        fractional_scale_mgr: Option<WpFractionalScaleManagerV1>,
        shortcuts_inhibit_mgr: Option<ZwpKeyboardShortcutsInhibitManagerV1>,
        qh: QueueHandle<Self>,
        loop_signal: LoopSignal,
        options: OverlayOptions,
        captured_outputs: Vec<CapturedOutput>,
    ) -> Self {
        Self {
            registry_state,
            output_state,
            seat_state,
            compositor,
            layer_shell,
            shm,
            viewporter,
            fractional_scale_mgr,
            shortcuts_inhibit_mgr,
            qh,
            loop_signal,
            options,
            captured_outputs,
            shm_format: ShmTargetFormat::Argb8888,
            surfaces: Vec::new(),
            primary_seat: None,
            keyboard: None,
            pointer: None,
            active_surface_id: None,
            pointer_pos: None,
            exit: false,
            outcome: None,
            initializing_outputs: true,
        }
    }

    /// Finalizes post-roundtrip SHM format selection and spawns layer surfaces on all outputs.
    pub(crate) fn create_initial_surfaces(&mut self) -> OverlayResult<()> {
        self.shm_format = select_shm_format(self.shm.formats());
        debug!(
            format = ?self.shm_format,
            has_viewporter = self.viewporter.is_some(),
            has_fractional_scale = self.fractional_scale_mgr.is_some(),
            has_shortcuts_inhibit = self.shortcuts_inhibit_mgr.is_some(),
            inhibit_shortcuts = self.options.inhibit_shortcuts,
            "Selected overlay SHM format and scaling protocols"
        );

        let outputs: Vec<wl_output::WlOutput> = self.output_state.outputs().collect();
        self.initializing_outputs = false;

        if self.primary_seat.is_none() {
            self.primary_seat = self.seat_state.seats().next();
        }

        for output in outputs {
            self.create_surface_for_output(&output)?;
        }

        if self.surfaces.is_empty() {
            return Err(OverlayError::NoOutputs);
        }

        self.ensure_shortcuts_inhibitors();

        Ok(())
    }

    /// Requests compositor shortcut inhibition once per surface when enabled and a seat is available.
    fn ensure_shortcuts_inhibitors(&mut self) {
        if !self.options.inhibit_shortcuts {
            return;
        }
        let (Some(mgr), Some(seat)) = (
            self.shortcuts_inhibit_mgr.as_ref(),
            self.primary_seat.as_ref(),
        ) else {
            return;
        };

        for surface in &mut self.surfaces {
            if surface.shortcuts_inhibitor.is_none() {
                let surface_id = surface.layer.wl_surface().id();
                let inhibitor =
                    mgr.inhibit_shortcuts(surface.layer.wl_surface(), seat, &self.qh, surface_id);
                surface.shortcuts_inhibitor = Some(inhibitor);
                debug!(
                    output = ?surface.output_name,
                    "Requested compositor keyboard shortcuts inhibitor for overlay surface"
                );
            }
        }
    }

    /// Creates a fullscreen `Layer::Overlay` surface bound to a specific `wl_output`.
    fn create_surface_for_output(&mut self, output: &wl_output::WlOutput) -> OverlayResult<()> {
        let output_id = output.id();
        if self.surfaces.iter().any(|s| s.output.id() == output_id) {
            return Ok(());
        }

        let info = self.output_state.info(output);
        let output_name = info.as_ref().and_then(|i| i.name.clone());
        let logical_pos = info.as_ref().and_then(|i| i.logical_position);
        let integer_scale = info.as_ref().map(|i| i.scale_factor.max(1)).unwrap_or(1);
        let idx = self.surfaces.len();

        let matched = match_captured_output(
            &self.captured_outputs,
            output_name.as_deref(),
            logical_pos,
            idx,
        );

        let (dimmed_bg, captured_dims) = if let Some(cap) = matched {
            let pm = bake_dimmed_pixmap(
                &cap.frame.rgba,
                cap.frame.width,
                cap.frame.height,
                self.options.dim_opacity,
            )?;
            (pm, Some((cap.frame.width, cap.frame.height)))
        } else {
            let fallback_w = info
                .as_ref()
                .and_then(|i| i.logical_size.map(|(w, _)| w.max(1) as u32))
                .unwrap_or(256);
            let fallback_h = info
                .as_ref()
                .and_then(|i| i.logical_size.map(|(_, h)| h.max(1) as u32))
                .unwrap_or(256);
            warn!(
                output = ?output_name,
                "No pre-captured screenshot matched output; using solid dimmed fallback"
            );
            (
                bake_solid_dimmed_pixmap(fallback_w, fallback_h, self.options.dim_opacity)?,
                None,
            )
        };

        let wl_surface = self.compositor.create_surface(&self.qh);
        let surface_id = wl_surface.id();

        let layer = self.layer_shell.create_layer_surface(
            &self.qh,
            wl_surface,
            Layer::Overlay,
            Some("wayloop-overlay"),
            Some(output),
        );
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        // -1 instructs the compositor to cover panels/bars and span the full output.
        layer.set_exclusive_zone(-1);
        layer.set_size(0, 0);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);

        let viewport = self
            .viewporter
            .as_ref()
            .map(|vp| vp.get_viewport(layer.wl_surface(), &self.qh, ()));
        let fractional_scale = self
            .fractional_scale_mgr
            .as_ref()
            .map(|mgr| mgr.get_fractional_scale(layer.wl_surface(), &self.qh, surface_id.clone()));

        // Perform initial empty commit so the compositor sends the first configure event.
        layer.commit();

        let pool_bytes = captured_dims
            .and_then(|(w, h)| (w as usize).checked_mul(h as usize)?.checked_mul(4))
            .unwrap_or(INITIAL_POOL_BYTES)
            .max(INITIAL_POOL_BYTES);
        let pool = SlotPool::new(pool_bytes, &self.shm).map_err(|err| {
            OverlayError::Render(format!("Failed to create SHM SlotPool: {}", err))
        })?;

        debug!(
            output = ?output_name,
            captured_dims = ?captured_dims,
            integer_scale,
            has_viewport = viewport.is_some(),
            has_fractional_scale = fractional_scale.is_some(),
            "Created overlay layer surface"
        );

        self.surfaces.push(OverlaySurface {
            output: output.clone(),
            output_name,
            layer,
            viewport,
            fractional_scale,
            shortcuts_inhibitor: None,
            pool,
            buffer: None,
            dimmed_bg,
            captured_dims,
            logical_width: 0,
            logical_height: 0,
            integer_scale,
            scale_120: None,
            configured: false,
            frame_pending: false,
            dirty: false,
        });

        Ok(())
    }

    /// Cancels the overlay session and signals the event loop to exit cleanly.
    pub(crate) fn cancel_and_exit(&mut self) {
        if !self.exit {
            debug!("Overlay session cancelled; stopping event loop");
            self.exit = true;
            self.outcome = Some(OverlayOutcome::Cancelled);
            self.loop_signal.stop();
        }
    }

    /// Renders any dirty configured surfaces that are not waiting on a VSync frame callback.
    pub(crate) fn flush_pending_redraws(&mut self) {
        if self.exit {
            return;
        }
        let shm_format = self.shm_format;
        let qh = self.qh.clone();

        for surface in &mut self.surfaces {
            if surface.configured
                && surface.dirty
                && !surface.frame_pending
                && let Err(err) = render_surface(surface, shm_format, &qh)
            {
                warn!(
                    output = ?surface.output_name,
                    error = %err,
                    "Failed to render overlay surface"
                );
            }
        }
    }
}

fn render_surface(
    surface: &mut OverlaySurface,
    shm_format: ShmTargetFormat,
    qh: &QueueHandle<OverlayState>,
) -> OverlayResult<()> {
    let has_viewporter = surface.viewport.is_some();
    let (buf_w, buf_h) = compute_buffer_dimensions(
        surface.logical_width,
        surface.logical_height,
        surface.scale_120,
        surface.integer_scale,
        surface.captured_dims,
        has_viewporter,
    );

    if let Some(vp) = surface.viewport.as_ref() {
        let dest_w = i32::try_from(surface.logical_width.max(1)).unwrap_or(i32::MAX);
        let dest_h = i32::try_from(surface.logical_height.max(1)).unwrap_or(i32::MAX);
        vp.set_destination(dest_w, dest_h);
        // When using wp_viewporter, wl_surface buffer scale must remain 1.
        surface.layer.wl_surface().set_buffer_scale(1);
    } else {
        surface
            .layer
            .wl_surface()
            .set_buffer_scale(surface.integer_scale.max(1));
    }

    let stride_u32 = buf_w
        .checked_mul(4)
        .ok_or_else(|| OverlayError::Render("Buffer stride overflows u32".to_string()))?;
    let buf_w_i32 = i32::try_from(buf_w)
        .map_err(|_| OverlayError::Render("Buffer width overflows i32".to_string()))?;
    let buf_h_i32 = i32::try_from(buf_h)
        .map_err(|_| OverlayError::Render("Buffer height overflows i32".to_string()))?;
    let stride_i32 = i32::try_from(stride_u32)
        .map_err(|_| OverlayError::Render("Buffer stride overflows i32".to_string()))?;

    let wl_fmt = shm_format.wl_format();

    // Recreate buffer when dimensions change.
    let needs_new_buf = match surface.buffer.as_ref() {
        Some(existing) => existing.height() != buf_h_i32 || existing.stride() != stride_i32,
        None => true,
    };
    if needs_new_buf {
        surface.buffer = None;
    }

    let buffer = if let Some(buf) = surface.buffer.take() {
        buf
    } else {
        let (buf, _canvas) = surface
            .pool
            .create_buffer(buf_w_i32, buf_h_i32, stride_i32, wl_fmt)
            .map_err(|err| OverlayError::Render(format!("Failed to create SHM buffer: {}", err)))?;
        buf
    };

    // Double-buffer fallback if compositor has not yet released the previous buffer slot.
    let (active_buf, canvas) = if surface.pool.canvas(&buffer).is_some() {
        let Some(c) = surface.pool.canvas(&buffer) else {
            return Err(OverlayError::Render(
                "Lost SHM canvas borrow for active buffer".to_string(),
            ));
        };
        (buffer, c)
    } else {
        let (second_buf, second_canvas) = surface
            .pool
            .create_buffer(buf_w_i32, buf_h_i32, stride_i32, wl_fmt)
            .map_err(|err| {
                OverlayError::Render(format!("Failed to allocate double-buffer slot: {}", err))
            })?;
        (second_buf, second_canvas)
    };

    if surface.dimmed_bg.width() == buf_w && surface.dimmed_bg.height() == buf_h {
        blit_pixmap_to_shm(&surface.dimmed_bg, canvas, shm_format)?;
    } else {
        let mut scaled = Pixmap::new(buf_w, buf_h)
            .ok_or_else(|| OverlayError::Render("Failed to allocate scaled Pixmap".to_string()))?;
        let sx = buf_w as f32 / surface.dimmed_bg.width() as f32;
        let sy = buf_h as f32 / surface.dimmed_bg.height() as f32;
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..PixmapPaint::default()
        };
        scaled.draw_pixmap(
            0,
            0,
            surface.dimmed_bg.as_ref(),
            &paint,
            Transform::from_scale(sx, sy),
            None,
        );
        blit_pixmap_to_shm(&scaled, canvas, shm_format)?;
    }

    let wl_surface = surface.layer.wl_surface();
    wl_surface.damage_buffer(0, 0, buf_w_i32, buf_h_i32);
    wl_surface.frame(qh, wl_surface.clone());
    active_buf
        .attach_to(wl_surface)
        .map_err(|err| OverlayError::Render(format!("Failed to attach SHM buffer: {}", err)))?;
    surface.layer.commit();

    surface.buffer = Some(active_buf);
    surface.frame_pending = true;
    surface.dirty = false;

    trace!(
        output = ?surface.output_name,
        logical_w = surface.logical_width,
        logical_h = surface.logical_height,
        buf_w,
        buf_h,
        "Presented overlay frame"
    );

    Ok(())
}

impl CompositorHandler for OverlayState {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        if let Some(s) = self
            .surfaces
            .iter_mut()
            .find(|s| s.layer.wl_surface() == surface)
        {
            s.integer_scale = new_factor.max(1);
            s.dirty = true;
        }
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
        qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        if self.exit {
            return;
        }
        let shm_format = self.shm_format;
        if let Some(s) = self
            .surfaces
            .iter_mut()
            .find(|s| s.layer.wl_surface() == surface)
        {
            s.frame_pending = false;
            if s.dirty
                && s.configured
                && let Err(err) = render_surface(s, shm_format, qh)
            {
                warn!(output = ?s.output_name, error = %err, "Failed to render frame update");
            }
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

impl OutputHandler for OverlayState {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if self.initializing_outputs {
            return;
        }
        if let Err(err) = self.create_surface_for_output(&output) {
            warn!(error = %err, "Failed to create overlay surface for hotplugged output");
        } else {
            self.ensure_shortcuts_inhibitors();
        }
    }

    fn update_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        let output_id = output.id();
        let new_scale = self
            .output_state
            .info(&output)
            .map(|i| i.scale_factor.max(1));
        if let Some(s) = self
            .surfaces
            .iter_mut()
            .find(|s| s.output.id() == output_id)
        {
            if let Some(scale) = new_scale {
                s.integer_scale = scale;
            }
            s.dirty = true;
        }
    }

    fn output_destroyed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        let output_id = output.id();
        self.surfaces.retain(|s| s.output.id() != output_id);
        if self.surfaces.is_empty() && !self.initializing_outputs {
            self.cancel_and_exit();
        }
    }
}

impl LayerShellHandler for OverlayState {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _layer: &LayerSurface) {
        self.cancel_and_exit();
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        let shm_format = self.shm_format;
        let Some(surface) = self.surfaces.iter_mut().find(|s| &s.layer == layer) else {
            return;
        };

        let (fallback_w, fallback_h) = (surface.dimmed_bg.width(), surface.dimmed_bg.height());
        surface.logical_width = if configure.new_size.0 > 0 {
            configure.new_size.0
        } else {
            fallback_w.max(1)
        };
        surface.logical_height = if configure.new_size.1 > 0 {
            configure.new_size.1
        } else {
            fallback_h.max(1)
        };
        surface.configured = true;
        surface.dirty = true;

        if !surface.frame_pending
            && let Err(err) = render_surface(surface, shm_format, qh)
        {
            warn!(
                output = ?surface.output_name,
                error = %err,
                "Failed to render initial overlay configure frame"
            );
        }
    }
}

impl SeatHandler for OverlayState {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        if self.primary_seat.is_none() {
            self.primary_seat = Some(seat);
            self.ensure_shortcuts_inhibitors();
        }
    }

    fn new_capability(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard {
            if self.primary_seat.is_none() {
                self.primary_seat = Some(seat.clone());
                self.ensure_shortcuts_inhibitors();
            }
            if self.keyboard.is_none() {
                match self.seat_state.get_keyboard(qh, &seat, None) {
                    Ok(kb) => self.keyboard = Some(kb),
                    Err(err) => warn!(error = %err, "Failed to bind overlay keyboard"),
                }
            }
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            match self.seat_state.get_pointer(qh, &seat) {
                Ok(ptr) => self.pointer = Some(ptr),
                Err(err) => warn!(error = %err, "Failed to bind overlay pointer"),
            }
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

    fn remove_seat(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        if self
            .primary_seat
            .as_ref()
            .is_some_and(|s| s.id() == seat.id())
        {
            self.primary_seat = None;
            for surface in &mut self.surfaces {
                if let Some(inh) = surface.shortcuts_inhibitor.take() {
                    inh.destroy();
                }
            }
            if let Some(next_seat) = self
                .seat_state
                .seats()
                .find(|candidate| candidate.id() != seat.id())
            {
                self.primary_seat = Some(next_seat);
                self.ensure_shortcuts_inhibitors();
            }
        }
    }
}

impl KeyboardHandler for OverlayState {
    fn enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _serial: u32,
        _raw: &[u32],
        _keysyms: &[Keysym],
    ) {
        trace!(surface = ?surface.id(), "Overlay acquired keyboard focus");
    }

    fn leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _serial: u32,
    ) {
        trace!(surface = ?surface.id(), "Overlay lost keyboard focus");
    }

    fn press_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        event: KeyEvent,
    ) {
        if event.keysym == Keysym::Escape {
            self.cancel_and_exit();
        }
    }

    fn repeat_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        _event: KeyEvent,
    ) {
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
        _modifiers: Modifiers,
        _raw_modifiers: RawModifiers,
        _layout: u32,
    ) {
    }
}

impl PointerHandler for OverlayState {
    fn pointer_frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    self.active_surface_id = Some(event.surface.id());
                    self.pointer_pos = Some(event.position);
                    trace!(
                        surface = ?self.active_surface_id,
                        pos = ?self.pointer_pos,
                        "Pointer entered overlay surface"
                    );
                }
                PointerEventKind::Leave { .. } => {
                    if self.active_surface_id.as_ref() == Some(&event.surface.id()) {
                        self.active_surface_id = None;
                    }
                }
                PointerEventKind::Motion { .. } => {
                    self.active_surface_id = Some(event.surface.id());
                    self.pointer_pos = Some(event.position);
                }
                PointerEventKind::Press { button, .. } => {
                    if button == BTN_RIGHT {
                        self.cancel_and_exit();
                        return;
                    }
                }
                PointerEventKind::Release { .. } | PointerEventKind::Axis { .. } => {}
            }
        }
    }
}

impl ShmHandler for OverlayState {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl Dispatch<WpViewporter, ()> for OverlayState {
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

impl Dispatch<WpViewport, ()> for OverlayState {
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

impl Dispatch<WpFractionalScaleManagerV1, ()> for OverlayState {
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

impl Dispatch<WpFractionalScaleV1, ObjectId> for OverlayState {
    fn event(
        state: &mut Self,
        _proxy: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        surface_id: &ObjectId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && let Some(surface) = state
                .surfaces
                .iter_mut()
                .find(|s| s.layer.wl_surface().id() == *surface_id)
        {
            debug!(
                output = ?surface.output_name,
                scale_120 = scale,
                "Updated preferred fractional scale"
            );
            surface.scale_120 = Some(scale);
            surface.dirty = true;
        }
    }
}

impl Dispatch<ZwpKeyboardShortcutsInhibitManagerV1, ()> for OverlayState {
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

impl Dispatch<ZwpKeyboardShortcutsInhibitorV1, ObjectId> for OverlayState {
    fn event(
        state: &mut Self,
        _proxy: &ZwpKeyboardShortcutsInhibitorV1,
        event: zwp_keyboard_shortcuts_inhibitor_v1::Event,
        surface_id: &ObjectId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let output = state
            .surfaces
            .iter()
            .find(|s| s.layer.wl_surface().id() == *surface_id)
            .and_then(|s| s.output_name.as_deref());
        match event {
            zwp_keyboard_shortcuts_inhibitor_v1::Event::Active => {
                debug!(output = ?output, "Compositor keyboard shortcuts inhibitor active");
            }
            zwp_keyboard_shortcuts_inhibitor_v1::Event::Inactive => {
                debug!(output = ?output, "Compositor keyboard shortcuts inhibitor inactive");
            }
            _ => {}
        }
    }
}

delegate_compositor!(OverlayState);
delegate_output!(OverlayState);
delegate_shm!(OverlayState);
delegate_seat!(OverlayState);
delegate_keyboard!(OverlayState);
delegate_pointer!(OverlayState);
delegate_layer!(OverlayState);
delegate_registry!(OverlayState);

impl ProvidesRegistryState for OverlayState {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }

    registry_handlers![OutputState, SeatState];
}
