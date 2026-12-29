//! Pure geometry layout calculation for the floating toolbar and settings sheet.

use super::types::*;
use crate::motion::SwitchId;
use crate::text::TextRenderer;
use wayloop_core::{
    CaptureAction, CaptureMode, Dimensions, Messages, MotionScheme, ThemePreset, ToolbarConfig,
    compute_toolbar_position,
};

/// Computes the detached floating toolbar, companion FAB pill, and optional 5-tab sheet layout.
pub fn compute_toolbar_layout(
    toolbar: &ToolbarConfig,
    screen_logical: (u32, u32),
    messages: &Messages,
    settings_open: bool,
    settings: SettingsSnapshot<'_>,
    text_renderer: &TextRenderer,
) -> ToolbarLayout {
    let modes = if toolbar.modes.is_empty() {
        vec![CaptureMode::Smart, CaptureMode::Rect, CaptureMode::Lasso]
    } else {
        toolbar.modes.clone()
    };
    let actions = if toolbar.actions.is_empty() {
        vec![
            CaptureAction::Copy,
            CaptureAction::Save,
            CaptureAction::Both,
        ]
    } else {
        toolbar.actions.clone()
    };

    let (base_font_px, ui_scale) = font_metrics_scale(settings.config.theme.font_size);
    let settings_width = (BASE_SETTINGS_WIDTH * ui_scale).round();
    let row_h = (BASE_ROW_H * ui_scale).round();
    let slider_row_h = (BASE_SLIDER_ROW_H * ui_scale).round();

    let button_width = |label: &'static str| -> f32 {
        if toolbar.show_labels && !label.is_empty() {
            let (tw, _) = text_renderer.measure_text(label, base_font_px);
            (ICON_BTN_WIDTH + tw + 12.0).max(ICON_BTN_WIDTH)
        } else {
            ICON_BTN_WIDTH
        }
    };

    let mut main_w = CAPSULE_PAD * 2.0;
    let mut main_items: Vec<(ToolbarButtonKind, &'static str, &'static str, f32)> = Vec::new();
    for (idx, mode) in modes.iter().enumerate() {
        if idx > 0 {
            main_w += BTN_GAP;
        }
        let lbl = mode_label(*mode, messages);
        let w = button_width(lbl);
        main_w += w;
        main_items.push((ToolbarButtonKind::Mode(*mode), lbl, lbl, w));
    }

    main_w += SEP_SPACE;

    for (idx, action) in actions.iter().enumerate() {
        if idx > 0 {
            main_w += BTN_GAP;
        }
        let lbl = action_label_for_engine(
            *action,
            settings.config.providers.google_lens.engine,
            messages,
        );
        let w = button_width(lbl);
        main_w += w;
        main_items.push((ToolbarButtonKind::Action(*action), lbl, lbl, w));
    }

    let companion_w = CAPSULE_PAD * 2.0 + ICON_BTN_WIDTH * 2.0 + BTN_GAP;
    let combined_w = main_w + COMPANION_GAP + companion_w;

    let screen_dims = Dimensions {
        width: screen_logical.0.max(1),
        height: screen_logical.1.max(1),
    };
    let bar_dims = Dimensions {
        width: combined_w.ceil().max(1.0) as u32,
        height: CAPSULE_HEIGHT.ceil().max(1.0) as u32,
    };
    let (cap_x_i, cap_y_i) =
        compute_toolbar_position(&toolbar.position, toolbar.margin, bar_dims, screen_dims);
    let cap_x = cap_x_i as f32;
    let cap_y = cap_y_i as f32;

    let capsule_rect = UiRect {
        x: cap_x,
        y: cap_y,
        w: main_w,
        h: CAPSULE_HEIGHT,
    };
    let companion_rect = UiRect {
        x: cap_x + main_w + COMPANION_GAP,
        y: cap_y,
        w: companion_w,
        h: CAPSULE_HEIGHT,
    };
    let combined_rect = UiRect {
        x: cap_x,
        y: cap_y,
        w: combined_w,
        h: CAPSULE_HEIGHT,
    };
    let is_bottom_anchored = cap_y + CAPSULE_HEIGHT * 0.5 > screen_logical.1 as f32 * 0.5;

    let mut buttons = Vec::with_capacity(main_items.len() + 2);
    let mut separators_x = Vec::with_capacity(1);
    let mut cursor_x = cap_x + CAPSULE_PAD;
    let btn_y = cap_y + CAPSULE_PAD;
    let mut in_actions = false;

    for (kind, tooltip, short_label, w) in main_items {
        let is_action = matches!(kind, ToolbarButtonKind::Action(_));
        if is_action && !in_actions {
            separators_x.push(cursor_x + SEP_SPACE * 0.5);
            cursor_x += SEP_SPACE;
            in_actions = true;
        } else if !buttons.is_empty() {
            cursor_x += BTN_GAP;
        }
        buttons.push(ToolbarButton {
            kind,
            rect: UiRect {
                x: cursor_x,
                y: btn_y,
                w,
                h: BTN_HEIGHT,
            },
            tooltip,
            short_label,
        });
        cursor_x += w;
    }

    // Companion FAB pill buttons: Settings & Close.
    let comp_x = companion_rect.x + CAPSULE_PAD;
    buttons.push(ToolbarButton {
        kind: ToolbarButtonKind::Settings,
        rect: UiRect {
            x: comp_x,
            y: btn_y,
            w: ICON_BTN_WIDTH,
            h: BTN_HEIGHT,
        },
        tooltip: messages.tooltip_settings,
        short_label: "",
    });
    buttons.push(ToolbarButton {
        kind: ToolbarButtonKind::Close,
        rect: UiRect {
            x: comp_x + ICON_BTN_WIDTH + BTN_GAP,
            y: btn_y,
            w: ICON_BTN_WIDTH,
            h: BTN_HEIGHT,
        },
        tooltip: messages.tooltip_close,
        short_label: "",
    });

    let mut settings_panel_rect = None;
    let mut settings_backdrops = Vec::new();
    let mut settings_decorations = Vec::new();
    let mut settings_controls = Vec::new();

    if settings_open {
        let max_x = (screen_logical.0 as f32 - settings_width - 8.0).max(8.0);
        let px = (combined_rect.x + combined_rect.w - settings_width).clamp(8.0, max_x);
        let inner_x = px + SETTINGS_PAD;
        let inner_w = settings_width - SETTINGS_PAD * 2.0;

        // Build in panel-local Y coordinates first so exact panel_h has zero overlap.
        let mut cy = SETTINGS_PAD;

        let tab_bar_h = (32.0 * ui_scale).round();
        settings_backdrops.push((
            UiRect {
                x: inner_x,
                y: cy,
                w: inner_w,
                h: tab_bar_h,
            },
            tab_bar_h * 0.5,
        ));
        let tab_w = (inner_w - 6.0) / SettingsTab::ALL.len() as f32;
        for (idx, tab) in SettingsTab::ALL.iter().enumerate() {
            settings_controls.push(SettingsControl {
                action: SettingsAction::SelectTab(*tab),
                rect: UiRect {
                    x: inner_x + 3.0 + idx as f32 * tab_w,
                    y: cy + 3.0,
                    w: tab_w,
                    h: tab_bar_h - 6.0,
                },
                slider_track: None,
                visual: ControlVisual::Tab,
                label: tab.label(messages),
                value_text: String::new(),
                active: settings.active_tab == *tab,
                focused: false,
            });
        }
        cy += tab_bar_h + 10.0;

        let mut builder = TabBuilder {
            inner_x,
            inner_w,
            cy,
            base_font_px,
            row_h,
            slider_row_h,
            messages,
            settings,
            decorations: &mut settings_decorations,
            controls: &mut settings_controls,
        };
        match settings.active_tab {
            SettingsTab::Toolbar => builder.build_toolbar_tab(),
            SettingsTab::Selection => builder.build_selection_tab(),
            SettingsTab::Theme => builder.build_theme_tab(),
            SettingsTab::Clipboard => builder.build_clipboard_tab(),
            SettingsTab::System => builder.build_system_tab(),
        }

        let mut cy = builder.cy;
        if settings.focused_field.is_some() {
            settings_decorations.push(SettingsDecoration {
                x: inner_x + 2.0,
                y: cy + 2.0,
                text: messages.settings_edit_hint.to_string(),
                font_px: (base_font_px - 2.0).max(10.5),
                kind: DecorationKind::EditHint,
            });
            cy += 17.0;
        } else {
            cy += 6.0;
        }

        let footer_y = cy;
        let footer_h = (34.0 * ui_scale).round();
        let reset_w = (112.0 * ui_scale).round();
        let save_w = inner_w - reset_w - 8.0;
        settings_controls.push(SettingsControl {
            action: SettingsAction::ResetDefaults,
            rect: UiRect {
                x: inner_x,
                y: footer_y,
                w: reset_w,
                h: footer_h,
            },
            slider_track: None,
            visual: ControlVisual::TonalButton,
            label: messages.settings_reset,
            value_text: String::new(),
            active: false,
            focused: false,
        });
        settings_controls.push(SettingsControl {
            action: SettingsAction::SaveConfig,
            rect: UiRect {
                x: inner_x + reset_w + 8.0,
                y: footer_y,
                w: save_w,
                h: footer_h,
            },
            slider_track: None,
            visual: ControlVisual::PrimaryButton,
            label: if settings.saved_flash {
                messages.settings_saved
            } else {
                messages.settings_save
            },
            value_text: String::new(),
            active: settings.saved_flash,
            focused: false,
        });

        let panel_h = footer_y + footer_h + SETTINGS_PAD;
        let below_y = combined_rect.y + combined_rect.h + SETTINGS_GAP;
        let max_y = (screen_logical.1 as f32 - panel_h - 8.0).max(8.0);
        let py = if below_y + panel_h + 8.0 <= screen_logical.1 as f32 {
            below_y
        } else {
            (combined_rect.y - SETTINGS_GAP - panel_h).clamp(8.0, max_y)
        };

        for (rect, _) in &mut settings_backdrops {
            rect.y += py;
        }
        for deco in &mut settings_decorations {
            deco.y += py;
        }
        for ctrl in &mut settings_controls {
            ctrl.rect.y += py;
            if let Some(ref mut tr) = ctrl.slider_track {
                tr.y += py;
            }
        }

        settings_panel_rect = Some(UiRect {
            x: px,
            y: py,
            w: settings_width,
            h: panel_h,
        });
    }

    ToolbarLayout {
        capsule_rect,
        companion_rect,
        combined_rect,
        screen_logical: (screen_logical.0.max(1), screen_logical.1.max(1)),
        is_bottom_anchored,
        buttons,
        separators_x,
        base_font_px,
        settings_panel_rect,
        settings_backdrops,
        settings_decorations,
        settings_controls,
    }
}

