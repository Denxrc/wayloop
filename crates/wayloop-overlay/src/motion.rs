//! Pure-Rust Material 3 Expressive spring physics engine (`0%` idle CPU).
//!
//! Drives fluid spatial slides, corner-radius morphs, popover open/close transitions,
//! tooltip fades, and switch thumbs via `wl_surface.frame()` VSync callbacks.

use std::time::Instant;
use wayloop_core::{Config, MotionScheme};

/// Maximum frame delta accepted before clamping (prevents simulation blow-ups after stalls).
const MAX_FRAME_DT: f32 = 0.05;
/// Maximum integration sub-step for numerical stability.
const MAX_SUBSTEP_DT: f32 = 0.006;

/// Single 1D damped harmonic oscillator approximating Material 3 Expressive springs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringValue {
    /// Current animated value.
    pub value: f32,
    /// Current instantaneous velocity.
    pub velocity: f32,
    /// Desired equilibrium target.
    pub target: f32,
}

impl SpringValue {
    /// Creates a spring resting at `initial`.
    pub fn new(initial: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
        }
    }

    /// Snaps the spring instantaneously to `v` with zero velocity.
    pub fn snap(&mut self, v: f32) {
        self.value = v;
        self.velocity = 0.0;
        self.target = v;
    }

    /// Updates the target equilibrium (snapping immediately when `scheme == MotionScheme::Off`).
    pub fn set_target(&mut self, target: f32, scheme: MotionScheme) {
        if scheme == MotionScheme::Off || !target.is_finite() {
            self.snap(target);
        } else {
            self.target = target;
        }
    }

    /// Returns true once both position error and velocity are negligible.
    pub fn is_settled(&self) -> bool {
        (self.value - self.target).abs() < 0.002 && self.velocity.abs() < 0.02
    }

    /// Advances the spring by `dt_secs` using semi-implicit Euler sub-stepping.
    ///
    /// Returns `true` if the spring is still in motion after this step.
    pub fn step(&mut self, dt_secs: f32, stiffness: f32, damping_ratio: f32) -> bool {
        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        let mut remaining = if dt_secs.is_finite() {
            dt_secs.clamp(0.0, MAX_FRAME_DT)
        } else {
            0.0
        };
        if remaining <= 0.0 {
            return true;
        }

        let damping = 2.0 * damping_ratio * stiffness.sqrt();
        while remaining > 0.0 {
            let h = remaining.min(MAX_SUBSTEP_DT);
            let accel = -stiffness * (self.value - self.target) - damping * self.velocity;
            self.velocity += accel * h;
            self.value += self.velocity * h;
            remaining -= h;
        }

        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }
}

/// Spatial spring parameters `(stiffness, damping_ratio)` for the active profile.
fn spatial_params(scheme: MotionScheme) -> (f32, f32) {
    match scheme {
        MotionScheme::Expressive => (460.0, 0.72),
        MotionScheme::Standard => (600.0, 0.92),
        MotionScheme::Off => (1000.0, 1.0),
    }
}

/// Effects (opacity/color) spring parameters `(stiffness, damping_ratio)` for the active profile.
fn effects_params(scheme: MotionScheme) -> (f32, f32) {
    match scheme {
        MotionScheme::Expressive => (420.0, 0.92),
        MotionScheme::Standard => (520.0, 0.96),
        MotionScheme::Off => (1000.0, 1.0),
    }
}

/// Fast critically damped spring parameters for sliding the toolbar/popover off-screen.
fn dismiss_params(scheme: MotionScheme) -> (f32, f32) {
    match scheme {
        MotionScheme::Expressive | MotionScheme::Standard => (1600.0, 1.0),
        MotionScheme::Off => (1000.0, 1.0),
    }
}

