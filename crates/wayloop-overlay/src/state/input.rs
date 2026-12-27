//! Keyboard and pointer event handlers for the interactive capture overlay.

use super::{OverlayState, SCROLL_THRESHOLD, TOOLTIP_DELAY};
use crate::selection::ActiveGesture;
use crate::toolbar::{
    EditableField, ToolbarButtonKind, WheelTarget, cycle_action, cycle_mode, resolve_wheel_target,
};
use smithay_client_toolkit::seat::keyboard::{
    KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers,
};
use smithay_client_toolkit::seat::pointer::{
    BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, CursorIcon, PointerEvent, PointerEventKind, PointerHandler,
};
use smithay_client_toolkit::shell::WaylandSurface;
use std::time::Instant;
use tracing::trace;
use wayland_client::{
    Connection, Proxy, QueueHandle,
    protocol::{wl_keyboard, wl_pointer, wl_surface},
};
use wayloop_core::{CaptureMode, ThemePreset, WheelMode, parse_hex_color};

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
                    if field == EditableField::AccentHex {
                        super::restore_accent_backup(
                            &mut self.accent_edit_backup,
                            &mut self.options.base_config.theme.accent,
                            &mut self.options.base_config.theme.preset,
                        );
                    } else {
                        self.accent_edit_backup = None;
                    }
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
                                        if self.settings_saved_flash {
                                            self.settings_saved_flash = false;
                                            self.bump_layout_generation();
                                        }
                                        self.mark_surface_dirty(&surf_id);
                                    }
                                    ToolbarButtonKind::Action(a) => {
                                        self.options.action = a;
                                        if self.settings_saved_flash {
                                            self.settings_saved_flash = false;
                                            self.bump_layout_generation();
                                        }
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
                        if let Some(surface) = self
                            .surfaces
                            .iter_mut()
                            .find(|s| s.layer.wl_surface().id() == surf_id)
                        {
                            surface.cached_smart_rect = None;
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