struct TabBuilder<'a, 'b> {
    inner_x: f32,
    inner_w: f32,
    cy: f32,
    base_font_px: f32,
    row_h: f32,
    slider_row_h: f32,
    messages: &'a Messages,
    settings: SettingsSnapshot<'a>,
    decorations: &'b mut Vec<SettingsDecoration>,
    controls: &'b mut Vec<SettingsControl>,
}

impl TabBuilder<'_, '_> {
    fn heading(&mut self, text: &str) {
        self.decorations.push(SettingsDecoration {
            x: self.inner_x + 4.0,
            y: self.cy,
            text: text.to_string(),
            font_px: (self.base_font_px - 1.5).max(10.5),
            kind: DecorationKind::SectionHeading,
        });
        self.cy += (self.base_font_px + 3.5).max(15.5);
    }

    fn cycle_row(
        &mut self,
        label: &'static str,
        value_text: String,
        action: SettingsAction,
        card: CardGroupShape,
    ) {
        self.controls.push(SettingsControl {
            action,
            rect: UiRect {
                x: self.inner_x,
                y: self.cy,
                w: self.inner_w,
                h: self.row_h,
            },
            slider_track: None,
            visual: ControlVisual::CycleRow { card },
            label,
            value_text,
            active: true,
            focused: false,
        });
        self.cy += self.row_h
            + if matches!(card, CardGroupShape::Bottom | CardGroupShape::Single) {
                GROUP_GAP
            } else {
                CARD_GAP
            };
    }