/// Fixed index identifying each animated boolean M3 Expressive switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum SwitchId {
    /// `general.show_toolbar`
    ShowToolbar = 0,
    /// `toolbar.show_labels`
    ShowLabels = 1,
    /// `security.inhibit_shortcuts`
    InhibitShortcuts = 2,
    /// `security.offline_only`
    OfflineOnly = 3,
    /// `notifications.on_save`
    NotifySave = 4,
    /// `notifications.on_copy`
    NotifyCopy = 5,
    /// `notifications.on_error`
    NotifyError = 6,
    /// `clipboard.enabled`
    ClipEnabled = 7,
    /// `clipboard.persist`
    ClipPersist = 8,
    /// `clipboard.ignore_passwords`
    ClipIgnorePasswords = 9,
    /// `ocr.fix_homoglyphs`
    OcrFixHomoglyphs = 10,
    /// `notifications.on_ocr`
    NotifyOcr = 11,
}

impl SwitchId {
    /// Total number of switches tracked in `UiMotionState`.
    pub const COUNT: usize = 12;
}

/// Complete spring animation state for the floating toolbar, companion pill, and settings sheet.
#[derive(Debug, Clone)]
pub struct UiMotionState {
    /// Entrance progress for the floating toolbar (`0.0` off-screen → `1.0` resting).
    pub capsule_enter: SpringValue,
    /// Sliding active mode pill X coordinate (logical px).
    pub mode_pill_x: SpringValue,
    /// Sliding active mode pill width (logical px).
    pub mode_pill_w: SpringValue,
    mode_pill_init: bool,
    /// Sliding active action pill X coordinate (logical px).
    pub action_pill_x: SpringValue,
    /// Sliding active action pill width (logical px).
    pub action_pill_w: SpringValue,
    action_pill_init: bool,
    /// Settings FAB corner-radius morph (`0.0` circle ↔ `1.0` squircle).
    pub settings_fab_morph: SpringValue,
    /// Settings popover open progress (`0.0` closed ↔ `1.0` open).
    pub popover_open: SpringValue,
    /// Settings popover animated height (logical px).
    pub popover_height: SpringValue,
    popover_height_init: bool,
    /// Segmented tab bar gliding indicator X coordinate (logical px).
    pub tab_pill_x: SpringValue,
    /// Segmented tab bar gliding indicator width (logical px).
    pub tab_pill_w: SpringValue,
    tab_pill_init: bool,
    /// Tooltip fade-in/out progress (`0.0` hidden ↔ `1.0` visible).
    pub tooltip_alpha: SpringValue,
    /// Animated thumb positions for all 12 boolean M3E switches (`0.0` OFF ↔ `1.0` ON).
    pub switches: [SpringValue; SwitchId::COUNT],
    last_tick: Instant,
    was_active: bool,
}

impl UiMotionState {
    /// Initializes spring state from the loaded configuration.
    pub fn new(cfg: &Config) -> Self {
        let enter = if cfg.theme.motion == MotionScheme::Off {
            SpringValue::new(1.0)
        } else {
            let mut s = SpringValue::new(0.0);
            s.target = 1.0;
            s
        };

        let mut switches = [SpringValue::new(0.0); SwitchId::COUNT];
        for (id, val) in switch_targets(cfg) {
            switches[id as usize] = SpringValue::new(if val { 1.0 } else { 0.0 });
        }

        Self {
            capsule_enter: enter,
            mode_pill_x: SpringValue::new(0.0),
            mode_pill_w: SpringValue::new(0.0),
            mode_pill_init: false,
            action_pill_x: SpringValue::new(0.0),
            action_pill_w: SpringValue::new(0.0),
            action_pill_init: false,
            settings_fab_morph: SpringValue::new(0.0),
            popover_open: SpringValue::new(0.0),
            popover_height: SpringValue::new(0.0),
            popover_height_init: false,
            tab_pill_x: SpringValue::new(0.0),
            tab_pill_w: SpringValue::new(0.0),
            tab_pill_init: false,
            tooltip_alpha: SpringValue::new(0.0),
            switches,
            last_tick: Instant::now(),
            was_active: false,
        }
    }

