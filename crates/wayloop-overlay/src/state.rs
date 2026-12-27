//! Wayland layer-shell state management, multi-monitor surfaces, and event handlers.

use crate::error::{OverlayError, OverlayResult};
use crate::motion::UiMotionState;
use crate::render::{
    SelectionStyle, ShmTargetFormat, bake_clean_pixmap, bake_dimmed_pixmap_with_opacity_info,
    bake_solid_dimmed_pixmap, match_captured_output_index, select_shm_format,
};
use crate::selection::{ActiveGesture, InputModifiers, extract_masked_crop};
use crate::text::TextRenderer;
use crate::toolbar::{
    EditableField, SettingsTab, SliderKind, ToolbarButtonKind, ToolbarTheme, UiRect,
};
use crate::{OverlayOptions, OverlayOutcome};
use calloop::{
    LoopHandle, LoopSignal, RegistrationToken,
    timer::{TimeoutAction, Timer},
};
use smithay_client_toolkit::{
    compositor::CompositorState,
    output::OutputState,
    registry::RegistryState,
    seat::{
        SeatState,
        pointer::{CursorIcon, ThemedPointer},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerShell, LayerSurface},
    },
    shm::{
        Shm,
        slot::{Buffer, SlotPool},
    },
};
use std::time::{Duration, Instant};
use tiny_skia::{Pixmap, PixmapRef};
use tracing::{debug, warn};
use wayland_client::{
    Connection, Proxy, QueueHandle,
    backend::ObjectId,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat},
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        wp_fractional_scale_v1::WpFractionalScaleV1,
    },
    keyboard_shortcuts_inhibit::zv1::client::{
        zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1,
        zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1,
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};
use wayloop_capture::{CapturedFrame, CapturedOutput};
use wayloop_core::{CaptureMode, Messages, MotionScheme, ThemePreset, get_messages, resolve_theme};

/// Delay before displaying the hover tooltip pill over a capsule button.
pub(super) const TOOLTIP_DELAY: Duration = Duration::from_millis(650);

/// Hard upper bound for the toolbar slide-out closing animation before forcing exit.
pub(super) const CLOSE_ANIM_MAX_DURATION: Duration = Duration::from_millis(180);

/// Accumulated smooth-scroll delta required to step one action/mode.
pub(super) const SCROLL_THRESHOLD: f64 = 10.0;

/// Pointer wrapper supporting themed cursor icons with graceful plain fallback.
pub(super) enum PointerHandle {
    Themed(ThemedPointer),
    Plain(wl_pointer::WlPointer),
}

impl PointerHandle {
    pub(super) fn set_cursor(&self, conn: &Connection, icon: CursorIcon) {
        if let Self::Themed(themed) = self
            && let Err(err) = themed.set_cursor(conn, icon)
        {
            debug!(error = %err, "Failed to update overlay cursor icon");
        }
    }

    pub(super) fn release(self) {
        match self {
            Self::Themed(themed) => themed.pointer().release(),
            Self::Plain(ptr) => ptr.release(),
        }
    }
}

/// Default initial slot pool size (bytes) prior to the first layer-shell configure event.
const INITIAL_POOL_BYTES: usize = 256 * 256 * 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SmartRectCacheKey {
    pub(super) points_len: usize,
    pub(super) first_bits: Option<(u64, u64)>,
    pub(super) last_bits: Option<(u64, u64)>,
    pub(super) buf_w: u32,
    pub(super) buf_h: u32,
    pub(super) min_selection_px: u32,
    pub(super) lasso_padding: u32,
}

type SmartRectCache = (SmartRectCacheKey, Option<wayloop_core::CropRect>);

type ToolbarLayoutCacheEntry<K, V> = (K, u32, u32, bool, u64, V);

/// Reusable single-slot toolbar layout cache keyed by surface, viewport size, popover state, and generation.
#[derive(Debug)]
pub(super) struct CachedToolbarLayout<K, V = crate::toolbar::ToolbarLayout> {
    entry: std::cell::RefCell<Option<ToolbarLayoutCacheEntry<K, V>>>,
}

impl<K, V> Default for CachedToolbarLayout<K, V> {
    fn default() -> Self {
        Self {
            entry: std::cell::RefCell::new(None),
        }
    }
}

impl<K: PartialEq + Clone, V: Clone> CachedToolbarLayout<K, V> {
    pub(super) fn get_or_compute<F>(
        &self,
        key: &K,
        w: u32,
        h: u32,
        popover_visible: bool,
        generation: u64,
        compute: F,
    ) -> V
    where
        F: FnOnce() -> V,
    {
        if let Some((cached_key, cw, ch, cpop, cgen, cached_val)) = self.entry.borrow().as_ref()
            && cached_key == key
            && *cw == w
            && *ch == h
            && *cpop == popover_visible
            && *cgen == generation
        {
            return cached_val.clone();
        }
        let val = compute();
        *self.entry.borrow_mut() =
            Some((key.clone(), w, h, popover_visible, generation, val.clone()));
        val
    }
}

/// Per-output layer-shell surface and cached CPU rendering state.
pub(super) struct OverlaySurface {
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
    /// Cached smart selection result keyed on gesture origin/tail, buffer size, and selection settings.
    cached_smart_rect: Option<SmartRectCache>,
}

pub(super) fn clean_bg_ref<'a>(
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

/// Evaluation state of the overlay inactivity watchdog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WatchdogStatus {
    /// Watchdog disabled because `idle_timeout_secs == 0`.
    Disabled,
    /// Watchdog active with the returned duration remaining.
    Remaining(Duration),
    /// Watchdog expired and the overlay should close.
    Expired,
}

