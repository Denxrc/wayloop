//! Multi-monitor surface rendering loop, background dimming rebake, and partial SHM blitting.

use super::{OverlayState, OverlaySurface, SmartRectCacheKey, clean_bg_ref};
use crate::error::{OverlayError, OverlayResult};
use crate::motion::UiMotionState;
use crate::render::{
    SelectionStyle, ShmTargetFormat, bake_dimmed_pixmap, bake_solid_dimmed_pixmap,
    blit_pixmap_rect_to_shm, blit_pixmap_to_shm, compose_selection_frame_mut,
    compute_buffer_dimensions, copy_pixmap_rect_mut,
};
use crate::selection::{ActiveGesture, InputModifiers};
use crate::text::TextRenderer;
use crate::toolbar::{
    SettingsSnapshot, SliderKind, ToolbarButtonKind, ToolbarLayout, ToolbarTheme, UiRect,
    compute_toolbar_layout, draw_settings_panel_mut, draw_toolbar_capsule_mut, draw_tooltip_mut,
};
use smithay_client_toolkit::compositor::FrameCallbackData;
use smithay_client_toolkit::shell::WaylandSurface;
use std::time::Instant;
use tiny_skia::{FilterQuality, Pixmap, PixmapMut, PixmapPaint, PixmapRef, Transform};
use tracing::{trace, warn};
use wayland_client::{Proxy, QueueHandle, backend::ObjectId};
use wayloop_core::{CaptureAction, CaptureMode};

impl OverlayState {
    /// Computes the toolbar layout for a surface when the capsule or popover should be shown,
    /// reusing the cached layout while `(surface_id, logical_w, logical_h, popover_visible, generation)` match.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn compute_toolbar_layout_for_frame(
        &self,
        surface: &OverlaySurface,
        surf_id: &ObjectId,
        toolbar_surf_id: Option<&ObjectId>,
        capsule_visible: bool,
        popover_visible: bool,
        snapshot: SettingsSnapshot<'_>,
    ) -> Option<ToolbarLayout> {
        let should_build = self.options.show_toolbar
            && toolbar_surf_id == Some(surf_id)
            && (capsule_visible || self.motion.is_capsule_visible() || popover_visible);
        if !should_build {
            return None;
        }
        let w = surface.logical_width.max(1);
        let h = surface.logical_height.max(1);
        let layout = self.cached_toolbar_layout.get_or_compute(
            surf_id,
            w,
            h,
            popover_visible,
            self.layout_generation,
            || {
                compute_toolbar_layout(
                    &self.options.toolbar,
                    (w, h),
                    self.messages,
                    popover_visible,
                    snapshot,
                    &self.text_renderer,
                )
            },
        );
        Some(layout)
    }

    /// Synchronizes spring targets from `layout` and optionally advances motion springs.
    /// Returns `true` when at least one spring is still animating.
    pub(super) fn sync_motion_and_step(
        &mut self,
        layout: &ToolbarLayout,
        mode: CaptureMode,
        action: CaptureAction,
        advance: bool,
    ) -> bool {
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
        if advance {
            self.motion.step_all(Instant::now(), scheme)
        } else {
            false
        }
    }

    pub(super) fn rebake_all_dimmed_backgrounds(&mut self) {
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
        let show_labels = self.options.toolbar.show_labels;
        for idx in 0..self.surfaces.len() {
            let surf_id = self.surfaces[idx].layer.wl_surface().id();
            let toolbar_layout = self.compute_toolbar_layout_for_frame(
                &self.surfaces[idx],
                &surf_id,
                toolbar_surf_id.as_ref(),
                capsule_target_visible,
                popover_visible,
                SettingsSnapshot {
                    config: &self.options.base_config,
                    active_tab: self.settings_tab,
                    termonet_loaded: self.termonet_loaded,
                    focused_field: self.focused_field,
                    edit_buffer: &self.edit_buffer,
                    saved_flash: self.settings_saved_flash,
                },
            );

            let mut animating = false;
            if let Some(ref layout) = toolbar_layout {
                let can_step = !self.surfaces[idx].frame_pending;
                animating = self.sync_motion_and_step(layout, mode, action, can_step);
                let surface = &mut self.surfaces[idx];
                if animating && can_step {
                    surface.dirty = true;
                }
                if self.closing
                    && self.motion.is_capsule_dismissed()
                    && !self.closing_final_frame_sent
                {
                    surface.dirty = true;
                }
            }

            let surface = &mut self.surfaces[idx];
            let gesture = self
                .active_gesture
                .as_ref()
                .filter(|(id, _)| *id == surf_id)
                .map(|(_, g)| g);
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
                        } else if animating {
                            // Keep dirty set so the next VSync tick renders the final settled frame.
                            surface.dirty = true;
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
pub(super) fn render_surface(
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
            let cache_key = SmartRectCacheKey {
                points_len: gesture.points.len(),
                first_bits: gesture
                    .points
                    .first()
                    .map(|p| (p.x.to_bits(), p.y.to_bits())),
                last_bits: gesture
                    .points
                    .last()
                    .map(|p| (p.x.to_bits(), p.y.to_bits())),
                buf_w,
                buf_h,
                min_selection_px,
                lasso_padding,
            };
            if let Some((cached_key, cached_rect)) = surface.cached_smart_rect
                && cached_key == cache_key
            {
                cached_rect
            } else {
                let computed = crate::smart::analyze_smart_selection(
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
                });
                surface.cached_smart_rect = Some((cache_key, computed));
                computed
            }
        } else {
            surface.cached_smart_rect = None;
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
        surface.cached_smart_rect = None;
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
        surface.cached_smart_rect = None;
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
    wl_surface.frame(qh, FrameCallbackData(wl_surface.clone()));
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