    /// Creates a settled motion snapshot useful for headless layout/render tests.
    pub fn settled_for_test(cfg: &Config, popover_open: bool) -> Self {
        let mut s = Self::new(cfg);
        s.capsule_enter.snap(1.0);
        if popover_open {
            s.popover_open.snap(1.0);
            s.settings_fab_morph.snap(1.0);
        }
        s
    }

    /// Syncs target values for all 12 boolean switches.
    pub fn sync_switches(&mut self, cfg: &Config, scheme: MotionScheme) {
        for (id, enabled) in switch_targets(cfg) {
            self.switches[id as usize].set_target(if enabled { 1.0 } else { 0.0 }, scheme);
        }
    }

    /// Updates capsule visibility target (`1.0` resting ↔ `0.0` slid off-screen).
    pub fn set_capsule_visible(&mut self, visible: bool, scheme: MotionScheme) {
        self.capsule_enter
            .set_target(if visible { 1.0 } else { 0.0 }, scheme);
    }

    /// Returns whether the floating capsule should still be drawn (visible or sliding off-screen).
    pub fn is_capsule_visible(&self) -> bool {
        self.capsule_enter.value > 0.005 || self.capsule_enter.target > 0.5
    }

    /// Returns whether both the floating capsule and settings popover have finished dismissing.
    pub fn is_capsule_dismissed(&self) -> bool {
        self.capsule_enter.target <= 0.0
            && self.capsule_enter.value <= 0.025
            && !self.is_popover_visible()
    }

    /// Updates popover open/close and companion FAB morph targets.
    pub fn set_popover_open(&mut self, open: bool, scheme: MotionScheme) {
        let t = if open { 1.0 } else { 0.0 };
        self.popover_open.set_target(t, scheme);
        self.settings_fab_morph.set_target(t, scheme);
    }

    /// Updates tooltip visibility fade target.
    pub fn set_tooltip_visible(&mut self, visible: bool, scheme: MotionScheme) {
        self.tooltip_alpha
            .set_target(if visible { 1.0 } else { 0.0 }, scheme);
    }

    /// Updates sliding pill and panel height targets, snapping cleanly on first layout.
    pub fn sync_layout_targets(
        &mut self,
        mode_rect: Option<(f32, f32)>,
        action_rect: Option<(f32, f32)>,
        tab_rect: Option<(f32, f32)>,
        panel_h: Option<f32>,
        scheme: MotionScheme,
    ) {
        if let Some((x, w)) = mode_rect {
            if !self.mode_pill_init {
                self.mode_pill_x.snap(x);
                self.mode_pill_w.snap(w);
                self.mode_pill_init = true;
            } else {
                self.mode_pill_x.set_target(x, scheme);
                self.mode_pill_w.set_target(w, scheme);
            }
        }
        if let Some((x, w)) = action_rect {
            if !self.action_pill_init {
                self.action_pill_x.snap(x);
                self.action_pill_w.snap(w);
                self.action_pill_init = true;
            } else {
                self.action_pill_x.set_target(x, scheme);
                self.action_pill_w.set_target(w, scheme);
            }
        }
        if let Some((x, w)) = tab_rect {
            if !self.tab_pill_init {
                self.tab_pill_x.snap(x);
                self.tab_pill_w.snap(w);
                self.tab_pill_init = true;
            } else {
                self.tab_pill_x.set_target(x, scheme);
                self.tab_pill_w.set_target(w, scheme);
            }
        }
        if let Some(h) = panel_h {
            if !self.popover_height_init {
                self.popover_height.snap(h);
                self.popover_height_init = true;
            } else {
                self.popover_height.set_target(h, scheme);
            }
        }
    }

    /// Returns whether the settings popover should still be drawn (open or animating shut).
    pub fn is_popover_visible(&self) -> bool {
        self.popover_open.value > 0.02 || self.popover_open.target > 0.5
    }

