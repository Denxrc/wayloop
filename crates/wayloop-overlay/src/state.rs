//! Wayland layer-shell state management, multi-monitor surfaces, and event handlers.

use crate::error::{OverlayError, OverlayResult};
use crate::render::{
    SelectionStyle, ShmTargetFormat, bake_clean_pixmap, bake_dimmed_pixmap,
    bake_solid_dimmed_pixmap, blit_pixmap_to_shm, compose_selection_frame,
    compute_buffer_dimensions, match_captured_output, parse_hex_rgba, select_shm_format,
};
use crate::selection::{ActiveGesture, InputModifiers, extract_masked_crop};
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
        pointer::{
            BTN_LEFT, BTN_RIGHT, CursorIcon, PointerEvent, PointerEventKind, PointerHandler,
            ThemeSpec, ThemedPointer,
        },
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
use wayloop_capture::{CapturedFrame, CapturedOutput};
use wayloop_core::CaptureMode;

/// Default fallback accent color (`#38BDF8FF`) if theme hex fails to parse.
const DEFAULT_ACCENT_RGBA: (u8, u8, u8, u8) = (0x38, 0xBD, 0xF8, 0xFF);

/// Pointer wrapper supporting themed cursor icons with graceful plain fallback.
enum PointerHandle {
    Themed(ThemedPointer),
    Plain(wl_pointer::WlPointer),
}

impl PointerHandle {
    fn set_cursor(&self, conn: &Connection, icon: CursorIcon) {
        if let Self::Themed(themed) = self
            && let Err(err) = themed.set_cursor(conn, icon)
        {
            debug!(error = %err, "Failed to update overlay cursor icon");
        }
    }

