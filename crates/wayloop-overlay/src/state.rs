//! Wayland layer-shell state management, multi-monitor surfaces, and event handlers.

use crate::error::{OverlayError, OverlayResult};
use crate::motion::UiMotionState;
use crate::render::{
    SelectionStyle, ShmTargetFormat, bake_clean_pixmap, bake_dimmed_pixmap,
    bake_dimmed_pixmap_with_opacity_info, bake_solid_dimmed_pixmap, blit_pixmap_rect_to_shm,
    blit_pixmap_to_shm, compose_selection_frame_mut, compute_buffer_dimensions,
    copy_pixmap_rect_mut, match_captured_output_index, select_shm_format,
};
use crate::selection::{ActiveGesture, InputModifiers, extract_masked_crop};
use crate::text::TextRenderer;
use crate::toolbar::{
    ALL_CAPTURE_ACTIONS, ALL_CAPTURE_MODES, EditableField, FILENAME_PRESETS, FONT_PRESETS,
    SAVE_DIR_PRESETS, SettingsAction, SettingsSnapshot, SettingsTab, SliderKind, ToolbarButtonKind,
    ToolbarLayout, ToolbarTheme, UiRect, WheelTarget, compute_toolbar_layout, cycle_action,
    cycle_mode, draw_settings_panel_mut, draw_toolbar_capsule_mut, draw_tooltip_mut,
    ensure_engine_host_allowed, next_toolbar_position, resolve_wheel_target, toggle_action_in_list,
    toggle_mode_in_list,
};
use crate::{OverlayOptions, OverlayOutcome};
use calloop::{
    LoopHandle, LoopSignal, RegistrationToken,
    timer::{TimeoutAction, Timer},
};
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
            BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, CursorIcon, PointerEvent, PointerEventKind,
            PointerHandler, ThemeSpec, ThemedPointer,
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
use std::time::{Duration, Instant};
use tiny_skia::{FilterQuality, Pixmap, PixmapMut, PixmapPaint, PixmapRef, Transform};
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
use wayloop_core::{
    CaptureAction, CaptureMode, Config, LanguagePreference, Messages, MotionScheme, ThemePreset,
    WheelMode, get_messages, parse_hex_color, resolve_theme,
};

/// Delay before displaying the hover tooltip pill over a capsule button.
const TOOLTIP_DELAY: Duration = Duration::from_millis(650);

/// Hard upper bound for the toolbar slide-out closing animation before forcing exit.
const CLOSE_ANIM_MAX_DURATION: Duration = Duration::from_millis(180);

/// Accumulated smooth-scroll delta required to step one action/mode.
const SCROLL_THRESHOLD: f64 = 10.0;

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
    /// Owned premultiplied clean pixmap only allocated when `captured_frame` contains alpha < 255.
    clean_bg: Option<Pixmap>,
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
    prev_hud_damage: Option<(u32, u32, u32, u32)>,
    needs_full_blit: bool,
}

