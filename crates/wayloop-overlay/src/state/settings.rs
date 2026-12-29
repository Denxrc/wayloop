//! Settings popover editing, theme/language refresh, and daemon config reload notification.

use super::{OverlayState, OverlaySurface};
use crate::render::SelectionStyle;
use crate::text::TextRenderer;
use crate::toolbar::{
    ALL_CAPTURE_ACTIONS, ALL_CAPTURE_MODES, EditableField, FILENAME_PRESETS, FONT_PRESETS,
    SAVE_DIR_PRESETS, SettingsAction, SettingsSnapshot, SliderKind, ToolbarLayout, ToolbarTheme,
    UiRect, compute_toolbar_layout, cycle_action, cycle_mode, ensure_engine_host_allowed,
    next_toolbar_position, toggle_action_in_list, toggle_mode_in_list,
};
use smithay_client_toolkit::shell::WaylandSurface;
use std::time::Duration;
use tracing::{debug, warn};
use wayland_client::Proxy;
use wayloop_core::{
    Config, IpcMessage, LanguagePreference, ThemePreset, default_socket_path, get_messages,
    ipc::send_ipc_request_sync, parse_hex_color, resolve_theme,
};

impl OverlayState {
    pub(super) fn settings_snapshot(&self) -> SettingsSnapshot<'_> {
        SettingsSnapshot {
            config: &self.options.base_config,
            active_tab: self.settings_tab,
            termonet_loaded: self.termonet_loaded,
            focused_field: self.focused_field,
            edit_buffer: &self.edit_buffer,
            saved_flash: self.settings_saved_flash,
        }
    }

    pub(super) fn refresh_theme(&mut self) {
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

    pub(super) fn refresh_language(&mut self) {
        let lang = self.options.base_config.general.resolved_language();
        self.options.language = lang;
        self.messages = get_messages(lang);
        self.mark_all_surfaces_dirty();
    }

    pub(super) fn sync_runtime_from_config(&mut self) {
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
        self.sync_watchdog_timer();
        self.refresh_theme();
        self.refresh_language();
    }

    pub(super) fn begin_field_edit(&mut self, field: EditableField) {
        let current = match field {
            EditableField::AccentHex => {
                self.accent_edit_backup = Some((
                    self.options.base_config.theme.accent.clone(),
                    self.options.base_config.theme.preset,
                ));
                self.options.base_config.theme.accent.clone()
            }
            EditableField::ColorsFile => {
                self.accent_edit_backup = None;
                self.options.base_config.theme.colors_file.clone()
            }
            EditableField::FontFamily => {
                self.accent_edit_backup = None;
                self.options.base_config.theme.font_family.clone()
            }
            EditableField::SaveDir => {
                self.accent_edit_backup = None;
                self.options.base_config.storage.save_dir.clone()
            }
            EditableField::FilenameFormat => {
                self.accent_edit_backup = None;
                self.options.base_config.storage.filename_format.clone()
            }
        };
        self.focused_field = Some(field);
        self.edit_buffer = current;
        self.mark_toolbar_surface_dirty();
    }

    pub(super) fn commit_focused_field(&mut self) {
        let Some(field) = self.focused_field.take() else {
            return;
        };
        let _ = self.accent_edit_backup.take();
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

    pub(super) fn compute_layout_for_surface(&self, surface: &OverlaySurface) -> ToolbarLayout {
        let surf_id = surface.layer.wl_surface().id();
        let w = surface.logical_width.max(1);
        let h = surface.logical_height.max(1);
        self.cached_toolbar_layout.get_or_compute(
            &surf_id,
            w,
            h,
            self.settings_open,
            self.layout_generation,
            || {
                compute_toolbar_layout(
                    &self.options.toolbar,
                    (w, h),
                    self.messages,
                    self.settings_open,
                    self.settings_snapshot(),
                    &self.text_renderer,
                )
            },
        )
    }

    pub(super) fn apply_slider_drag(&mut self, kind: SliderKind, track: UiRect, pointer_x: f64) {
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
                self.sync_watchdog_timer();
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

    pub(super) fn apply_settings_action(&mut self, action: SettingsAction) {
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
            SettingsAction::ToggleOcrFixHomoglyphs => {
                self.options.base_config.ocr.fix_homoglyphs =
                    !self.options.base_config.ocr.fix_homoglyphs;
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
            SettingsAction::ToggleNotifyOcr => {
                self.options.base_config.notifications.on_ocr =
                    !self.options.base_config.notifications.on_ocr;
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
}

/// Sends a best-effort `ReloadConfig` IPC notification to the running daemon after saving settings.
fn notify_daemon_reload_config(cfg: &Config) {
    let sock_path = default_socket_path();
    let max_bytes = cfg.security.effective_max_ipc_payload_bytes();
    if let Err(err) = send_ipc_request_sync(
        &sock_path,
        &IpcMessage::ReloadConfig,
        max_bytes,
        Duration::from_millis(500),
    ) {
        debug!(
            socket = ?sock_path,
            error = %err,
            "Daemon socket unavailable during live ReloadConfig notify"
        );
    }
}
