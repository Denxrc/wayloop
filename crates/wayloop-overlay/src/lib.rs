//! Multi-monitor CPU `zwlr-layer-shell-v1` overlay subsystem for Wayloop.
//!
//! Renders pre-captured screenshots on all outputs using `smithay-client-toolkit`,
//! `calloop`, and `tiny-skia` without GPU initialization or `unsafe` code.

#![forbid(unsafe_code)]

pub mod clip_ui;
pub mod error;
pub mod motion;
pub mod render;
pub mod selection;
pub mod smart;
mod state;
pub mod text;
pub mod toolbar;

pub use clip_ui::{ClipPickerOptions, run_clip_picker};
pub use error::{OverlayError, OverlayResult};

use calloop::{
    EventLoop,
    signals::{Signal, Signals},
    timer::{TimeoutAction, Timer},
};
use calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::{
    compositor::CompositorState, output::OutputState, registry::RegistryState, seat::SeatState,
    shell::wlr_layer::LayerShell, shm::Shm,
};
use state::OverlayState;
use std::time::Duration;
use tracing::debug;
use wayland_client::{Connection, globals::registry_queue_init};
use wayland_protocols::wp::{
    fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    keyboard_shortcuts_inhibit::zv1::client::zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1,
    viewporter::client::wp_viewporter::WpViewporter,
};
use wayloop_capture::{CapturedFrame, CapturedOutput};
use wayloop_core::{
    CaptureAction, CaptureMode, Config, ResolvedLanguage, ThemeConfig, ToolbarConfig, WheelMode,
    get_messages,
};

/// Launch configuration passed to the short-lived multi-monitor overlay process.
#[derive(Debug, Clone)]
pub struct OverlayOptions {
    /// Initial selection mode (`rect`, `lasso`, `smart`, `cutout`, `ellipse`, `rounded`, `full`).
    pub mode: CaptureMode,
    /// Target action upon completing a selection (`copy`, `save`, `lens`, `ai`).
    pub action: CaptureAction,
    /// Whether the floating capsule toolbar should be visible.
    pub show_toolbar: bool,
    /// Opacity of the dimming scrim drawn over frozen screen frames (`0.0..=1.0`).
    pub dim_opacity: f32,
    /// Inhibit compositor global keyboard shortcuts while the overlay holds focus.
    pub inhibit_shortcuts: bool,
    /// Minimum selection size in logical pixels to filter accidental clicks.
    pub min_selection_px: u32,
    /// Extra padding around lasso/cutout/smart bounding boxes in logical pixels.
    pub lasso_padding: u32,
    /// Selection border stroke width in logical pixels.
    pub stroke_width: f32,
    /// Corner radius for `CaptureMode::Rounded` and smart preview in logical pixels.
    pub corner_radius: u32,
    /// Hex color string (`#RRGGBB` or `#RRGGBBAA`) for selection borders.
    pub accent_color: String,
    /// Resolved interface language for tooltips and settings popover.
    pub language: ResolvedLanguage,
    /// Toolbar layout, visible modes/actions, and compact/labeled mode.
    pub toolbar: ToolbarConfig,
    /// Visual color palette and corner radius for HUD elements.
    pub theme: ThemeConfig,
    /// Primary group cycled by the mouse wheel (RMB+wheel, middle-click, or Shift+wheel cycles the other).
    pub wheel_mode: WheelMode,
    /// Inactivity timeout in seconds before auto-closing the overlay (`0` disables watchdog).
    pub idle_timeout_secs: u64,
    /// Snapshot of full loaded configuration preserved when saving from the `⚙` popover.
    pub base_config: Config,
}

/// Result returned when the overlay event loop terminates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayOutcome {
    /// User pressed `Esc`, right-clicked, compositor closed a surface, or `SIGTERM`/`SIGINT` arrived.
    Cancelled,
    /// User completed a selection gesture and produced a cropped RGBA8 frame in memory.
    Captured {
        /// Target action to execute on the captured crop.
        action: CaptureAction,
        /// Cropped (and optionally alpha-masked) frame in physical pixels.
        frame: CapturedFrame,
    },
}

/// Runs the fullscreen multi-monitor overlay event loop until cancelled.
pub fn run_overlay(
    options: OverlayOptions,
    captured_outputs: Vec<CapturedOutput>,
) -> OverlayResult<OverlayOutcome> {
    let conn = Connection::connect_to_env()
        .map_err(|err| OverlayError::WaylandConnection(err.to_string()))?;

    let (globals, mut event_queue) = registry_queue_init::<OverlayState>(&conn).map_err(|err| {
        OverlayError::WaylandConnection(format!("registry initialization failed: {}", err))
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

    let mut event_loop: EventLoop<OverlayState> =
        EventLoop::try_new().map_err(|err| OverlayError::EventLoop(err.to_string()))?;
    let loop_handle = event_loop.handle();
    let loop_signal = event_loop.get_signal();

    let mut state = OverlayState::new(
        RegistryState::new(&globals),
        OutputState::new(&globals, &qh),
        SeatState::new(&globals, &qh),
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
    );

    // Populate output metadata and advertised wl_shm formats before creating layer surfaces.
    event_queue.roundtrip(&mut state).map_err(|err| {
        OverlayError::EventLoop(format!("initial Wayland roundtrip failed: {}", err))
    })?;

    state.create_initial_surfaces()?;

    WaylandSource::new(conn.clone(), event_queue)
        .insert(loop_handle.clone())
        .map_err(|err| {
            OverlayError::EventLoop(format!("failed to register WaylandSource: {}", err))
        })?;

    let signals = Signals::new(&[Signal::SIGTERM, Signal::SIGINT]).map_err(|err| {
        OverlayError::EventLoop(format!("failed to register signal source: {}", err))
    })?;
    loop_handle
        .insert_source(signals, |event, _meta, st| {
            debug!(signal = ?event.signal(), "Overlay received termination signal");
            st.cancel_and_exit();
        })
        .map_err(|err| {
            OverlayError::EventLoop(format!("failed to insert signal source: {}", err))
        })?;

    let idle_timeout_secs = state.options.idle_timeout_secs;
    let idle_msg = get_messages(state.options.language).overlay_idle_timeout;
    if idle_timeout_secs > 0 {
        let watchdog_timer = Timer::from_duration(Duration::from_secs(idle_timeout_secs));
        loop_handle
            .insert_source(watchdog_timer, move |_deadline, _meta, st| {
                match st.check_idle_timeout() {
                    Some(remaining) => TimeoutAction::ToDuration(remaining),
                    None => {
                        tracing::warn!("{}", idle_msg);
                        st.cancel_and_exit();
                        TimeoutAction::Drop
                    }
                }
            })
            .map_err(|err| {
                OverlayError::EventLoop(format!("failed to insert watchdog timer: {}", err))
            })?;
    }

    let tooltip_timer = Timer::from_duration(Duration::from_millis(40));
    loop_handle
        .insert_source(tooltip_timer, |_deadline, _meta, st| {
            st.update_tooltip_timer();
            TimeoutAction::ToDuration(Duration::from_millis(40))
        })
        .map_err(|err| {
            OverlayError::EventLoop(format!("failed to insert tooltip timer: {}", err))
        })?;

    let _ = conn.flush();

    event_loop
        .run(None, &mut state, |st| {
            st.flush_pending_redraws();
        })
        .map_err(|err| OverlayError::EventLoop(format!("event loop dispatch error: {}", err)))?;

    Ok(state.outcome.unwrap_or(OverlayOutcome::Cancelled))
}