fn clean_bg_ref<'a>(
    clean_bg: &'a Option<Pixmap>,
    captured_frame: &'a Option<CapturedFrame>,
) -> Option<PixmapRef<'a>> {
    if let Some(pm) = clean_bg.as_ref() {
        return Some(pm.as_ref());
    }
    let frame = captured_frame.as_ref()?;
    PixmapRef::from_bytes(&frame.rgba, frame.width, frame.height)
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
    pub(crate) loop_handle: LoopHandle<'static, Self>,
    pub(crate) loop_signal: LoopSignal,
    ui_timer_token: Option<RegistrationToken>,

    pub(crate) options: OverlayOptions,
    pub(crate) messages: &'static Messages,
    pub(crate) selection_style: SelectionStyle,
    pub(crate) toolbar_theme: ToolbarTheme,
    pub(crate) text_renderer: TextRenderer,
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

    settings_open: bool,
    settings_tab: SettingsTab,
    settings_saved_flash: bool,
    termonet_loaded: bool,
    focused_field: Option<EditableField>,
    edit_buffer: String,
    motion: UiMotionState,
    active_slider: Option<(SliderKind, UiRect)>,
    last_dim_rebake_pct: Option<u8>,
    hovered_button: Option<ToolbarButtonKind>,
    tooltip_button: Option<ToolbarButtonKind>,
    hover_since: Option<Instant>,
    tooltip_visible: bool,
    scroll_accum: f64,
    rmb_held: bool,
    rmb_used_for_scroll: bool,
    last_activity: Instant,

    pub(crate) exit: bool,
    pub(crate) closing: bool,
    closing_started: Option<Instant>,
    closing_final_frame_sent: bool,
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
        loop_handle: LoopHandle<'static, Self>,
        loop_signal: LoopSignal,
        options: OverlayOptions,
        captured_outputs: Vec<CapturedOutput>,
    ) -> Self {
        let resolved_theme = resolve_theme(&options.base_config.theme);
        let selection_style = SelectionStyle {
            accent_rgba: resolved_theme.palette.primary,
            stroke_width: options.stroke_width,
            corner_radius: options.corner_radius as f32,
        };
        let toolbar_theme = ToolbarTheme::from_palette(
            resolved_theme.palette,
            options.base_config.theme.corner_radius,
        );
        let messages = get_messages(options.language);
        let text_renderer = TextRenderer::load_system_font(&options.base_config.theme.font_family);
        let motion = UiMotionState::new(&options.base_config);
        let initial_dim_pct = (options.dim_opacity.clamp(0.0, 1.0) * 100.0).round() as u8;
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
            loop_handle,
            loop_signal,
            ui_timer_token: None,
            options,
            messages,
            selection_style,
            toolbar_theme,
            text_renderer,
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
            settings_open: false,
            settings_tab: SettingsTab::Toolbar,
            settings_saved_flash: false,
            termonet_loaded: resolved_theme.termonet_loaded,
            focused_field: None,
            edit_buffer: String::new(),
            motion,
            active_slider: None,
            last_dim_rebake_pct: Some(initial_dim_pct),
            hovered_button: None,
            tooltip_button: None,
            hover_since: None,
            tooltip_visible: false,
            scroll_accum: 0.0,
            rmb_held: false,
            rmb_used_for_scroll: false,
            last_activity: Instant::now(),
            exit: false,
            closing: false,
            closing_started: None,
            closing_final_frame_sent: false,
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
        self.captured_outputs.shrink_to_fit();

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

        let matched_idx = match_captured_output_index(
            &self.captured_outputs,
            output_name.as_deref(),
            logical_pos,
            idx,
        );

        let (captured_frame, clean_bg, dimmed_bg, captured_dims) = if let Some(mi) = matched_idx {
            let cap = self.captured_outputs.remove(mi);
            let (dimmed, all_opaque) = bake_dimmed_pixmap_with_opacity_info(
                &cap.frame.rgba,
                cap.frame.width,
                cap.frame.height,
                self.options.dim_opacity,
            )?;
            let clean = if all_opaque {
                None
            } else {
                Some(bake_clean_pixmap(
                    &cap.frame.rgba,
                    cap.frame.width,
                    cap.frame.height,
                )?)
            };
            let dims = (cap.frame.width, cap.frame.height);
            (Some(cap.frame), clean, dimmed, Some(dims))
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
            (None, Some(clean), dimmed, None)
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
            prev_hud_damage: None,
            needs_full_blit: true,
        });

        Ok(())
    }

    /// Cancels the overlay session and signals the event loop to exit cleanly.
    pub(crate) fn cancel_and_exit(&mut self) {
        if !self.exit {
            debug!("Overlay session cancelled; stopping event loop");
            self.exit = true;
            self.closing = false;
            self.rmb_held = false;
            self.rmb_used_for_scroll = false;
            self.outcome = Some(OverlayOutcome::Cancelled);
            self.loop_signal.stop();
        }
    }

    /// Starts a smooth toolbar slide-out before exiting, or exits immediately if repeated/disabled.
    pub(crate) fn request_animated_cancel(&mut self) {
        if self.exit {
            return;
        }
        if self.closing {
            self.cancel_and_exit();
            return;
        }
        let scheme = self.options.base_config.theme.motion;
        let any_configured = self.surfaces.iter().any(|s| s.configured);
        if scheme == MotionScheme::Off
            || !self.options.show_toolbar
            || !self.motion.is_capsule_visible()
            || !any_configured
        {
            self.cancel_and_exit();
            return;
        }
        self.closing = true;
        self.closing_started = Some(Instant::now());
        self.closing_final_frame_sent = false;
        self.settings_open = false;
        self.focused_field = None;
        self.edit_buffer.clear();
        self.active_slider = None;
        self.active_gesture = None;
        self.hovered_button = None;
        self.hover_since = None;
        self.tooltip_visible = false;
        self.cancel_ui_timer();
        self.rmb_held = false;
        self.rmb_used_for_scroll = false;
        self.motion.set_capsule_visible(false, scheme);
        self.motion.set_popover_open(false, scheme);
        self.motion.set_tooltip_visible(false, scheme);
        self.schedule_ui_timer(CLOSE_ANIM_MAX_DURATION);
        self.mark_toolbar_surface_dirty();
    }

    /// Completes shutdown once the dismiss animation presents its final off-screen frame or times out.
    pub(crate) fn check_closing_finished(&mut self) {
        if !self.closing || self.exit {
            return;
        }
        if self
            .closing_started
            .is_some_and(|t| t.elapsed() >= CLOSE_ANIM_MAX_DURATION)
        {
            debug!("Closing animation reached hard duration cap; exiting overlay");
            self.cancel_and_exit();
            return;
        }
        if self.motion.is_capsule_dismissed() && self.closing_final_frame_sent {
            self.cancel_and_exit();
        }
    }

    /// Resets the inactivity watchdog timestamp upon any user input event.
    pub(crate) fn touch_activity(&mut self) {
        self.last_activity = Instant::now();
    }

    /// Checks whether the inactivity watchdog expired. Returns remaining duration if still active.
    pub(crate) fn check_idle_timeout(&self) -> Option<Duration> {
        let limit = Duration::from_secs(self.options.idle_timeout_secs);
        let elapsed = self.last_activity.elapsed();
        limit.checked_sub(elapsed)
    }

    /// Cancels any pending one-shot tooltip or closing-timeout timer.
    fn cancel_ui_timer(&mut self) {
        if let Some(token) = self.ui_timer_token.take() {
            self.loop_handle.remove(token);
        }
    }

    /// Arms a single one-shot timer (zero periodic idle wakeups when nothing is hovered/closing).
    fn schedule_ui_timer(&mut self, delay: Duration) {
        self.cancel_ui_timer();
        let timer = Timer::from_duration(delay);
        match self
            .loop_handle
            .insert_source(timer, |_deadline, _meta, st| {
                st.ui_timer_token = None;
                st.update_tooltip_timer();
                TimeoutAction::Drop
            }) {
            Ok(token) => self.ui_timer_token = Some(token),
            Err(err) => warn!(error = %err, "Failed to schedule one-shot overlay UI timer"),
        }
    }

    /// Reveals the hover tooltip once the cursor lingers on a capsule button past `TOOLTIP_DELAY`.
    pub(crate) fn update_tooltip_timer(&mut self) {
        self.check_closing_finished();
        if self.exit {
            return;
        }
        if self.closing {
            if self.motion.is_capsule_dismissed() && !self.closing_final_frame_sent {
                self.mark_toolbar_surface_dirty();
            } else if let Some(remaining) = self
                .closing_started
                .and_then(|t| CLOSE_ANIM_MAX_DURATION.checked_sub(t.elapsed()))
            {
                self.schedule_ui_timer(remaining);
            }
            return;
        }
        if self.settings_open || self.active_gesture.is_some() || self.tooltip_visible {
            return;
        }
        if let (Some(btn), Some(since)) = (self.hovered_button, self.hover_since) {
            let elapsed = since.elapsed();
            if elapsed >= TOOLTIP_DELAY {
                self.tooltip_visible = true;
                self.tooltip_button = Some(btn);
                self.mark_toolbar_surface_dirty();
            } else {
                self.schedule_ui_timer(TOOLTIP_DELAY - elapsed);
            }
        }
    }

    fn toolbar_surface_id(&self) -> Option<ObjectId> {
        self.active_surface_id
            .clone()
            .or_else(|| self.surfaces.first().map(|s| s.layer.wl_surface().id()))
    }

    fn mark_surface_dirty(&mut self, surf_id: &ObjectId) {
        if let Some(surface) = self
            .surfaces
            .iter_mut()
            .find(|s| s.layer.wl_surface().id() == *surf_id)
        {
            surface.dirty = true;
        }
    }

    fn mark_toolbar_surface_dirty(&mut self) {
        if let Some(id) = self.toolbar_surface_id() {
            self.mark_surface_dirty(&id);
        }
    }

    fn mark_all_surfaces_dirty(&mut self) {
        for surface in &mut self.surfaces {
            surface.dirty = true;
        }
    }

    fn settings_snapshot(&self) -> SettingsSnapshot<'_> {
        SettingsSnapshot {
            config: &self.options.base_config,
            active_tab: self.settings_tab,
            termonet_loaded: self.termonet_loaded,
            focused_field: self.focused_field,
            edit_buffer: &self.edit_buffer,
            saved_flash: self.settings_saved_flash,
        }
    }

    fn refresh_theme(&mut self) {
        let resolved = resolve_theme(&self.options.base_config.theme);
        self.termonet_loaded = resolved.termonet_loaded;
        self.toolbar_theme = ToolbarTheme::from_palette(
            resolved.palette,
            self.options.base_config.theme.corner_radius,
        );
        self.options.theme = self.options.base_config.theme.clone();
        self.options.corner_radius = self.options.base_config.theme.corner_radius;
        self.selection_style = SelectionStyle {
            accent_rgba: resolved.palette.primary,
            stroke_width: self.options.stroke_width,
            corner_radius: self.options.base_config.theme.corner_radius as f32,
        };
        self.mark_all_surfaces_dirty();
    }

    fn refresh_language(&mut self) {
        let lang = self.options.base_config.general.resolved_language();
        self.options.language = lang;
        self.messages = get_messages(lang);
        self.mark_all_surfaces_dirty();
    }

    fn sync_runtime_from_config(&mut self) {
        let cfg = &self.options.base_config;
        self.options.toolbar = cfg.toolbar.clone();
        self.options.dim_opacity = cfg.selection.dim_opacity;
        self.options.stroke_width = cfg.selection.stroke_width;
        self.options.lasso_padding = cfg.selection.lasso_padding;
        self.options.min_selection_px = cfg.selection.min_selection_px;
        self.options.corner_radius = cfg.theme.corner_radius;
        self.options.wheel_mode = cfg.general.wheel_mode;
        self.options.inhibit_shortcuts = cfg.security.inhibit_shortcuts;
        self.options.idle_timeout_secs = cfg.security.overlay_idle_timeout_secs;
        self.refresh_theme();
        self.refresh_language();
    }

    fn begin_field_edit(&mut self, field: EditableField) {
        let current = match field {
            EditableField::AccentHex => self.options.base_config.theme.accent.clone(),
            EditableField::ColorsFile => self.options.base_config.theme.colors_file.clone(),
            EditableField::FontFamily => self.options.base_config.theme.font_family.clone(),
            EditableField::SaveDir => self.options.base_config.storage.save_dir.clone(),
            EditableField::FilenameFormat => {
                self.options.base_config.storage.filename_format.clone()
            }
        };
        self.focused_field = Some(field);
        self.edit_buffer = current;
        self.mark_toolbar_surface_dirty();
    }

    fn commit_focused_field(&mut self) {
        let Some(field) = self.focused_field.take() else {
            return;
        };
        let value = self.edit_buffer.trim().to_string();
        self.edit_buffer.clear();
        if value.is_empty() {
            self.mark_toolbar_surface_dirty();
            return;
        }
        match field {
            EditableField::AccentHex => {
                if parse_hex_color(&value).is_some() {
                    self.options.base_config.theme.accent = value;
                    self.options.base_config.theme.preset = ThemePreset::Custom;
                    self.refresh_theme();
                }
            }
            EditableField::ColorsFile => {
                self.options.base_config.theme.colors_file = value;
                self.options.base_config.theme.preset = ThemePreset::Termonet;
                self.refresh_theme();
            }
            EditableField::FontFamily => {
                self.options.base_config.theme.font_family = value;
                self.text_renderer =
                    TextRenderer::load_system_font(&self.options.base_config.theme.font_family);
                self.options.theme.font_family = self.options.base_config.theme.font_family.clone();
            }
            EditableField::SaveDir => {
                self.options.base_config.storage.save_dir = value;
            }
            EditableField::FilenameFormat => {
                self.options.base_config.storage.filename_format = value;
            }
        }
        self.mark_toolbar_surface_dirty();
    }

    fn compute_layout_for_surface(&self, surface: &OverlaySurface) -> ToolbarLayout {
        let screen = (surface.logical_width.max(1), surface.logical_height.max(1));
        compute_toolbar_layout(
            &self.options.toolbar,
            screen,
            self.messages,
            self.settings_open,
            self.settings_snapshot(),
            &self.text_renderer,
        )
    }

    fn clear_all_shortcuts_inhibitors(&mut self) {
        for surface in &mut self.surfaces {
            if let Some(inh) = surface.shortcuts_inhibitor.take() {
                inh.destroy();
            }
        }
    }

    fn rebake_all_dimmed_backgrounds(&mut self) {
        let opacity = self.options.dim_opacity;
        for surface in &mut self.surfaces {
            let new_dim = if let Some(ref cap) = surface.captured_frame {
                bake_dimmed_pixmap(&cap.rgba, cap.width, cap.height, opacity)
            } else {
                bake_solid_dimmed_pixmap(
                    surface.dimmed_bg.width(),
                    surface.dimmed_bg.height(),
                    opacity,
                )
            };
            match new_dim {
                Ok(pm) => {
                    surface.dimmed_bg = pm;
                    surface.scaled_dimmed = None;
                    surface.needs_full_blit = true;
                    surface.dirty = true;
                }
                Err(err) => warn!(error = %err, "Failed to re-bake dimmed background"),
            }
        }
    }

    fn apply_slider_drag(&mut self, kind: SliderKind, track: UiRect, pointer_x: f64) {
        let t = ((pointer_x as f32 - track.x) / track.w.max(1.0)).clamp(0.0, 1.0);
        kind.apply_normalized(&mut self.options.base_config, t);
        self.settings_saved_flash = false;
        match kind {
            SliderKind::EdgeMargin => {
                self.options.toolbar.margin = self.options.base_config.toolbar.margin;
                self.mark_toolbar_surface_dirty();
            }
            SliderKind::DimOpacity => {
                let next = self.options.base_config.selection.dim_opacity;
                self.options.dim_opacity = next;
                let pct = (next.clamp(0.0, 1.0) * 100.0).round() as u8;
                if self.last_dim_rebake_pct != Some(pct) {
                    self.last_dim_rebake_pct = Some(pct);
                    self.rebake_all_dimmed_backgrounds();
                } else {
                    self.mark_toolbar_surface_dirty();
                }
            }
            SliderKind::StrokeWidth => {
                let next = self.options.base_config.selection.stroke_width;
                self.options.stroke_width = next;
                self.selection_style.stroke_width = next;
                self.mark_all_surfaces_dirty();
            }
            SliderKind::CornerRadius => {
                self.options.corner_radius = self.options.base_config.theme.corner_radius;
                self.refresh_theme();
            }
            SliderKind::LassoPadding => {
                self.options.lasso_padding = self.options.base_config.selection.lasso_padding;
                self.mark_toolbar_surface_dirty();
            }
            SliderKind::MinSelection => {
                self.options.min_selection_px = self.options.base_config.selection.min_selection_px;
                self.mark_toolbar_surface_dirty();
            }
            SliderKind::IdleTimeout => {
                self.options.idle_timeout_secs =
                    self.options.base_config.security.overlay_idle_timeout_secs;
                self.mark_toolbar_surface_dirty();
            }
            SliderKind::MaxIpcMb => {
                self.mark_toolbar_surface_dirty();
            }
            SliderKind::FontSize => {
                self.mark_all_surfaces_dirty();
            }
            SliderKind::ClipMaxEntries
            | SliderKind::ClipMaxMemoryMb
            | SliderKind::ClipMaxEntryMb => {
                self.mark_toolbar_surface_dirty();
            }
        }
    }

    fn apply_settings_action(&mut self, action: SettingsAction) {
        self.settings_saved_flash = false;

        // Commit any open text edit before handling a different control.
        let keeps_focus = matches!(action, SettingsAction::FocusField(_));
        if !keeps_focus && self.focused_field.is_some() {
            self.commit_focused_field();
        }

        match action {
            SettingsAction::SelectTab(tab) => {
                self.settings_tab = tab;
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::DragSlider(_) => {}
            SettingsAction::FocusField(field) => {
                if self.focused_field == Some(field) {
                    self.commit_focused_field();
                } else {
                    self.commit_focused_field();
                    self.begin_field_edit(field);
                }
            }
            // Toolbar tab
            SettingsAction::ToggleMode(mode) => {
                toggle_mode_in_list(&mut self.options.base_config.toolbar.modes, mode);
                self.options.toolbar.modes = self.options.base_config.toolbar.modes.clone();
                if !self.options.toolbar.modes.contains(&self.options.mode)
                    && let Some(&first) = self.options.toolbar.modes.first()
                {
                    self.options.mode = first;
                }
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::ToggleAction(act) => {
                toggle_action_in_list(&mut self.options.base_config.toolbar.actions, act);
                self.options.toolbar.actions = self.options.base_config.toolbar.actions.clone();
                if !self.options.toolbar.actions.contains(&self.options.action)
                    && let Some(&first) = self.options.toolbar.actions.first()
                {
                    self.options.action = first;
                }
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::CycleDefaultMode => {
                let next = cycle_mode(
                    &ALL_CAPTURE_MODES,
                    self.options.base_config.general.default_mode,
                    1,
                );
                self.options.base_config.general.default_mode = next;
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::CycleDefaultAction => {
                let next = cycle_action(
                    &ALL_CAPTURE_ACTIONS,
                    self.options.base_config.general.default_action,
                    1,
                );
                self.options.base_config.general.default_action = next;
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::CyclePosition => {
                let next = next_toolbar_position(&self.options.base_config.toolbar.position);
                self.options.base_config.toolbar.position = next.clone();
                self.options.toolbar.position = next;
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::ToggleShowToolbar => {
                self.options.base_config.general.show_toolbar =
                    !self.options.base_config.general.show_toolbar;
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::ToggleShowLabels => {
                let next = !self.options.base_config.toolbar.show_labels;
                self.options.base_config.toolbar.show_labels = next;
                self.options.toolbar.show_labels = next;
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::CycleWheelMode => {
                let next = self.options.base_config.general.wheel_mode.next();
                self.options.base_config.general.wheel_mode = next;
                self.options.wheel_mode = next;
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::CycleLanguage => {
                let next = match self.options.base_config.general.language {
                    LanguagePreference::Auto => LanguagePreference::En,
                    LanguagePreference::En => LanguagePreference::Ru,
                    LanguagePreference::Ru => LanguagePreference::Auto,
                };
                self.options.base_config.general.language = next;
                self.refresh_language();
            }
            // Selection tab
            SettingsAction::SetDimOpacity(pct) => {
                let next = (pct as f32 / 100.0).clamp(0.0, 0.85);
                self.options.base_config.selection.dim_opacity = next;
                self.options.dim_opacity = next;
                self.last_dim_rebake_pct = Some(pct.min(85));
                self.rebake_all_dimmed_backgrounds();
            }
            // Theme tab
            SettingsAction::SelectThemePreset(preset) => {
                self.options.base_config.theme.preset = preset;
                self.refresh_theme();
            }
            SettingsAction::SetMotionScheme(scheme) => {
                self.options.base_config.theme.motion = scheme;
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::ReloadTermonet => {
                self.options.base_config.theme.preset = ThemePreset::Termonet;
                self.refresh_theme();
            }
            SettingsAction::ResetColorsFile => {
                self.options.base_config.theme.colors_file =
                    "~/.config/wayloop/colors.toml".to_string();
                self.refresh_theme();
            }
            SettingsAction::CycleFontPreset => {
                let cur = self.options.base_config.theme.font_family.as_str();
                let idx = FONT_PRESETS.iter().position(|&f| f == cur).unwrap_or(0);
                let next = FONT_PRESETS[(idx + 1) % FONT_PRESETS.len()];
                self.options.base_config.theme.font_family = next.to_string();
                self.options.theme.font_family = next.to_string();
                self.text_renderer = TextRenderer::load_system_font(next);
                self.mark_all_surfaces_dirty();
            }
            // System tab
            SettingsAction::SetSaveDirPreset(idx) => {
                if let Some(&dir) = SAVE_DIR_PRESETS.get(idx as usize) {
                    self.options.base_config.storage.save_dir = dir.to_string();
                    self.mark_toolbar_surface_dirty();
                }
            }
            SettingsAction::SetFilenamePreset(idx) => {
                if let Some(&fmt) = FILENAME_PRESETS.get(idx as usize) {
                    self.options.base_config.storage.filename_format = fmt.to_string();
                    self.mark_toolbar_surface_dirty();
                }
            }
            SettingsAction::ToggleInhibitShortcuts => {
                let next = !self.options.base_config.security.inhibit_shortcuts;
                self.options.base_config.security.inhibit_shortcuts = next;
                self.options.inhibit_shortcuts = next;
                if next {
                    self.ensure_shortcuts_inhibitors();
                } else {
                    self.clear_all_shortcuts_inhibitors();
                }
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::CycleSearchEngine => {
                let lens = &mut self.options.base_config.providers.google_lens;
                let next = lens.engine.next();
                lens.engine = next;
                ensure_engine_host_allowed(&mut lens.allowed_domains, next);
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::ToggleOfflineOnly => {
                self.options.base_config.security.offline_only =
                    !self.options.base_config.security.offline_only;
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::ToggleNotifySave => {
                self.options.base_config.notifications.on_save =
                    !self.options.base_config.notifications.on_save;
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::ToggleNotifyCopy => {
                self.options.base_config.notifications.on_copy =
                    !self.options.base_config.notifications.on_copy;
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::ToggleNotifyError => {
                self.options.base_config.notifications.on_error =
                    !self.options.base_config.notifications.on_error;
                self.mark_toolbar_surface_dirty();
            }
            // Clipboard tab
            SettingsAction::ToggleClipEnabled => {
                self.options.base_config.clipboard.enabled =
                    !self.options.base_config.clipboard.enabled;
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::ToggleClipPersist => {
                self.options.base_config.clipboard.persist =
                    !self.options.base_config.clipboard.persist;
                self.mark_toolbar_surface_dirty();
            }
            SettingsAction::ToggleClipIgnorePasswords => {
                self.options.base_config.clipboard.ignore_passwords =
                    !self.options.base_config.clipboard.ignore_passwords;
                self.mark_toolbar_surface_dirty();
            }
            // Footer
            SettingsAction::ResetDefaults => {
                self.options.base_config = Config::default();
                self.text_renderer =
                    TextRenderer::load_system_font(&self.options.base_config.theme.font_family);
                self.sync_runtime_from_config();
                self.rebake_all_dimmed_backgrounds();
                if self.options.inhibit_shortcuts {
                    self.ensure_shortcuts_inhibitors();
                } else {
                    self.clear_all_shortcuts_inhibitors();
                }
            }
            SettingsAction::SaveConfig => {
                match self.options.base_config.save_to_default_path() {
                    Ok(path) => {
                        debug!(path = ?path, "Saved live overlay settings to config.toml");
                        notify_daemon_reload_config(&self.options.base_config);
                        self.settings_saved_flash = true;
                    }
                    Err(err) => {
                        warn!(error = %err, "Failed to save overlay settings to config.toml");
                    }
                }
                self.mark_toolbar_surface_dirty();
            }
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
                self.mark_toolbar_surface_dirty();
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
        let action = self.options.action;
        let modifiers = self.modifiers;
        let style = self.selection_style;
        let min_selection_px = self.options.min_selection_px;
        let lasso_padding = self.options.lasso_padding;
        let show_toolbar = self.options.show_toolbar;
        let toolbar_surf_id = self.toolbar_surface_id();
        let hovered_button = self.hovered_button;
        let tooltip_visible = self.tooltip_visible && !self.settings_open;
        let tooltip_button = self.tooltip_button;
        let settings_open = self.settings_open;
        let scheme = self.options.base_config.theme.motion;
        let capsule_target_visible = show_toolbar && self.active_gesture.is_none() && !self.closing;
        let popover_visible = self.motion.is_popover_visible() || settings_open;
        self.motion.sync_switches(&self.options.base_config, scheme);
        self.motion
            .set_capsule_visible(capsule_target_visible, scheme);
        self.motion.set_popover_open(settings_open, scheme);
        self.motion.set_tooltip_visible(tooltip_visible, scheme);
        let toolbar_theme = self.toolbar_theme;
        let active_slider_kind = self.active_slider.map(|(k, _)| k);
        let messages = self.messages;
        let show_labels = self.options.toolbar.show_labels;
        let toolbar_cfg = &self.options.toolbar;
        let snapshot = SettingsSnapshot {
            config: &self.options.base_config,
            active_tab: self.settings_tab,
            termonet_loaded: self.termonet_loaded,
            focused_field: self.focused_field,
            edit_buffer: &self.edit_buffer,
            saved_flash: self.settings_saved_flash,
        };

        for surface in &mut self.surfaces {
            let surf_id = surface.layer.wl_surface().id();
            let gesture = self
                .active_gesture
                .as_ref()
                .filter(|(id, _)| *id == surf_id)
                .map(|(_, g)| g);
            let toolbar_layout = (show_toolbar
                && toolbar_surf_id.as_ref() == Some(&surf_id)
                && (capsule_target_visible || self.motion.is_capsule_visible() || popover_visible))
                .then(|| {
                    compute_toolbar_layout(
                        toolbar_cfg,
                        (surface.logical_width.max(1), surface.logical_height.max(1)),
                        messages,
                        popover_visible,
                        snapshot,
                        &self.text_renderer,
                    )
                });

            if let Some(ref layout) = toolbar_layout {
                let m_span = layout
                    .find_button(ToolbarButtonKind::Mode(mode))
                    .map(|b| (b.rect.x, b.rect.w));
                let a_span = layout
                    .find_button(ToolbarButtonKind::Action(action))
                    .map(|b| (b.rect.x, b.rect.w));
                let t_span = layout.active_tab_span();
                let p_h = layout.settings_panel_rect.map(|r| r.h);
                self.motion
                    .sync_layout_targets(m_span, a_span, t_span, p_h, scheme);
                let animating = self.motion.step_all(Instant::now(), scheme);
                if animating && !surface.frame_pending {
                    surface.dirty = true;
                }
                if self.closing
                    && self.motion.is_capsule_dismissed()
                    && !self.closing_final_frame_sent
                {
                    surface.dirty = true;
                }
            }

            if surface.configured && surface.dirty && !surface.frame_pending {
                match render_surface(
                    surface,
                    shm_format,
                    &qh,
                    mode,
                    action,
                    gesture,
                    modifiers,
                    style,
                    min_selection_px,
                    lasso_padding,
                    toolbar_layout.as_ref(),
                    hovered_button,
                    tooltip_button,
                    tooltip_visible,
                    settings_open,
                    show_labels,
                    toolbar_theme,
                    &self.motion,
                    active_slider_kind,
                    &self.text_renderer,
                ) {
                    Ok(()) => {
                        if self.closing
                            && toolbar_surf_id.as_ref() == Some(&surf_id)
                            && self.motion.is_capsule_dismissed()
                        {
                            self.closing_final_frame_sent = true;
                        }
                    }
                    Err(err) => {
                        warn!(
                            output = ?surface.output_name,
                            error = %err,
                            "Failed to render overlay surface"
                        );
                    }
                }
            }
        }
        self.check_closing_finished();
    }
}

/// Sends a best-effort `ReloadConfig` IPC notification to the running daemon after saving settings.
fn notify_daemon_reload_config(cfg: &Config) {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use wayloop_core::{FRAME_HEADER_LEN, IpcMessage, default_socket_path, encode_ipc_frame};

    let sock_path = default_socket_path();
    let max_bytes = cfg.security.effective_max_ipc_payload_bytes();
    let Ok(frame) = encode_ipc_frame(&IpcMessage::ReloadConfig) else {
        return;
    };
    let Ok(mut stream) = UnixStream::connect(&sock_path) else {
        debug!(socket = ?sock_path, "Daemon socket unavailable during live ReloadConfig notify");
        return;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    if stream.write_all(&frame).is_err() {
        return;
    }
    let mut header = [0u8; FRAME_HEADER_LEN];
    if stream.read_exact(&mut header).is_ok() {
        let len = u32::from_be_bytes(header);
        if len > 0 && len <= max_bytes {
            let mut body = vec![0u8; len as usize];
            let _ = stream.read_exact(&mut body);
        }
    }
}

fn ensure_scaled_pixmap(
    base: PixmapRef<'_>,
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
        scaled.draw_pixmap(0, 0, base, &paint, Transform::from_scale(sx, sy), None);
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
    action: CaptureAction,
    active_gesture: Option<&ActiveGesture>,
    modifiers: InputModifiers,
    style: SelectionStyle,
    min_selection_px: u32,
    lasso_padding: u32,
    toolbar_layout: Option<&ToolbarLayout>,
    hovered_button: Option<ToolbarButtonKind>,
    tooltip_button: Option<ToolbarButtonKind>,
    tooltip_visible: bool,
    settings_open: bool,
    show_labels: bool,
    toolbar_theme: ToolbarTheme,
    motion: &UiMotionState,
    active_slider: Option<SliderKind>,
    text_renderer: &TextRenderer,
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
        surface.needs_full_blit = true;
        surface.prev_hud_damage = None;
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
    let (active_buf, canvas, used_fallback_buf) = if surface.pool.canvas(&buffer).is_some() {
        let Some(c) = surface.pool.canvas(&buffer) else {
            return Err(OverlayError::Render(
                "Lost SHM canvas borrow for active buffer".to_string(),
            ));
        };
        (buffer, c, false)
    } else {
        let (second_buf, second_canvas) = surface
            .pool
            .create_buffer(buf_w_i32, buf_h_i32, stride_i32, wl_fmt)
            .map_err(|err| {
                OverlayError::Render(format!("Failed to allocate double-buffer slot: {}", err))
            })?;
        (second_buf, second_canvas, true)
    };

    {
        let base_clean_ref = clean_bg_ref(&surface.clean_bg, &surface.captured_frame)
            .ok_or_else(|| OverlayError::Render("Missing clean background pixmap".to_string()))?;
        ensure_scaled_pixmap(base_clean_ref, &mut surface.scaled_clean, buf_w, buf_h)?;
    }
    ensure_scaled_pixmap(
        surface.dimmed_bg.as_ref(),
        &mut surface.scaled_dimmed,
        buf_w,
        buf_h,
    )?;

    let dimmed_ref = surface
        .scaled_dimmed
        .as_ref()
        .map(Pixmap::as_ref)
        .unwrap_or_else(|| surface.dimmed_bg.as_ref());
    let clean_ref = surface
        .scaled_clean
        .as_ref()
        .map(Pixmap::as_ref)
        .or_else(|| clean_bg_ref(&surface.clean_bg, &surface.captured_frame))
        .ok_or_else(|| OverlayError::Render("Missing resolved clean background".to_string()))?;
    let frame_byte_len = (stride_u32 as usize)
        .checked_mul(buf_h as usize)
        .ok_or_else(|| OverlayError::Render("Frame buffer byte size overflow".to_string()))?;
    let direct_shm = shm_format == ShmTargetFormat::Abgr8888;
    let prev_hud_damage = surface.prev_hud_damage;
    let needs_full_blit = surface.needs_full_blit;

    let mut damage_rect = (0u32, 0u32, buf_w, buf_h);

    if let Some(gesture) = active_gesture {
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
                        .min(f64::from(buf_w.saturating_sub(x))) as u32;
                    let h = (f64::from(res.rect.height) * sy)
                        .ceil()
                        .min(f64::from(buf_h.saturating_sub(y))) as u32;
                    wayloop_core::CropRect::new(x, y, w, h)
                }
            })
        } else {
            None
        };

        let draw_active = |target: &mut PixmapMut<'_>| {
            compose_selection_frame_mut(
                target,
                clean_ref,
                dimmed_ref,
                mode,
                gesture,
                modifiers,
                logical_bounds,
                style,
                smart_rect,
            );
            if let Some(layout) = toolbar_layout
                && motion.is_capsule_visible()
            {
                let scale = (buf_w as f32 / logical_bounds.0 as f32).max(0.5);
                draw_toolbar_capsule_mut(
                    target,
                    layout,
                    mode,
                    action,
                    None,
                    false,
                    show_labels,
                    toolbar_theme,
                    motion,
                    scale,
                    text_renderer,
                );
            }
        };

        if direct_shm {
            surface.frame_pixmap = None;
            let Some(slice) = canvas.get_mut(..frame_byte_len) else {
                return Err(OverlayError::Render("SHM canvas too small".to_string()));
            };
            let Some(mut target) = PixmapMut::from_bytes(slice, buf_w, buf_h) else {
                return Err(OverlayError::Render(
                    "Failed to construct PixmapMut over SHM canvas".to_string(),
                ));
            };
            draw_active(&mut target);
        } else {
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
                draw_active(&mut frame_out.as_mut());
                blit_pixmap_to_shm(frame_out, canvas, shm_format)?;
            }
        }
        surface.prev_hud_damage = None;
        surface.needs_full_blit = true;
    } else if let Some(layout) = toolbar_layout {
        let logical_bounds = (surface.logical_width.max(1), surface.logical_height.max(1));
        let scale = (buf_w as f32 / logical_bounds.0 as f32).max(0.5);
        let curr_rect = rect_to_physical_clamped(layout.hud_bounds(), scale, buf_w, buf_h);

        let draw_hud = |target: &mut PixmapMut<'_>, do_full: bool| {
            if do_full {
                target.data_mut().copy_from_slice(dimmed_ref.data());
            } else if let Some(prev) = prev_hud_damage {
                copy_pixmap_rect_mut(dimmed_ref, target, prev.0, prev.1, prev.2, prev.3);
            }

            draw_toolbar_capsule_mut(
                target,
                layout,
                mode,
                action,
                hovered_button,
                settings_open,
                show_labels,
                toolbar_theme,
                motion,
                scale,
                text_renderer,
            );
            let tip_target = if tooltip_visible {
                hovered_button
            } else {
                tooltip_button
            };
            if let Some(kind) = tip_target
                && motion.is_capsule_visible()
                && (tooltip_visible || motion.tooltip_alpha.value > 0.02)
                && let Some(btn) = layout.find_button(kind)
            {
                draw_tooltip_mut(
                    target,
                    btn,
                    layout.combined_rect,
                    logical_bounds,
                    toolbar_theme,
                    motion.tooltip_alpha.value,
                    scale,
                    text_renderer,
                );
            }
            if settings_open || motion.is_popover_visible() {
                draw_settings_panel_mut(
                    target,
                    layout,
                    toolbar_theme,
                    motion,
                    active_slider,
                    scale,
                    text_renderer,
                );
            }
        };

        if direct_shm {
            surface.frame_pixmap = None;
            let do_full = needs_full_blit || used_fallback_buf || prev_hud_damage.is_none();
            let Some(slice) = canvas.get_mut(..frame_byte_len) else {
                return Err(OverlayError::Render("SHM canvas too small".to_string()));
            };
            let Some(mut target) = PixmapMut::from_bytes(slice, buf_w, buf_h) else {
                return Err(OverlayError::Render(
                    "Failed to construct PixmapMut over SHM canvas".to_string(),
                ));
            };
            draw_hud(&mut target, do_full);
            damage_rect = if do_full {
                (0, 0, buf_w, buf_h)
            } else if let Some(prev) = prev_hud_damage {
                union_damage_rect(prev, curr_rect)
            } else {
                (0, 0, buf_w, buf_h)
            };
        } else {
            let needs_frame_alloc = match surface.frame_pixmap.as_ref() {
                Some(existing) => existing.width() != buf_w || existing.height() != buf_h,
                None => true,
            };
            let do_full = needs_frame_alloc
                || needs_full_blit
                || used_fallback_buf
                || prev_hud_damage.is_none();
            if needs_frame_alloc {
                surface.frame_pixmap = Some(Pixmap::new(buf_w, buf_h).ok_or_else(|| {
                    OverlayError::Render("Failed to allocate composite frame Pixmap".to_string())
                })?);
            }
            if let Some(frame_out) = surface.frame_pixmap.as_mut() {
                draw_hud(&mut frame_out.as_mut(), do_full);
                if do_full {
                    blit_pixmap_to_shm(frame_out, canvas, shm_format)?;
                    damage_rect = (0, 0, buf_w, buf_h);
                } else if let Some(prev) = prev_hud_damage {
                    let u = union_damage_rect(prev, curr_rect);
                    blit_pixmap_rect_to_shm(frame_out, canvas, shm_format, u.0, u.1, u.2, u.3)?;
                    damage_rect = u;
                } else {
                    blit_pixmap_to_shm(frame_out, canvas, shm_format)?;
                }
            }
        }
        surface.prev_hud_damage = Some(curr_rect);
        surface.needs_full_blit = used_fallback_buf;
    } else {
        surface.prev_hud_damage = None;
        surface.needs_full_blit = used_fallback_buf;
        if direct_shm {
            surface.frame_pixmap = None;
            let src = dimmed_ref.data();
            let Some(dst) = canvas.get_mut(..src.len()) else {
                return Err(OverlayError::Render("SHM canvas too small".to_string()));
            };
            dst.copy_from_slice(src);
        } else {
            let src = dimmed_ref.data();
            if canvas.len() < src.len() {
                return Err(OverlayError::Render(format!(
                    "SHM destination buffer too small: expected {} bytes, got {}",
                    src.len(),
                    canvas.len()
                )));
            }
            let (src_chunks, _) = src.as_chunks::<4>();
            let (dst_chunks, _) = canvas[..src.len()].as_chunks_mut::<4>();
            for (src_px, dst_px) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
                *dst_px = [src_px[2], src_px[1], src_px[0], src_px[3]];
            }
        }
    }

    let wl_surface = surface.layer.wl_surface();
    wl_surface.damage_buffer(
        damage_rect.0 as i32,
        damage_rect.1 as i32,
        damage_rect.2.max(1) as i32,
        damage_rect.3.max(1) as i32,
    );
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

fn rect_to_physical_clamped(
    rect: UiRect,
    scale: f32,
    max_w: u32,
    max_h: u32,
) -> (u32, u32, u32, u32) {
    let x0 = (rect.x * scale).floor().max(0.0) as u32;
    let y0 = (rect.y * scale).floor().max(0.0) as u32;
    let x1 = ((rect.x + rect.w) * scale).ceil().max(0.0) as u32;
    let y1 = ((rect.y + rect.h) * scale).ceil().max(0.0) as u32;
    let cx0 = x0.min(max_w);
    let cy0 = y0.min(max_h);
    let cx1 = x1.min(max_w);
    let cy1 = y1.min(max_h);
    (cx0, cy0, cx1.saturating_sub(cx0), cy1.saturating_sub(cy0))
}

fn union_damage_rect(a: (u32, u32, u32, u32), b: (u32, u32, u32, u32)) -> (u32, u32, u32, u32) {
    let x0 = a.0.min(b.0);
    let y0 = a.1.min(b.1);
    let x1 = a.0.saturating_add(a.2).max(b.0.saturating_add(b.2));
    let y1 = a.1.saturating_add(a.3).max(b.1.saturating_add(b.3));
    (x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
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
        if self.closing && self.closing_final_frame_sent && self.motion.is_capsule_dismissed() {
            self.cancel_and_exit();
            return;
        }
        let shm_format = self.shm_format;
        let mode = self.options.mode;
        let action = self.options.action;
        let modifiers = self.modifiers;
        let style = self.selection_style;
        let min_selection_px = self.options.min_selection_px;
        let lasso_padding = self.options.lasso_padding;
        let show_toolbar = self.options.show_toolbar;
        let toolbar_surf_id = self.toolbar_surface_id();
        let hovered_button = self.hovered_button;
        let tooltip_visible = self.tooltip_visible && !self.settings_open;
        let tooltip_button = self.tooltip_button;
        let settings_open = self.settings_open;
        let scheme = self.options.base_config.theme.motion;
        let capsule_target_visible = show_toolbar && self.active_gesture.is_none() && !self.closing;
        let popover_visible = self.motion.is_popover_visible() || settings_open;
        self.motion.sync_switches(&self.options.base_config, scheme);
        self.motion
            .set_capsule_visible(capsule_target_visible, scheme);
        self.motion.set_popover_open(settings_open, scheme);
        self.motion.set_tooltip_visible(tooltip_visible, scheme);
        let show_labels = self.options.toolbar.show_labels;
        let toolbar_theme = self.toolbar_theme;
        let active_slider_kind = self.active_slider.map(|(k, _)| k);
        let messages = self.messages;
        let toolbar_cfg = &self.options.toolbar;
        let snapshot = SettingsSnapshot {
            config: &self.options.base_config,
            active_tab: self.settings_tab,
            termonet_loaded: self.termonet_loaded,
            focused_field: self.focused_field,
            edit_buffer: &self.edit_buffer,
            saved_flash: self.settings_saved_flash,
        };
        let active_id = self.active_gesture.as_ref().map(|(id, _)| id.clone());
        let active_gesture_ref = self.active_gesture.as_ref().map(|(_, g)| g);

        if let Some(s) = self
            .surfaces
            .iter_mut()
            .find(|s| s.layer.wl_surface() == surface)
        {
            s.frame_pending = false;
            let surf_id = s.layer.wl_surface().id();
            let gesture = if active_id.as_ref() == Some(&surf_id) {
                active_gesture_ref
            } else {
                None
            };
            let toolbar_layout = (show_toolbar
                && toolbar_surf_id.as_ref() == Some(&surf_id)
                && (capsule_target_visible || self.motion.is_capsule_visible() || popover_visible))
                .then(|| {
                    compute_toolbar_layout(
                        toolbar_cfg,
                        (s.logical_width.max(1), s.logical_height.max(1)),
                        messages,
                        popover_visible,
                        snapshot,
                        &self.text_renderer,
                    )
                });
            let mut still_animating = false;
            if let Some(ref layout) = toolbar_layout {
                let m_span = layout
                    .find_button(ToolbarButtonKind::Mode(mode))
                    .map(|b| (b.rect.x, b.rect.w));
                let a_span = layout
                    .find_button(ToolbarButtonKind::Action(action))
                    .map(|b| (b.rect.x, b.rect.w));
                let t_span = layout.active_tab_span();
                let p_h = layout.settings_panel_rect.map(|r| r.h);
                self.motion
                    .sync_layout_targets(m_span, a_span, t_span, p_h, scheme);
                still_animating = self.motion.step_all(Instant::now(), scheme);
                if still_animating
                    || (self.closing
                        && self.motion.is_capsule_dismissed()
                        && !self.closing_final_frame_sent)
                {
                    s.dirty = true;
                }
            }
            if s.dirty && s.configured {
                match render_surface(
                    s,
                    shm_format,
                    qh,
                    mode,
                    action,
                    gesture,
                    modifiers,
                    style,
                    min_selection_px,
                    lasso_padding,
                    toolbar_layout.as_ref(),
                    hovered_button,
                    tooltip_button,
                    tooltip_visible,
                    settings_open,
                    show_labels,
                    toolbar_theme,
                    &self.motion,
                    active_slider_kind,
                    &self.text_renderer,
                ) {
                    Ok(()) => {
                        if self.closing
                            && toolbar_surf_id.as_ref() == Some(&surf_id)
                            && self.motion.is_capsule_dismissed()
                        {
                            self.closing_final_frame_sent = true;
                        }
                    }
                    Err(err) => {
                        warn!(output = ?s.output_name, error = %err, "Failed to render frame update");
                    }
                }
            }
            // Schedule next VSync tick only while springs are still moving (0% idle CPU).
            if still_animating {
                s.dirty = true;
            }
        }
        self.check_closing_finished();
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
        let action = self.options.action;
        let modifiers = self.modifiers;
        let style = self.selection_style;
        let min_selection_px = self.options.min_selection_px;
        let lasso_padding = self.options.lasso_padding;
        let show_toolbar = self.options.show_toolbar;
        let toolbar_surf_id = self.toolbar_surface_id();
        let hovered_button = self.hovered_button;
        let tooltip_visible = self.tooltip_visible && !self.settings_open;
        let tooltip_button = self.tooltip_button;
        let settings_open = self.settings_open;
        let show_labels = self.options.toolbar.show_labels;
        let toolbar_theme = self.toolbar_theme;
        let messages = self.messages;
        let toolbar_cfg = &self.options.toolbar;
        let snapshot = SettingsSnapshot {
            config: &self.options.base_config,
            active_tab: self.settings_tab,
            termonet_loaded: self.termonet_loaded,
            focused_field: self.focused_field,
            edit_buffer: &self.edit_buffer,
            saved_flash: self.settings_saved_flash,
        };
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
        surface.needs_full_blit = true;
        surface.dirty = true;

        let surf_id = surface.layer.wl_surface().id();
        let gesture = if active_id.as_ref() == Some(&surf_id) {
            active_gesture_ref
        } else {
            None
        };
        let toolbar_layout =
            (show_toolbar && active_id.is_none() && toolbar_surf_id.as_ref() == Some(&surf_id))
                .then(|| {
                    compute_toolbar_layout(
                        toolbar_cfg,
                        (surface.logical_width.max(1), surface.logical_height.max(1)),
                        messages,
                        settings_open || self.motion.is_popover_visible(),
                        snapshot,
                        &self.text_renderer,
                    )
                });
        if let Some(ref layout) = toolbar_layout {
            let scheme = self.options.base_config.theme.motion;
            let m_span = layout
                .find_button(ToolbarButtonKind::Mode(mode))
                .map(|b| (b.rect.x, b.rect.w));
            let a_span = layout
                .find_button(ToolbarButtonKind::Action(action))
                .map(|b| (b.rect.x, b.rect.w));
            let t_span = layout.active_tab_span();
            let p_h = layout.settings_panel_rect.map(|r| r.h);
            self.motion
                .sync_layout_targets(m_span, a_span, t_span, p_h, scheme);
        }
        let active_slider_kind = self.active_slider.map(|(k, _)| k);
        if !surface.frame_pending
            && let Err(err) = render_surface(
                surface,
                shm_format,
                qh,
                mode,
                action,
                gesture,
                modifiers,
                style,
                min_selection_px,
                lasso_padding,
                toolbar_layout.as_ref(),
                hovered_button,
                tooltip_button,
                tooltip_visible,
                settings_open,
                show_labels,
                toolbar_theme,
                &self.motion,
                active_slider_kind,
                &self.text_renderer,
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
        self.touch_activity();

        if self.closing {
            if event.keysym == Keysym::Escape {
                self.cancel_and_exit();
            }
            return;
        }

        // Route typing directly into the focused inline settings text field.
        if self.settings_open
            && let Some(field) = self.focused_field
        {
            match event.keysym {
                Keysym::Escape => {
                    self.focused_field = None;
                    self.edit_buffer.clear();
                    self.refresh_theme();
                    self.mark_toolbar_surface_dirty();
                }
                Keysym::Return | Keysym::KP_Enter => {
                    self.commit_focused_field();
                }
                Keysym::BackSpace => {
                    if self.modifiers.ctrl {
                        self.edit_buffer.clear();
                    } else {
                        self.edit_buffer.pop();
                    }
                    self.mark_toolbar_surface_dirty();
                }
                Keysym::u | Keysym::U if self.modifiers.ctrl => {
                    self.edit_buffer.clear();
                    self.mark_toolbar_surface_dirty();
                }
                _ => {
                    if !self.modifiers.ctrl
                        && let Some(utf8) = event.utf8.as_deref()
                    {
                        for ch in utf8.chars() {
                            if !ch.is_control() && self.edit_buffer.chars().count() < 160 {
                                self.edit_buffer.push(ch);
                            }
                        }
                        if field == EditableField::AccentHex
                            && parse_hex_color(self.edit_buffer.trim()).is_some()
                        {
                            self.options.base_config.theme.accent =
                                self.edit_buffer.trim().to_string();
                            self.options.base_config.theme.preset = ThemePreset::Custom;
                            self.refresh_theme();
                        }
                        self.mark_toolbar_surface_dirty();
                    }
                }
            }
            return;
        }

        match event.keysym {
            Keysym::Escape => {
                if self.settings_open {
                    self.settings_open = false;
                    self.mark_toolbar_surface_dirty();
                } else {
                    self.request_animated_cancel();
                }
            }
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
            self.touch_activity();
            if self.closing {
                if matches!(
                    event.kind,
                    PointerEventKind::Press {
                        button: BTN_RIGHT,
                        ..
                    }
                ) {
                    self.cancel_and_exit();
                    return;
                }
                continue;
            }
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    let prev_id = self.active_surface_id.replace(event.surface.id());
                    self.pointer_pos = Some(event.position);
                    if let Some(ptr) = self.pointer.as_ref() {
                        ptr.set_cursor(conn, CursorIcon::Crosshair);
                    }
                    if prev_id.as_ref() != self.active_surface_id.as_ref() {
                        self.hovered_button = None;
                        self.hover_since = None;
                        self.tooltip_visible = false;
                        self.cancel_ui_timer();
                        self.mark_all_surfaces_dirty();
                    }
                    trace!(
                        surface = ?self.active_surface_id,
                        pos = ?self.pointer_pos,
                        "Pointer entered overlay surface"
                    );
                }
                PointerEventKind::Leave { .. } => {
                    if self.active_surface_id.as_ref() == Some(&event.surface.id()) {
                        self.hovered_button = None;
                        self.hover_since = None;
                        self.tooltip_visible = false;
                        self.cancel_ui_timer();
                        self.rmb_held = false;
                        self.rmb_used_for_scroll = false;
                        self.mark_surface_dirty(&event.surface.id());
                    }
                }
                PointerEventKind::Motion { .. } => {
                    self.active_surface_id = Some(event.surface.id());
                    self.pointer_pos = Some(event.position);
                    if let Some((kind, track)) = self.active_slider {
                        self.apply_slider_drag(kind, track, event.position.0);
                        continue;
                    }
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
                        continue;
                    }

                    if self.options.show_toolbar
                        && let Some(surface) = self
                            .surfaces
                            .iter()
                            .find(|s| s.layer.wl_surface().id() == event.surface.id())
                    {
                        let layout = self.compute_layout_for_surface(surface);
                        let new_hover = layout.hit_test_capsule(event.position.0, event.position.1);
                        if new_hover != self.hovered_button {
                            self.hovered_button = new_hover;
                            self.hover_since = new_hover.map(|_| Instant::now());
                            self.tooltip_visible = false;
                            if new_hover.is_some() && !self.settings_open {
                                self.schedule_ui_timer(TOOLTIP_DELAY);
                            } else {
                                self.cancel_ui_timer();
                            }
                            self.mark_surface_dirty(&event.surface.id());
                        }
                    }
                }
                PointerEventKind::Press { button, .. } => {
                    if button == BTN_RIGHT {
                        if self.active_gesture.is_some()
                            || self.settings_open
                            || self.options.wheel_mode == WheelMode::Off
                        {
                            self.request_animated_cancel();
                        } else {
                            self.rmb_held = true;
                            self.rmb_used_for_scroll = false;
                        }
                        return;
                    }
                    if button == BTN_MIDDLE {
                        if self.active_gesture.is_none() && !self.settings_open {
                            match resolve_wheel_target(self.options.wheel_mode, true) {
                                Some(WheelTarget::Mode) => {
                                    self.options.mode = cycle_mode(
                                        &self.options.toolbar.modes,
                                        self.options.mode,
                                        1,
                                    );
                                    self.mark_toolbar_surface_dirty();
                                }
                                Some(WheelTarget::Action) => {
                                    self.options.action = cycle_action(
                                        &self.options.toolbar.actions,
                                        self.options.action,
                                        1,
                                    );
                                    self.mark_toolbar_surface_dirty();
                                }
                                None => {}
                            }
                        }
                        return;
                    }
                    if button == BTN_LEFT {
                        let surf_id = event.surface.id();

                        // Handle capsule and inline settings clicks before starting a selection drag.
                        if self.options.show_toolbar
                            && let Some(surface) = self
                                .surfaces
                                .iter()
                                .find(|s| s.layer.wl_surface().id() == surf_id)
                        {
                            let layout = self.compute_layout_for_surface(surface);
                            if let Some(kind) =
                                layout.hit_test_capsule(event.position.0, event.position.1)
                            {
                                match kind {
                                    ToolbarButtonKind::Mode(m) => {
                                        self.options.mode = m;
                                        self.settings_saved_flash = false;
                                        self.mark_surface_dirty(&surf_id);
                                    }
                                    ToolbarButtonKind::Action(a) => {
                                        self.options.action = a;
                                        self.settings_saved_flash = false;
                                        self.mark_surface_dirty(&surf_id);
                                    }
                                    ToolbarButtonKind::Settings => {
                                        if self.settings_open && self.focused_field.is_some() {
                                            self.commit_focused_field();
                                        }
                                        self.settings_open = !self.settings_open;
                                        self.tooltip_visible = false;
                                        self.cancel_ui_timer();
                                        self.mark_surface_dirty(&surf_id);
                                    }
                                    ToolbarButtonKind::Close => {
                                        self.request_animated_cancel();
                                    }
                                }
                                return;
                            }
                            if self.settings_open {
                                if let Some((kind, track)) =
                                    layout.hit_test_slider(event.position.0, event.position.1)
                                {
                                    if self.focused_field.is_some() {
                                        self.commit_focused_field();
                                    }
                                    self.active_slider = Some((kind, track));
                                    self.apply_slider_drag(kind, track, event.position.0);
                                    return;
                                }
                                if let Some(setting_action) =
                                    layout.hit_test_settings(event.position.0, event.position.1)
                                {
                                    self.apply_settings_action(setting_action);
                                } else {
                                    if self.focused_field.is_some() {
                                        self.commit_focused_field();
                                    }
                                    self.settings_open = false;
                                    self.mark_surface_dirty(&surf_id);
                                }
                                return;
                            }
                        }

                        self.hovered_button = None;
                        self.hover_since = None;
                        self.tooltip_visible = false;
                        self.cancel_ui_timer();

                        if self.options.mode == CaptureMode::Full {
                            let gesture = ActiveGesture::start(CaptureMode::Full, event.position);
                            self.complete_gesture(&surf_id, gesture);
                            return;
                        }
                        self.active_gesture = Some((
                            surf_id.clone(),
                            ActiveGesture::start(self.options.mode, event.position),
                        ));
                        self.mark_surface_dirty(&surf_id);
                        self.mark_toolbar_surface_dirty();
                    }
                }
                PointerEventKind::Release { button, .. } => {
                    if button == BTN_RIGHT {
                        if self.rmb_held {
                            self.rmb_held = false;
                            let used = std::mem::take(&mut self.rmb_used_for_scroll);
                            if !used {
                                self.request_animated_cancel();
                                return;
                            }
                        }
                        continue;
                    }
                    if button == BTN_LEFT {
                        if self.active_slider.take().is_some() {
                            self.mark_toolbar_surface_dirty();
                            return;
                        }
                        if let Some((surf_id, gesture)) = self.active_gesture.take() {
                            self.complete_gesture(&surf_id, gesture);
                            if self.exit {
                                return;
                            }
                        }
                    }
                }
                PointerEventKind::Axis { vertical, .. } => {
                    if self.active_gesture.is_none()
                        && !self.settings_open
                        && self.options.wheel_mode != WheelMode::Off
                    {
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
                            let secondary = self.rmb_held || self.modifiers.shift;
                            if self.rmb_held {
                                self.rmb_used_for_scroll = true;
                            }
                            match resolve_wheel_target(self.options.wheel_mode, secondary) {
                                Some(WheelTarget::Mode) => {
                                    self.options.mode = cycle_mode(
                                        &self.options.toolbar.modes,
                                        self.options.mode,
                                        step,
                                    );
                                    self.mark_toolbar_surface_dirty();
                                }
                                Some(WheelTarget::Action) => {
                                    self.options.action = cycle_action(
                                        &self.options.toolbar.actions,
                                        self.options.action,
                                        step,
                                    );
                                    self.mark_toolbar_surface_dirty();
                                }
                                None => {}
                            }
                        }
                    }
                }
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