/// Evaluates whether the inactivity watchdog is disabled, waiting, or expired.
pub(crate) fn evaluate_watchdog_status(
    idle_timeout_secs: u64,
    last_activity: Instant,
) -> WatchdogStatus {
    if idle_timeout_secs == 0 {
        return WatchdogStatus::Disabled;
    }
    let limit = Duration::from_secs(idle_timeout_secs);
    match limit.checked_sub(last_activity.elapsed()) {
        Some(remaining) => WatchdogStatus::Remaining(remaining),
        None => WatchdogStatus::Expired,
    }
}

/// Restores saved `(accent, preset)` backup when cancelling inline `AccentHex` editing.
pub(crate) fn restore_accent_backup(
    backup: &mut Option<(String, ThemePreset)>,
    accent: &mut String,
    preset: &mut ThemePreset,
) -> bool {
    if let Some((prev_accent, prev_preset)) = backup.take() {
        *accent = prev_accent;
        *preset = prev_preset;
        true
    } else {
        false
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
    watchdog_timer_token: Option<RegistrationToken>,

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
    accent_edit_backup: Option<(String, ThemePreset)>,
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
    layout_generation: u64,
    cached_toolbar_layout: CachedToolbarLayout<ObjectId>,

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
            watchdog_timer_token: None,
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
            accent_edit_backup: None,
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
            layout_generation: 0,
            cached_toolbar_layout: CachedToolbarLayout::default(),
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
    pub(super) fn ensure_shortcuts_inhibitors(&mut self) {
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
    pub(super) fn create_surface_for_output(
        &mut self,
        output: &wl_output::WlOutput,
    ) -> OverlayResult<()> {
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
            cached_smart_rect: None,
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

    /// Checks the inactivity watchdog status.
    pub(crate) fn check_idle_timeout(&self) -> WatchdogStatus {
        evaluate_watchdog_status(self.options.idle_timeout_secs, self.last_activity)
    }

    /// Cancels or re-arms the inactivity watchdog timer to match `options.idle_timeout_secs`.
    pub(crate) fn sync_watchdog_timer(&mut self) {
        if let Some(token) = self.watchdog_timer_token.take() {
            self.loop_handle.remove(token);
        }
        let idle_timeout_secs = self.options.idle_timeout_secs;
        if idle_timeout_secs == 0 {
            return;
        }
        let idle_msg = self.messages.overlay_idle_timeout;
        let timer = Timer::from_duration(Duration::from_secs(idle_timeout_secs));
        match self
            .loop_handle
            .insert_source(timer, move |_dl, _meta, st| match st.check_idle_timeout() {
                WatchdogStatus::Disabled => TimeoutAction::Drop,
                WatchdogStatus::Remaining(remaining) => TimeoutAction::ToDuration(remaining),
                WatchdogStatus::Expired => {
                    tracing::warn!("{}", idle_msg);
                    st.cancel_and_exit();
                    TimeoutAction::Drop
                }
            }) {
            Ok(token) => self.watchdog_timer_token = Some(token),
            Err(err) => warn!(error = %err, "Failed to insert overlay watchdog timer"),
        }
    }

    /// Cancels any pending one-shot tooltip or closing-timeout timer.
    pub(super) fn cancel_ui_timer(&mut self) {
        if let Some(token) = self.ui_timer_token.take() {
            self.loop_handle.remove(token);
        }
    }

    /// Arms a single one-shot timer (zero periodic idle wakeups when nothing is hovered/closing).
    pub(super) fn schedule_ui_timer(&mut self, delay: Duration) {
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

    pub(super) fn toolbar_surface_id(&self) -> Option<ObjectId> {
        self.active_surface_id
            .clone()
            .or_else(|| self.surfaces.first().map(|s| s.layer.wl_surface().id()))
    }

    pub(super) fn mark_surface_dirty(&mut self, surf_id: &ObjectId) {
        if let Some(surface) = self
            .surfaces
            .iter_mut()
            .find(|s| s.layer.wl_surface().id() == *surf_id)
        {
            surface.dirty = true;
        }
    }

    pub(super) fn bump_layout_generation(&mut self) {
        self.layout_generation = self.layout_generation.wrapping_add(1);
    }

    pub(super) fn mark_toolbar_surface_dirty(&mut self) {
        self.bump_layout_generation();
        if let Some(id) = self.toolbar_surface_id() {
            self.mark_surface_dirty(&id);
        }
    }

    pub(super) fn mark_all_surfaces_dirty(&mut self) {
        self.bump_layout_generation();
        for surface in &mut self.surfaces {
            surface.dirty = true;
        }
    }

    pub(super) fn clear_all_shortcuts_inhibitors(&mut self) {
        for surface in &mut self.surfaces {
            if let Some(inh) = surface.shortcuts_inhibitor.take() {
                inh.destroy();
            }
        }
    }

    /// Marks the surface hosting the current active gesture dirty so modifier toggles repaint immediately.
    pub(super) fn mark_active_gesture_dirty(&mut self) {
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
    pub(super) fn complete_gesture(&mut self, surface_id: &ObjectId, gesture: ActiveGesture) {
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
    pub(super) fn capture_active_full_output(&mut self) {
        let target_id = self
            .active_surface_id
            .clone()
            .or_else(|| self.surfaces.first().map(|s| s.layer.wl_surface().id()));
        if let Some(id) = target_id {
            let gesture = ActiveGesture::start(CaptureMode::Full, (0.0, 0.0));
            self.complete_gesture(&id, gesture);
        }
    }
}

mod input;
mod render_loop;
mod settings;
mod wayland;

#[cfg(test)]
#[path = "state_test.rs"]
mod tests;