    /// Advances every spring toward its target; returns `true` while any animation is active.
    pub fn step_all(&mut self, now: Instant, scheme: MotionScheme) -> bool {
        let raw_dt = now
            .saturating_duration_since(self.last_tick)
            .as_secs_f32()
            .clamp(0.0, MAX_FRAME_DT);
        // After sitting idle, avoid jumping Frame 1 by MAX_FRAME_DT (causes hover/tooltip stutter).
        let dt = if self.was_active {
            raw_dt
        } else {
            raw_dt.min(1.0 / 120.0)
        };
        self.last_tick = now;

        if scheme == MotionScheme::Off {
            self.capsule_enter.snap(self.capsule_enter.target);
            self.mode_pill_x.snap(self.mode_pill_x.target);
            self.mode_pill_w.snap(self.mode_pill_w.target);
            self.action_pill_x.snap(self.action_pill_x.target);
            self.action_pill_w.snap(self.action_pill_w.target);
            self.settings_fab_morph.snap(self.settings_fab_morph.target);
            self.popover_open.snap(self.popover_open.target);
            self.popover_height.snap(self.popover_height.target);
            self.tab_pill_x.snap(self.tab_pill_x.target);
            self.tab_pill_w.snap(self.tab_pill_w.target);
            self.tooltip_alpha.snap(self.tooltip_alpha.target);
            for sw in &mut self.switches {
                sw.snap(sw.target);
            }
            self.was_active = false;
            return false;
        }

        let (sk, sd) = spatial_params(scheme);
        let (ek, ed) = effects_params(scheme);
        let (dk, dd) = dismiss_params(scheme);

        let mut active = false;
        if self.capsule_enter.target <= 0.0 {
            let still = self.capsule_enter.step(dt, dk, dd);
            if self.capsule_enter.value <= 0.005 {
                self.capsule_enter.snap(0.0);
            } else {
                active |= still;
            }
        } else {
            active |= self.capsule_enter.step(dt, sk, sd);
        }
        active |= self.mode_pill_x.step(dt, sk, sd);
        active |= self.mode_pill_w.step(dt, sk, sd);
        active |= self.action_pill_x.step(dt, sk, sd);
        active |= self.action_pill_w.step(dt, sk, sd);
        active |= self.settings_fab_morph.step(dt, sk, sd);
        if self.popover_open.target <= 0.0 {
            active |= self.popover_open.step(dt, dk, dd);
        } else {
            active |= self.popover_open.step(dt, sk, sd);
        }
        active |= self.popover_height.step(dt, sk, sd);
        active |= self.tab_pill_x.step(dt, sk, sd);
        active |= self.tab_pill_w.step(dt, sk, sd);
        active |= self.tooltip_alpha.step(dt, ek, ed);
        for sw in &mut self.switches {
            active |= sw.step(dt, sk, sd);
        }
        self.was_active = active;
        active
    }
}

fn switch_targets(cfg: &Config) -> [(SwitchId, bool); SwitchId::COUNT] {
    [
        (SwitchId::ShowToolbar, cfg.general.show_toolbar),
        (SwitchId::ShowLabels, cfg.toolbar.show_labels),
        (SwitchId::InhibitShortcuts, cfg.security.inhibit_shortcuts),
        (SwitchId::OfflineOnly, cfg.security.offline_only),
        (SwitchId::NotifySave, cfg.notifications.on_save),
        (SwitchId::NotifyCopy, cfg.notifications.on_copy),
        (SwitchId::NotifyError, cfg.notifications.on_error),
        (SwitchId::ClipEnabled, cfg.clipboard.enabled),
        (SwitchId::ClipPersist, cfg.clipboard.persist),
        (
            SwitchId::ClipIgnorePasswords,
            cfg.clipboard.ignore_passwords,
        ),
        (SwitchId::OcrFixHomoglyphs, cfg.ocr.fix_homoglyphs),
        (SwitchId::NotifyOcr, cfg.notifications.on_ocr),
    ]
}

#[cfg(test)]
#[path = "motion_test.rs"]
mod tests;
