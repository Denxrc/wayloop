//! Wayland protocol handler and SCTK delegate implementations for `OverlayState`.

use super::render_loop::render_surface;
use super::{OverlayState, PointerHandle};
use crate::toolbar::SettingsSnapshot;
use smithay_client_toolkit::{
    compositor::CompositorHandler,
    delegate_compositor, delegate_keyboard, delegate_layer, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{Capability, SeatHandler, SeatState, pointer::ThemeSpec},
    shell::{
        WaylandSurface,
        wlr_layer::{LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
    },
    shm::{Shm, ShmHandler},
};
use tracing::{debug, warn};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle,
    backend::ObjectId,
    protocol::{wl_output, wl_seat, wl_surface},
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

        if let Some(idx) = self
            .surfaces
            .iter()
            .position(|s| s.layer.wl_surface() == surface)
        {
            self.surfaces[idx].frame_pending = false;
            let surf_id = self.surfaces[idx].layer.wl_surface().id();
            let snapshot = SettingsSnapshot {
                config: &self.options.base_config,
                active_tab: self.settings_tab,
                termonet_loaded: self.termonet_loaded,
                focused_field: self.focused_field,
                edit_buffer: &self.edit_buffer,
                saved_flash: self.settings_saved_flash,
            };
            let toolbar_layout = self.compute_toolbar_layout_for_frame(
                &self.surfaces[idx],
                &surf_id,
                toolbar_surf_id.as_ref(),
                capsule_target_visible,
                popover_visible,
                snapshot,
            );
            let mut still_animating = false;
            if let Some(ref layout) = toolbar_layout {
                still_animating = self.sync_motion_and_step(layout, mode, action, true);
                let s = &mut self.surfaces[idx];
                if still_animating
                    || (self.closing
                        && self.motion.is_capsule_dismissed()
                        && !self.closing_final_frame_sent)
                {
                    s.dirty = true;
                }
            }
            let s = &mut self.surfaces[idx];
            let gesture = self
                .active_gesture
                .as_ref()
                .filter(|(id, _)| *id == surf_id)
                .map(|(_, g)| g);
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
        let Some(idx) = self.surfaces.iter().position(|s| &s.layer == layer) else {
            return;
        };

        let (fallback_w, fallback_h) = (
            self.surfaces[idx].dimmed_bg.width(),
            self.surfaces[idx].dimmed_bg.height(),
        );
        let surface = &mut self.surfaces[idx];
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
        let active_id = self.active_gesture.as_ref().map(|(id, _)| id);
        let toolbar_layout = (active_id.is_none())
            .then(|| {
                self.compute_toolbar_layout_for_frame(
                    &self.surfaces[idx],
                    &surf_id,
                    toolbar_surf_id.as_ref(),
                    show_toolbar,
                    settings_open || self.motion.is_popover_visible(),
                    SettingsSnapshot {
                        config: &self.options.base_config,
                        active_tab: self.settings_tab,
                        termonet_loaded: self.termonet_loaded,
                        focused_field: self.focused_field,
                        edit_buffer: &self.edit_buffer,
                        saved_flash: self.settings_saved_flash,
                    },
                )
            })
            .flatten();
        if let Some(ref layout) = toolbar_layout {
            self.sync_motion_and_step(layout, mode, action, false);
        }
        let active_slider_kind = self.active_slider.map(|(k, _)| k);
        let surface = &mut self.surfaces[idx];
        let gesture = self
            .active_gesture
            .as_ref()
            .filter(|(id, _)| *id == surf_id)
            .map(|(_, g)| g);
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