    fn switch_row(
        &mut self,
        label: &'static str,
        id: SwitchId,
        active: bool,
        action: SettingsAction,
        card: CardGroupShape,
    ) {
        self.controls.push(SettingsControl {
            action,
            rect: UiRect {
                x: self.inner_x,
                y: self.cy,
                w: self.inner_w,
                h: self.row_h,
            },
            slider_track: None,
            visual: ControlVisual::SwitchRow { id, card },
            label,
            value_text: String::new(),
            active,
            focused: false,
        });
        self.cy += self.row_h
            + if matches!(card, CardGroupShape::Bottom | CardGroupShape::Single) {
                GROUP_GAP
            } else {
                CARD_GAP
            };
    }

    fn switch_row_pair(
        &mut self,
        left: (&'static str, SwitchId, bool, SettingsAction),
        right: (&'static str, SwitchId, bool, SettingsAction),
        card: CardGroupShape,
    ) {
        let half_w = (self.inner_w - CARD_GAP) * 0.5;
        for (idx, (label, id, active, action)) in [left, right].into_iter().enumerate() {
            self.controls.push(SettingsControl {
                action,
                rect: UiRect {
                    x: self.inner_x + idx as f32 * (half_w + CARD_GAP),
                    y: self.cy,
                    w: half_w,
                    h: self.row_h,
                },
                slider_track: None,
                visual: ControlVisual::SwitchRow { id, card },
                label,
                value_text: String::new(),
                active,
                focused: false,
            });
        }
        self.cy += self.row_h
            + if matches!(card, CardGroupShape::Bottom | CardGroupShape::Single) {
                GROUP_GAP
            } else {
                CARD_GAP
            };
    }

    fn slider_row(&mut self, label: &'static str, kind: SliderKind, card: CardGroupShape) {
        let cfg = self.settings.config;
        let ratio = kind.normalized_value(cfg);
        let value_text = kind.format_value(cfg, self.messages);
        let track = UiRect {
            x: self.inner_x + 12.0,
            y: self.cy + self.slider_row_h - 17.0,
            w: self.inner_w - 24.0,
            h: 11.0,
        };
        self.controls.push(SettingsControl {
            action: SettingsAction::DragSlider(kind),
            rect: UiRect {
                x: self.inner_x,
                y: self.cy,
                w: self.inner_w,
                h: self.slider_row_h,
            },
            slider_track: Some(track),
            visual: ControlVisual::Slider { kind, ratio, card },
            label,
            value_text,
            active: false,
            focused: false,
        });
        self.cy += self.slider_row_h
            + if matches!(card, CardGroupShape::Bottom | CardGroupShape::Single) {
                GROUP_GAP
            } else {
                CARD_GAP
            };
    }

    fn text_field(&mut self, field: EditableField, label: &str, stored_value: &str) {
        self.heading(label);
        let focused = self.settings.focused_field == Some(field);
        let value = if focused {
            self.settings.edit_buffer.to_string()
        } else {
            stored_value.to_string()
        };
        let field_h = (self.base_font_px + 15.0).max(27.0);
        self.controls.push(SettingsControl {
            action: SettingsAction::FocusField(field),
            rect: UiRect {
                x: self.inner_x,
                y: self.cy,
                w: self.inner_w,
                h: field_h,
            },
            slider_track: None,
            visual: ControlVisual::TextInput(field),
            label: "",
            value_text: value,
            active: false,
            focused,
        });
        self.cy += field_h + 6.0;
    }

    fn build_toolbar_tab(&mut self) {
        let cfg = self.settings.config;
        let msgs = self.messages;

        self.heading(msgs.settings_title_modes);
        let chip_gap = 5.0;
        let mode_chip_w = (self.inner_w - chip_gap * 6.0) / 7.0;
        for (idx, mode) in ALL_CAPTURE_MODES.iter().enumerate() {
            self.controls.push(SettingsControl {
                action: SettingsAction::ToggleMode(*mode),
                rect: UiRect {
                    x: self.inner_x + idx as f32 * (mode_chip_w + chip_gap),
                    y: self.cy,
                    w: mode_chip_w,
                    h: 30.0,
                },
                slider_track: None,
                visual: ControlVisual::ModeChip(*mode),
                label: "",
                value_text: String::new(),
                active: cfg.toolbar.modes.contains(mode),
                focused: false,
            });
        }
        self.cy += 36.0;

        self.heading(msgs.settings_actions);
        let act_count = ALL_CAPTURE_ACTIONS.len() as f32;
        let act_chip_w = (self.inner_w - chip_gap * (act_count - 1.0)) / act_count;
        for (idx, action) in ALL_CAPTURE_ACTIONS.iter().enumerate() {
            self.controls.push(SettingsControl {
                action: SettingsAction::ToggleAction(*action),
                rect: UiRect {
                    x: self.inner_x + idx as f32 * (act_chip_w + chip_gap),
                    y: self.cy,
                    w: act_chip_w,
                    h: 28.0,
                },
                slider_track: None,
                visual: ControlVisual::ActionChip(*action),
                label: "",
                value_text: String::new(),
                active: cfg.toolbar.actions.contains(action),
                focused: false,
            });
        }
        self.cy += 35.0;

        // Group 1: Startup & placement
        self.cycle_row(
            msgs.settings_default_mode,
            mode_label(cfg.general.default_mode, msgs).to_string(),
            SettingsAction::CycleDefaultMode,
            CardGroupShape::Top,
        );
        self.cycle_row(
            msgs.settings_default_action,
            action_label_for_engine(
                cfg.general.default_action,
                cfg.providers.google_lens.engine,
                msgs,
            )
            .to_string(),
            SettingsAction::CycleDefaultAction,
            CardGroupShape::Middle,
        );
        self.cycle_row(
            msgs.settings_position,
            position_label(&cfg.toolbar.position, msgs).to_string(),
            SettingsAction::CyclePosition,
            CardGroupShape::Middle,
        );
        self.slider_row(
            msgs.settings_margin,
            SliderKind::EdgeMargin,
            CardGroupShape::Bottom,
        );

        // Group 2: Switches + language
        self.switch_row(
            msgs.settings_show_toolbar,
            SwitchId::ShowToolbar,
            cfg.general.show_toolbar,
            SettingsAction::ToggleShowToolbar,
            CardGroupShape::Top,
        );
        self.switch_row(
            msgs.settings_labels,
            SwitchId::ShowLabels,
            cfg.toolbar.show_labels,
            SettingsAction::ToggleShowLabels,
            CardGroupShape::Middle,
        );
        self.cycle_row(
            msgs.settings_scroll,
            wheel_mode_label(cfg.general.wheel_mode, msgs).to_string(),
            SettingsAction::CycleWheelMode,
            CardGroupShape::Middle,
        );
        self.cycle_row(
            msgs.settings_language,
            language_label(cfg.general.language, msgs).to_string(),
            SettingsAction::CycleLanguage,
            CardGroupShape::Bottom,
        );
    }

    fn build_selection_tab(&mut self) {
        let cfg = self.settings.config;
        let msgs = self.messages;
        let dim_pct = (cfg.selection.dim_opacity.clamp(0.0, 1.0) * 100.0).round() as u8;

        self.heading(msgs.settings_dim);
        let presets = [25u8, 42, 65];
        let p_gap = 6.0;
        let p_w = (self.inner_w - p_gap * 2.0) / 3.0;
        for (idx, pct) in presets.iter().enumerate() {
            self.controls.push(SettingsControl {
                action: SettingsAction::SetDimOpacity(*pct),
                rect: UiRect {
                    x: self.inner_x + idx as f32 * (p_w + p_gap),
                    y: self.cy,
                    w: p_w,
                    h: 26.0,
                },
                slider_track: None,
                visual: ControlVisual::PresetChip,
                label: "",
                value_text: format!("{pct}%"),
                active: (dim_pct as i32 - *pct as i32).abs() <= 2,
                focused: false,
            });
        }
        self.cy += 34.0;

        self.slider_row(
            msgs.settings_dim,
            SliderKind::DimOpacity,
            CardGroupShape::Top,
        );
        self.slider_row(
            msgs.settings_stroke_width,
            SliderKind::StrokeWidth,
            CardGroupShape::Middle,
        );
        self.slider_row(
            msgs.settings_corner_radius,
            SliderKind::CornerRadius,
            CardGroupShape::Middle,
        );
        self.slider_row(
            msgs.settings_lasso_padding,
            SliderKind::LassoPadding,
            CardGroupShape::Middle,
        );
        self.slider_row(
            msgs.settings_min_selection,
            SliderKind::MinSelection,
            CardGroupShape::Bottom,
        );
    }

    fn build_theme_tab(&mut self) {
        let cfg = self.settings.config;
        let msgs = self.messages;

        self.heading(msgs.settings_palette);
        let cols = 3usize;
        let gap = 6.0;
        let chip_w = (self.inner_w - gap * (cols as f32 - 1.0)) / cols as f32;
        let chip_h = 30.0;
        for (idx, preset) in ThemePreset::ALL.iter().enumerate() {
            let col = idx % cols;
            let row = idx / cols;
            self.controls.push(SettingsControl {
                action: SettingsAction::SelectThemePreset(*preset),
                rect: UiRect {
                    x: self.inner_x + col as f32 * (chip_w + gap),
                    y: self.cy + row as f32 * (chip_h + gap),
                    w: chip_w,
                    h: chip_h,
                },
                slider_track: None,
                visual: ControlVisual::SwatchChip(*preset),
                label: preset.short_label(),
                value_text: String::new(),
                active: cfg.theme.preset == *preset,
                focused: false,
            });
        }
        self.cy += 3.0 * (chip_h + gap) + 4.0;

        // Motion profile selector (Expressive / Standard / Off).
        self.heading(msgs.settings_motion);
        let m_w = (self.inner_w - gap * 2.0) / 3.0;
        for (idx, scheme) in MotionScheme::ALL.iter().enumerate() {
            self.controls.push(SettingsControl {
                action: SettingsAction::SetMotionScheme(*scheme),
                rect: UiRect {
                    x: self.inner_x + idx as f32 * (m_w + gap),
                    y: self.cy,
                    w: m_w,
                    h: 26.0,
                },
                slider_track: None,
                visual: ControlVisual::MotionChip,
                label: motion_label(*scheme, msgs),
                value_text: String::new(),
                active: cfg.theme.motion == *scheme,
                focused: false,
            });
        }
        self.cy += 34.0;

        // Termonet status + Reload / Default buttons.
        let status_text = if self.settings.termonet_loaded {
            msgs.settings_termonet_ok
        } else {
            msgs.settings_termonet_missing
        };
        let status_kind = if self.settings.termonet_loaded {
            DecorationKind::StatusOk
        } else {
            DecorationKind::StatusWarn
        };
        self.decorations.push(SettingsDecoration {
            x: self.inner_x + 4.0,
            y: self.cy + 4.0,
            text: status_text.to_string(),
            font_px: 10.5,
            kind: status_kind,
        });
        let btn_w = 72.0;
        self.controls.push(SettingsControl {
            action: SettingsAction::ReloadTermonet,
            rect: UiRect {
                x: self.inner_x + self.inner_w - btn_w * 2.0 - 6.0,
                y: self.cy,
                w: btn_w,
                h: 22.0,
            },
            slider_track: None,
            visual: ControlVisual::TonalButton,
            label: msgs.settings_reload,
            value_text: String::new(),
            active: false,
            focused: false,
        });
        self.controls.push(SettingsControl {
            action: SettingsAction::ResetColorsFile,
            rect: UiRect {
                x: self.inner_x + self.inner_w - btn_w,
                y: self.cy,
                w: btn_w,
                h: 22.0,
            },
            slider_track: None,
            visual: ControlVisual::TonalButton,
            label: msgs.settings_default_btn,
            value_text: String::new(),
            active: false,
            focused: false,
        });
        self.cy += 28.0;

        self.text_field(
            EditableField::AccentHex,
            msgs.settings_accent_hex,
            &cfg.theme.accent,
        );
        self.text_field(
            EditableField::ColorsFile,
            msgs.settings_colors_file,
            &cfg.theme.colors_file,
        );
        self.slider_row(
            msgs.settings_font_size,
            SliderKind::FontSize,
            CardGroupShape::Single,
        );
        // Font family heading with compact preset cycle pill on the right.
        self.decorations.push(SettingsDecoration {
            x: self.inner_x + 4.0,
            y: self.cy + 2.0,
            text: msgs.settings_font_family.to_string(),
            font_px: (self.base_font_px - 1.5).max(10.5),
            kind: DecorationKind::SectionHeading,
        });
        self.controls.push(SettingsControl {
            action: SettingsAction::CycleFontPreset,
            rect: UiRect {
                x: self.inner_x + self.inner_w - 86.0,
                y: self.cy - 2.0,
                w: 86.0,
                h: 20.0,
            },
            slider_track: None,
            visual: ControlVisual::TonalButton,
            label: "⇄ Preset",
            value_text: String::new(),
            active: false,
            focused: false,
        });
        self.cy += 21.0;
        let focused = self.settings.focused_field == Some(EditableField::FontFamily);
        let value = if focused {
            self.settings.edit_buffer.to_string()
        } else {
            cfg.theme.font_family.clone()
        };
        let field_h = (self.base_font_px + 15.0).max(27.0);
        self.controls.push(SettingsControl {
            action: SettingsAction::FocusField(EditableField::FontFamily),
            rect: UiRect {
                x: self.inner_x,
                y: self.cy,
                w: self.inner_w,
                h: field_h,
            },
            slider_track: None,
            visual: ControlVisual::TextInput(EditableField::FontFamily),
            label: "",
            value_text: value,
            active: false,
            focused,
        });
        self.cy += field_h + 4.0;
    }

    fn build_system_tab(&mut self) {
        let cfg = self.settings.config;
        let msgs = self.messages;

        self.text_field(
            EditableField::SaveDir,
            msgs.settings_save_dir,
            &cfg.storage.save_dir,
        );
        let p_gap = 5.0;
        let dir_labels = ["Screenshots", "Pictures", "Desktop"];
        let dir_w = (self.inner_w - p_gap * 2.0) / 3.0;
        for (idx, preset_path) in SAVE_DIR_PRESETS.iter().enumerate() {
            self.controls.push(SettingsControl {
                action: SettingsAction::SetSaveDirPreset(idx as u8),
                rect: UiRect {
                    x: self.inner_x + idx as f32 * (dir_w + p_gap),
                    y: self.cy,
                    w: dir_w,
                    h: 22.0,
                },
                slider_track: None,
                visual: ControlVisual::PresetChip,
                label: "",
                value_text: dir_labels[idx].to_string(),
                active: cfg.storage.save_dir == *preset_path,
                focused: false,
            });
        }
        self.cy += 28.0;

        self.text_field(
            EditableField::FilenameFormat,
            msgs.settings_filename_fmt,
            &cfg.storage.filename_format,
        );
        let fmt_labels = ["wayloop_Y-m-d_H-M-S", "shot_Ymd_HMS"];
        let fmt_w = (self.inner_w - p_gap) / 2.0;
        for (idx, preset_fmt) in FILENAME_PRESETS.iter().enumerate() {
            self.controls.push(SettingsControl {
                action: SettingsAction::SetFilenamePreset(idx as u8),
                rect: UiRect {
                    x: self.inner_x + idx as f32 * (fmt_w + p_gap),
                    y: self.cy,
                    w: fmt_w,
                    h: 22.0,
                },
                slider_track: None,
                visual: ControlVisual::PresetChip,
                label: "",
                value_text: fmt_labels[idx].to_string(),
                active: cfg.storage.filename_format == *preset_fmt,
                focused: false,
            });
        }
        self.cy += 30.0;

        // Sliders group
        self.slider_row(
            msgs.settings_idle_timeout,
            SliderKind::IdleTimeout,
            CardGroupShape::Top,
        );
        self.slider_row(
            msgs.settings_max_ipc,
            SliderKind::MaxIpcMb,
            CardGroupShape::Bottom,
        );

        // Security & notifications grouped card
        self.cycle_row(
            msgs.settings_search_engine,
            search_engine_label(cfg.providers.google_lens.engine, msgs).to_string(),
            SettingsAction::CycleSearchEngine,
            CardGroupShape::Top,
        );
        self.switch_row(
            msgs.settings_inhibit,
            SwitchId::InhibitShortcuts,
            cfg.security.inhibit_shortcuts,
            SettingsAction::ToggleInhibitShortcuts,
            CardGroupShape::Middle,
        );
        self.switch_row(
            msgs.settings_offline_only,
            SwitchId::OfflineOnly,
            cfg.security.offline_only,
            SettingsAction::ToggleOfflineOnly,
            CardGroupShape::Middle,
        );
        self.switch_row(
            msgs.settings_ocr_fix_homoglyphs,
            SwitchId::OcrFixHomoglyphs,
            cfg.ocr.fix_homoglyphs,
            SettingsAction::ToggleOcrFixHomoglyphs,
            CardGroupShape::Middle,
        );
        // Pair notifications in a 2x2 grid so the System tab stays within the 720p height budget.
        self.switch_row_pair(
            (
                msgs.settings_notify_save,
                SwitchId::NotifySave,
                cfg.notifications.on_save,
                SettingsAction::ToggleNotifySave,
            ),
            (
                msgs.settings_notify_copy,
                SwitchId::NotifyCopy,
                cfg.notifications.on_copy,
                SettingsAction::ToggleNotifyCopy,
            ),
            CardGroupShape::Middle,
        );
        self.switch_row_pair(
            (
                msgs.settings_notify_error,
                SwitchId::NotifyError,
                cfg.notifications.on_error,
                SettingsAction::ToggleNotifyError,
            ),
            (
                msgs.settings_notify_ocr,
                SwitchId::NotifyOcr,
                cfg.notifications.on_ocr,
                SettingsAction::ToggleNotifyOcr,
            ),
            CardGroupShape::Bottom,
        );
    }

    fn build_clipboard_tab(&mut self) {
        let cfg = self.settings.config;
        let msgs = self.messages;

        self.switch_row(
            msgs.settings_clip_enabled,
            SwitchId::ClipEnabled,
            cfg.clipboard.enabled,
            SettingsAction::ToggleClipEnabled,
            CardGroupShape::Top,
        );
        self.switch_row(
            msgs.settings_clip_persist,
            SwitchId::ClipPersist,
            cfg.clipboard.persist,
            SettingsAction::ToggleClipPersist,
            CardGroupShape::Middle,
        );
        self.switch_row(
            msgs.settings_clip_ignore_pw,
            SwitchId::ClipIgnorePasswords,
            cfg.clipboard.ignore_passwords,
            SettingsAction::ToggleClipIgnorePasswords,
            CardGroupShape::Bottom,
        );

        self.slider_row(
            msgs.settings_clip_max_entries,
            SliderKind::ClipMaxEntries,
            CardGroupShape::Top,
        );
        self.slider_row(
            msgs.settings_clip_max_mem,
            SliderKind::ClipMaxMemoryMb,
            CardGroupShape::Middle,
        );
        self.slider_row(
            msgs.settings_clip_max_entry,
            SliderKind::ClipMaxEntryMb,
            CardGroupShape::Bottom,
        );
    }
}