    fn release(self) {
        match self {
            Self::Themed(themed) => themed.pointer().release(),
            Self::Plain(ptr) => ptr.release(),
        }
    }
}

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
    captured_frame: Option<CapturedFrame>,
    clean_bg: Pixmap,
    dimmed_bg: Pixmap,
    scaled_clean: Option<Pixmap>,
    scaled_dimmed: Option<Pixmap>,
    frame_pixmap: Option<Pixmap>,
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
    pub(crate) selection_style: SelectionStyle,
    pub(crate) captured_outputs: Vec<CapturedOutput>,
    pub(crate) shm_format: ShmTargetFormat,

    surfaces: Vec<OverlaySurface>,
    primary_seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<PointerHandle>,
    active_surface_id: Option<ObjectId>,
    pointer_pos: Option<(f64, f64)>,
    modifiers: InputModifiers,
    active_gesture: Option<(ObjectId, ActiveGesture)>,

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
        let selection_style = SelectionStyle {
            accent_rgba: parse_hex_rgba(&options.accent_color).unwrap_or(DEFAULT_ACCENT_RGBA),
            stroke_width: options.stroke_width,
            corner_radius: options.corner_radius as f32,
        };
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
            selection_style,
            captured_outputs,
            shm_format: ShmTargetFormat::Argb8888,
            surfaces: Vec::new(),
            primary_seat: None,
            keyboard: None,
            pointer: None,
            active_surface_id: None,
            pointer_pos: None,
            modifiers: InputModifiers::default(),
            active_gesture: None,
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

        let (captured_frame, clean_bg, dimmed_bg, captured_dims) = if let Some(cap) = matched {
            let clean = bake_clean_pixmap(&cap.frame.rgba, cap.frame.width, cap.frame.height)?;
            let dimmed = bake_dimmed_pixmap(
                &cap.frame.rgba,
                cap.frame.width,
                cap.frame.height,
                self.options.dim_opacity,
            )?;
            (
                Some(cap.frame.clone()),
                clean,
                dimmed,
                Some((cap.frame.width, cap.frame.height)),
            )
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
            let dimmed =
                bake_solid_dimmed_pixmap(fallback_w, fallback_h, self.options.dim_opacity)?;
            let clean = bake_solid_dimmed_pixmap(fallback_w, fallback_h, 0.0)?;
            (None, clean, dimmed, None)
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
            captured_frame,
            clean_bg,
            dimmed_bg,
            scaled_clean: None,
            scaled_dimmed: None,
            frame_pixmap: None,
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

    /// Marks the surface hosting the current active gesture dirty so modifier toggles repaint immediately.
    fn mark_active_gesture_dirty(&mut self) {
        if let Some((ref surf_id, _)) = self.active_gesture
            && let Some(surface) = self
                .surfaces
                .iter_mut()
                .find(|s| s.layer.wl_surface().id() == *surf_id)
        {
            surface.dirty = true;
        }
    }

    /// Completes a selection gesture on `surface_id` and exits with the cropped frame if valid.
    fn complete_gesture(&mut self, surface_id: &ObjectId, gesture: ActiveGesture) {
        let Some(surface) = self
            .surfaces
            .iter()
            .find(|s| s.layer.wl_surface().id() == *surface_id)
        else {
            return;
        };

        let Some(frame) = surface.captured_frame.as_ref() else {
            warn!(
                output = ?surface.output_name,
                "Cannot complete crop on surface without pre-captured frame"
            );
            self.cancel_and_exit();
            return;
        };

        let logical_bounds = (surface.logical_width.max(1), surface.logical_height.max(1));
        match extract_masked_crop(
            frame,
            gesture.mode,
            logical_bounds,
            &gesture,
            self.modifiers,
            self.options.min_selection_px,
            self.options.lasso_padding,
            self.options.corner_radius,
        ) {
            Ok(Some(cropped)) => {
                debug!(
                    output = ?surface.output_name,
                    mode = ?gesture.mode,
                    width = cropped.width,
                    height = cropped.height,
                    "Completed interactive crop selection"
                );
                self.outcome = Some(OverlayOutcome::Captured {
                    action: self.options.action,
                    frame: cropped,
                });
                self.exit = true;
                self.loop_signal.stop();
            }
            Ok(None) => {
                debug!("Selection below min_selection_px; ignoring accidental click");
                if let Some(s) = self
                    .surfaces
                    .iter_mut()
                    .find(|s| s.layer.wl_surface().id() == *surface_id)
                {
                    s.dirty = true;
                }
            }
            Err(err) => {
                warn!(error = %err, "Failed to extract cropped image from selection");
                self.cancel_and_exit();
            }
        }
    }

    /// Captures the full currently hovered output (or the first output if pointer has not entered yet).
    fn capture_active_full_output(&mut self) {
        let target_id = self
            .active_surface_id
            .clone()
            .or_else(|| self.surfaces.first().map(|s| s.layer.wl_surface().id()));
        if let Some(id) = target_id {
            let gesture = ActiveGesture::start(CaptureMode::Full, (0.0, 0.0));
            self.complete_gesture(&id, gesture);
        }
    }

    /// Renders any dirty configured surfaces that are not waiting on a VSync frame callback.
    pub(crate) fn flush_pending_redraws(&mut self) {
        if self.exit {
            return;
        }
        let shm_format = self.shm_format;
        let qh = self.qh.clone();
        let mode = self.options.mode;
        let modifiers = self.modifiers;
        let style = self.selection_style;
        let min_selection_px = self.options.min_selection_px;
        let lasso_padding = self.options.lasso_padding;

        for surface in &mut self.surfaces {
            let gesture = self
                .active_gesture
                .as_ref()
                .filter(|(id, _)| *id == surface.layer.wl_surface().id())
                .map(|(_, g)| g);

            if surface.configured
                && surface.dirty
                && !surface.frame_pending
                && let Err(err) = render_surface(
                    surface,
                    shm_format,
                    &qh,
                    mode,
                    gesture,
                    modifiers,
                    style,
                    min_selection_px,
                    lasso_padding,
                )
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

fn ensure_scaled_pixmap(
    base: &Pixmap,
    cache: &mut Option<Pixmap>,
    w: u32,
    h: u32,
) -> OverlayResult<()> {
    if base.width() == w && base.height() == h {
        *cache = None;
        return Ok(());
    }
    let needs_rebuild = match cache.as_ref() {
        Some(existing) => existing.width() != w || existing.height() != h,
        None => true,
    };
    if needs_rebuild {
        let mut scaled = Pixmap::new(w, h)
            .ok_or_else(|| OverlayError::Render("Failed to allocate scaled Pixmap".to_string()))?;
        let sx = w as f32 / base.width() as f32;
        let sy = h as f32 / base.height() as f32;
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..PixmapPaint::default()
        };
        scaled.draw_pixmap(
            0,
            0,
            base.as_ref(),
            &paint,
            Transform::from_scale(sx, sy),
            None,
        );
        *cache = Some(scaled);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render_surface(
    surface: &mut OverlaySurface,
    shm_format: ShmTargetFormat,
    qh: &QueueHandle<OverlayState>,
    mode: CaptureMode,
    active_gesture: Option<&ActiveGesture>,
    modifiers: InputModifiers,
    style: SelectionStyle,
    min_selection_px: u32,
    lasso_padding: u32,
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

    ensure_scaled_pixmap(&surface.dimmed_bg, &mut surface.scaled_dimmed, buf_w, buf_h)?;
    ensure_scaled_pixmap(&surface.clean_bg, &mut surface.scaled_clean, buf_w, buf_h)?;

    let dimmed_ref = surface.scaled_dimmed.as_ref().unwrap_or(&surface.dimmed_bg);
    let clean_ref = surface.scaled_clean.as_ref().unwrap_or(&surface.clean_bg);

    if let Some(gesture) = active_gesture {
        let needs_frame_alloc = match surface.frame_pixmap.as_ref() {
            Some(existing) => existing.width() != buf_w || existing.height() != buf_h,
            None => true,
        };
        if needs_frame_alloc {
            surface.frame_pixmap = Some(Pixmap::new(buf_w, buf_h).ok_or_else(|| {
                OverlayError::Render("Failed to allocate composite frame Pixmap".to_string())
            })?);
        }
        if let Some(frame_out) = surface.frame_pixmap.as_mut() {
            let logical_bounds = (surface.logical_width.max(1), surface.logical_height.max(1));
            let smart_rect = if mode == CaptureMode::Smart
                && let Some(cap_frame) = surface.captured_frame.as_ref()
            {
                crate::smart::analyze_smart_selection(
                    cap_frame,
                    &gesture.points,
                    logical_bounds,
                    min_selection_px,
                    lasso_padding,
                )
                .map(|res| {
                    if cap_frame.width == buf_w && cap_frame.height == buf_h {
                        res.rect
                    } else {
                        let sx = f64::from(buf_w) / f64::from(cap_frame.width.max(1));
                        let sy = f64::from(buf_h) / f64::from(cap_frame.height.max(1));
                        let x = (f64::from(res.rect.x) * sx).floor() as u32;
                        let y = (f64::from(res.rect.y) * sy).floor() as u32;
                        let w = (f64::from(res.rect.width) * sx)
                            .ceil()
                            .min(f64::from(buf_w.saturating_sub(x)))
                            as u32;
                        let h = (f64::from(res.rect.height) * sy)
                            .ceil()
                            .min(f64::from(buf_h.saturating_sub(y)))
                            as u32;
                        wayloop_core::CropRect::new(x, y, w, h)
                    }
                })
            } else {
                None
            };

            compose_selection_frame(
                frame_out,
                clean_ref,
                dimmed_ref,
                mode,
                gesture,
                modifiers,
                logical_bounds,
                style,
                smart_rect,
            );
            blit_pixmap_to_shm(frame_out, canvas, shm_format)?;
        }
    } else if mode == CaptureMode::Full {
        // Highlight hovered monitor? Keep dimmed background cleanly until hover state is wired.
        blit_pixmap_to_shm(dimmed_ref, canvas, shm_format)?;
    } else {
        blit_pixmap_to_shm(dimmed_ref, canvas, shm_format)?;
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
        let mode = self.options.mode;
        let modifiers = self.modifiers;
        let style = self.selection_style;
        let min_selection_px = self.options.min_selection_px;
        let lasso_padding = self.options.lasso_padding;
        let active_id = self.active_gesture.as_ref().map(|(id, _)| id.clone());
        let active_gesture_ref = self.active_gesture.as_ref().map(|(_, g)| g);

        if let Some(s) = self
            .surfaces
            .iter_mut()
            .find(|s| s.layer.wl_surface() == surface)
        {
            s.frame_pending = false;
            let gesture = if active_id.as_ref() == Some(&s.layer.wl_surface().id()) {
                active_gesture_ref
            } else {
                None
            };
            if s.dirty
                && s.configured
                && let Err(err) = render_surface(
                    s,
                    shm_format,
                    qh,
                    mode,
                    gesture,
                    modifiers,
                    style,
                    min_selection_px,
                    lasso_padding,
                )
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
        let mode = self.options.mode;
        let modifiers = self.modifiers;
        let style = self.selection_style;
        let min_selection_px = self.options.min_selection_px;
        let lasso_padding = self.options.lasso_padding;
        let active_id = self.active_gesture.as_ref().map(|(id, _)| id.clone());
        let active_gesture_ref = self.active_gesture.as_ref().map(|(_, g)| g);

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

        let gesture = if active_id.as_ref() == Some(&surface.layer.wl_surface().id()) {
            active_gesture_ref
        } else {
            None
        };
        if !surface.frame_pending
            && let Err(err) = render_surface(
                surface,
                shm_format,
                qh,
                mode,
                gesture,
                modifiers,
                style,
                min_selection_px,
                lasso_padding,
            )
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
            let cursor_surface = self.compositor.create_surface(qh);
            match self.seat_state.get_pointer_with_theme(
                qh,
                &seat,
                self.shm.wl_shm(),
                cursor_surface,
                ThemeSpec::default(),
            ) {
                Ok(themed) => self.pointer = Some(PointerHandle::Themed(themed)),
                Err(err) => {
                    warn!(error = %err, "Failed to initialize themed pointer; falling back to plain pointer");
                    match self.seat_state.get_pointer(qh, &seat) {
                        Ok(ptr) => self.pointer = Some(PointerHandle::Plain(ptr)),
                        Err(ptr_err) => warn!(error = %ptr_err, "Failed to bind overlay pointer"),
                    }
                }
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
        match event.keysym {
            Keysym::Escape => self.cancel_and_exit(),
            Keysym::space => {
                if !self.modifiers.space {
                    self.modifiers.space = true;
                    self.mark_active_gesture_dirty();
                }
            }
            Keysym::Return | Keysym::KP_Enter if self.options.mode == CaptureMode::Full => {
                self.capture_active_full_output();
            }
            _ => {}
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
        event: KeyEvent,
    ) {
        if event.keysym == Keysym::space && self.modifiers.space {
            self.modifiers.space = false;
            self.mark_active_gesture_dirty();
        }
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
        let changed =
            self.modifiers.shift != modifiers.shift || self.modifiers.ctrl != modifiers.ctrl;
        self.modifiers.shift = modifiers.shift;
        self.modifiers.ctrl = modifiers.ctrl;
        if changed {
            self.mark_active_gesture_dirty();
        }
    }
}

impl PointerHandler for OverlayState {
    fn pointer_frame(
        &mut self,
        conn: &Connection,
        _qh: &QueueHandle<Self>,
        _pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    self.active_surface_id = Some(event.surface.id());
                    self.pointer_pos = Some(event.position);
                    if let Some(ptr) = self.pointer.as_ref() {
                        ptr.set_cursor(conn, CursorIcon::Crosshair);
                    }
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
                    if let Some((ref surf_id, ref mut gesture)) = self.active_gesture
                        && *surf_id == event.surface.id()
                        && let Some(surface) = self
                            .surfaces
                            .iter_mut()
                            .find(|s| s.layer.wl_surface().id() == *surf_id)
                    {
                        let bounds = (
                            f64::from(surface.logical_width.max(1)),
                            f64::from(surface.logical_height.max(1)),
                        );
                        gesture.update(event.position, self.modifiers, bounds);
                        surface.dirty = true;
                    }
                }
                PointerEventKind::Press { button, .. } => {
                    if button == BTN_RIGHT {
                        self.cancel_and_exit();
                        return;
                    }
                    if button == BTN_LEFT {
                        let surf_id = event.surface.id();
                        if self.options.mode == CaptureMode::Full {
                            let gesture = ActiveGesture::start(CaptureMode::Full, event.position);
                            self.complete_gesture(&surf_id, gesture);
                            return;
                        }
                        self.active_gesture = Some((
                            surf_id.clone(),
                            ActiveGesture::start(self.options.mode, event.position),
                        ));
                        if let Some(surface) = self
                            .surfaces
                            .iter_mut()
                            .find(|s| s.layer.wl_surface().id() == surf_id)
                        {
                            surface.dirty = true;
                        }
                    }
                }
                PointerEventKind::Release { button, .. } => {
                    if button == BTN_LEFT
                        && let Some((surf_id, gesture)) = self.active_gesture.take()
                    {
                        self.complete_gesture(&surf_id, gesture);
                        if self.exit {
                            return;
                        }
                    }
                }
                PointerEventKind::Axis { .. } => {}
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
