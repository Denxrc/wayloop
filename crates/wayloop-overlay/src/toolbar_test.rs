//! Unit tests for `wayloop_overlay::toolbar`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::motion::UiMotionState;
use crate::text::TextRenderer;
use tiny_skia::Pixmap;
use wayloop_core::{
    CaptureAction, CaptureMode, Config, MotionScheme, ResolvedLanguage, ToolbarConfig,
    ToolbarPosition, ToolbarPreset, VisualSearchEngine, WheelMode, get_messages,
};

fn make_snapshot(cfg: &Config, tab: SettingsTab) -> SettingsSnapshot<'_> {
    SettingsSnapshot {
        config: cfg,
        active_tab: tab,
        termonet_loaded: false,
        focused_field: None,
        edit_buffer: "",
        saved_flash: false,
    }
}

#[test]
fn test_toolbar_layout_detached_companion_and_hit_tests() {
    let cfg = Config {
        toolbar: ToolbarConfig {
            position: ToolbarPosition::Exact { x: 9999, y: -50 },
            ..Default::default()
        },
        ..Default::default()
    };
    let msgs = get_messages(ResolvedLanguage::En);
    let text = TextRenderer::empty();

    let layout = compute_toolbar_layout(
        &cfg.toolbar,
        (1920, 1080),
        msgs,
        false,
        make_snapshot(&cfg, SettingsTab::Toolbar),
        &text,
    );
    assert!(layout.companion_rect.x > layout.capsule_rect.x + layout.capsule_rect.w);
    assert!(layout.companion_rect.x + layout.companion_rect.w <= 1920.0);
    assert!(layout.capsule_rect.y >= 0.0);
    assert_eq!(
        layout.buttons.len(),
        cfg.toolbar.modes.len() + cfg.toolbar.actions.len() + 2
    );

    let first = &layout.buttons[0];
    let hit = layout.hit_test_capsule(
        (first.rect.x + first.rect.w * 0.5) as f64,
        (first.rect.y + first.rect.h * 0.5) as f64,
    );
    assert_eq!(hit, Some(ToolbarButtonKind::Mode(CaptureMode::Smart)));
}

#[test]
fn test_settings_popover_flips_above_capsule_at_bottom_edge() {
    let cfg = Config {
        toolbar: ToolbarConfig {
            position: ToolbarPosition::Preset(ToolbarPreset::BottomCenter),
            ..Default::default()
        },
        ..Default::default()
    };
    let msgs = get_messages(ResolvedLanguage::Ru);
    let text = TextRenderer::empty();

    let layout = compute_toolbar_layout(
        &cfg.toolbar,
        (1280, 720),
        msgs,
        true,
        make_snapshot(&cfg, SettingsTab::Toolbar),
        &text,
    );
    let panel = layout.settings_panel_rect.expect("settings panel exists");
    assert!(
        panel.y + panel.h <= layout.combined_rect.y,
        "Settings sheet must flip above bottom-edge floating toolbar"
    );
    assert!(panel.x >= 0.0 && panel.x + panel.w <= 1280.0);
    assert!(panel.y >= 0.0 && panel.y + panel.h <= 720.0);
}

#[test]
fn test_all_five_tabs_strict_bounds_zero_overlap_and_smoke_render() {
    let msgs = get_messages(ResolvedLanguage::Ru);
    let text = TextRenderer::empty();
    let theme = ToolbarTheme::default();
    let mut pixmap = Pixmap::new(2560, 1440).expect("pixmap");

    let cases = [
        ((1280, 720), 13u32, 620.0f32),
        ((1920, 1080), 13u32, 620.0f32),
        ((2560, 1440), 16u32, 820.0f32),
    ];

    for tab in SettingsTab::ALL {
        for (screen, font_size, max_h) in cases {
            let mut cfg = Config::default();
            cfg.theme.font_size = font_size;
            let layout = compute_toolbar_layout(
                &cfg.toolbar,
                screen,
                msgs,
                true,
                SettingsSnapshot {
                    config: &cfg,
                    active_tab: tab,
                    termonet_loaded: tab == SettingsTab::Theme,
                    focused_field: (tab == SettingsTab::Theme).then_some(EditableField::AccentHex),
                    edit_buffer: "#A8C7",
                    saved_flash: tab == SettingsTab::System,
                },
                &text,
            );
            let panel = layout.settings_panel_rect.expect("panel rect");
            assert!(panel.x >= 0.0 && panel.y >= 0.0);
            assert!(panel.x + panel.w <= screen.0 as f32);
            assert!(panel.y + panel.h <= screen.1 as f32);
            assert!(
                panel.h <= max_h,
                "tab {:?} font={} height {} exceeds {}px budget",
                tab,
                font_size,
                panel.h,
                max_h
            );

            for (i, a_ctrl) in layout.settings_controls.iter().enumerate() {
                let a = a_ctrl.rect;
                assert!(
                    a.x >= panel.x
                        && a.y >= panel.y
                        && a.x + a.w <= panel.x + panel.w + 0.5
                        && a.y + a.h <= panel.y + panel.h + 0.5,
                    "control {:?} on tab {:?} escapes panel {:?}: {:?}",
                    a_ctrl.action,
                    tab,
                    panel,
                    a
                );
                for b_ctrl in &layout.settings_controls[(i + 1)..] {
                    let b = b_ctrl.rect;
                    let separated = a.x + a.w <= b.x + 0.5
                        || b.x + b.w <= a.x + 0.5
                        || a.y + a.h <= b.y + 0.5
                        || b.y + b.h <= a.y + 0.5;
                    assert!(
                        separated,
                        "controls {:?} and {:?} overlap on tab {:?}: {:?} vs {:?}",
                        a_ctrl.action, b_ctrl.action, tab, a, b
                    );
                }
            }

            let motion = UiMotionState::settled_for_test(&cfg, true);
            draw_toolbar_capsule_mut(
                &mut pixmap.as_mut(),
                &layout,
                CaptureMode::Smart,
                CaptureAction::Copy,
                Some(ToolbarButtonKind::Settings),
                true,
                false,
                theme,
                &motion,
                1.0,
                &text,
            );
            draw_settings_panel_mut(
                &mut pixmap.as_mut(),
                &layout,
                theme,
                &motion,
                Some(SliderKind::DimOpacity),
                1.0,
                &text,
            );
        }
    }
}

#[test]
fn test_slider_roundtrip_and_clamping() {
    let mut cfg = Config::default();
    for kind in [
        SliderKind::EdgeMargin,
        SliderKind::DimOpacity,
        SliderKind::StrokeWidth,
        SliderKind::CornerRadius,
        SliderKind::LassoPadding,
        SliderKind::MinSelection,
        SliderKind::IdleTimeout,
        SliderKind::MaxIpcMb,
        SliderKind::FontSize,
        SliderKind::ClipMaxEntries,
        SliderKind::ClipMaxMemoryMb,
        SliderKind::ClipMaxEntryMb,
    ] {
        kind.apply_normalized(&mut cfg, -1.0);
        assert!(kind.normalized_value(&cfg) <= 0.01);
        kind.apply_normalized(&mut cfg, 2.5);
        assert!(kind.normalized_value(&cfg) >= 0.99);
        kind.apply_normalized(&mut cfg, 0.5);
        let mid = kind.normalized_value(&cfg);
        assert!((0.35..=0.65).contains(&mid), "{kind:?} mid={mid}");
    }
}

#[test]
fn test_toggle_mode_and_action_preserve_minimum_one() {
    let mut modes = vec![CaptureMode::Smart, CaptureMode::Rect];
    toggle_mode_in_list(&mut modes, CaptureMode::Smart);
    assert_eq!(modes, vec![CaptureMode::Rect]);
    toggle_mode_in_list(&mut modes, CaptureMode::Rect);
    assert_eq!(modes, vec![CaptureMode::Rect]);

    let mut actions = vec![CaptureAction::Copy, CaptureAction::Save];
    toggle_action_in_list(&mut actions, CaptureAction::Save);
    assert_eq!(actions, vec![CaptureAction::Copy]);
    toggle_action_in_list(&mut actions, CaptureAction::Copy);
    assert_eq!(actions, vec![CaptureAction::Copy]);
}

#[test]
fn test_offscreen_slide_clears_screen_for_top_and_bottom_presets() {
    let msgs = get_messages(ResolvedLanguage::En);
    let text = TextRenderer::empty();
    let screen = (1920u32, 1080u32);

    for margin in [16, 64] {
        let top_cfg = Config {
            toolbar: ToolbarConfig {
                position: ToolbarPosition::Preset(ToolbarPreset::TopCenter),
                margin,
                ..Default::default()
            },
            ..Default::default()
        };
        let top = compute_toolbar_layout(
            &top_cfg.toolbar,
            screen,
            msgs,
            false,
            make_snapshot(&top_cfg, SettingsTab::Toolbar),
            &text,
        );
        let top_dy0 = top.capsule_slide_offset_px(0.0, 1.0);
        assert!(
            top.capsule_rect.y + top.capsule_rect.h + top_dy0 < 0.0,
            "Top capsule (margin={margin}) must clear top edge at enter=0.0, bottom={}",
            top.capsule_rect.y + top.capsule_rect.h + top_dy0
        );
        assert_eq!(top.capsule_slide_offset_px(1.0, 1.0), 0.0);

        let bot_cfg = Config {
            toolbar: ToolbarConfig {
                position: ToolbarPosition::Preset(ToolbarPreset::BottomCenter),
                margin,
                ..Default::default()
            },
            ..Default::default()
        };
        let bot = compute_toolbar_layout(
            &bot_cfg.toolbar,
            screen,
            msgs,
            false,
            make_snapshot(&bot_cfg, SettingsTab::Toolbar),
            &text,
        );
        let bot_dy0 = bot.capsule_slide_offset_px(0.0, 1.0);
        assert!(
            bot.capsule_rect.y + bot_dy0 > screen.1 as f32,
            "Bottom capsule (margin={margin}) must clear bottom edge at enter=0.0, top={}",
            bot.capsule_rect.y + bot_dy0
        );
        assert_eq!(bot.capsule_slide_offset_px(1.0, 1.0), 0.0);
    }

    let exact_cfg = Config {
        toolbar: ToolbarConfig {
            position: ToolbarPosition::Exact { x: 400, y: 400 },
            ..Default::default()
        },
        ..Default::default()
    };
    let exact = compute_toolbar_layout(
        &exact_cfg.toolbar,
        screen,
        msgs,
        false,
        make_snapshot(&exact_cfg, SettingsTab::Toolbar),
        &text,
    );
    let overshoot_dy = exact.capsule_slide_offset_px(1.1, 1.0);
    assert!(
        overshoot_dy.abs() <= 6.01,
        "Overshoot must be capped at 6 logical px, got {overshoot_dy}"
    );
}

#[test]
fn test_hud_bounds_covers_full_edge_corridor_for_large_margin() {
    let msgs = get_messages(ResolvedLanguage::En);
    let text = TextRenderer::empty();
    let screen = (1920u32, 1080u32);

    let top_cfg = Config {
        toolbar: ToolbarConfig {
            position: ToolbarPosition::Preset(ToolbarPreset::TopCenter),
            margin: 64,
            ..Default::default()
        },
        ..Default::default()
    };
    let top = compute_toolbar_layout(
        &top_cfg.toolbar,
        screen,
        msgs,
        false,
        make_snapshot(&top_cfg, SettingsTab::Toolbar),
        &text,
    );
    assert_eq!(top.hud_bounds().y, 0.0);

    let bot_cfg = Config {
        toolbar: ToolbarConfig {
            position: ToolbarPosition::Preset(ToolbarPreset::BottomCenter),
            margin: 64,
            ..Default::default()
        },
        ..Default::default()
    };
    let bot = compute_toolbar_layout(
        &bot_cfg.toolbar,
        screen,
        msgs,
        false,
        make_snapshot(&bot_cfg, SettingsTab::Toolbar),
        &text,
    );
    let hb = bot.hud_bounds();
    assert!(
        hb.y + hb.h >= screen.1 as f32,
        "Bottom hud_bounds must reach bottom edge: {} vs {}",
        hb.y + hb.h,
        screen.1
    );
}

#[test]
fn test_draw_toolbar_capsule_at_enter_zero_draws_zero_pixels() {
    let cfg = Config::default();
    let msgs = get_messages(ResolvedLanguage::En);
    let text = TextRenderer::empty();
    let theme = ToolbarTheme::default();
    let layout = compute_toolbar_layout(
        &cfg.toolbar,
        (1920, 1080),
        msgs,
        false,
        make_snapshot(&cfg, SettingsTab::Toolbar),
        &text,
    );

    let mut hidden_motion = UiMotionState::settled_for_test(&cfg, false);
    hidden_motion.set_capsule_visible(false, MotionScheme::Off);
    let mut hidden_pix = Pixmap::new(1920, 1080).expect("pixmap");
    draw_toolbar_capsule_mut(
        &mut hidden_pix.as_mut(),
        &layout,
        CaptureMode::Smart,
        CaptureAction::Copy,
        None,
        false,
        false,
        theme,
        &hidden_motion,
        1.0,
        &text,
    );
    assert!(
        hidden_pix.data().iter().all(|&b| b == 0),
        "Hidden capsule at enter=0.0 must draw zero pixels"
    );

    let visible_motion = UiMotionState::settled_for_test(&cfg, false);
    let mut visible_pix = Pixmap::new(1920, 1080).expect("pixmap");
    draw_toolbar_capsule_mut(
        &mut visible_pix.as_mut(),
        &layout,
        CaptureMode::Smart,
        CaptureAction::Copy,
        None,
        false,
        false,
        theme,
        &visible_motion,
        1.0,
        &text,
    );
    assert!(
        visible_pix.data().iter().any(|&b| b != 0),
        "Visible capsule at enter=1.0 must draw pixels"
    );
}

#[test]
fn test_default_toolbar_includes_both_action_and_renders() {
    let cfg = Config::default();
    let msgs = get_messages(ResolvedLanguage::Ru);
    let text = TextRenderer::empty();
    let theme = ToolbarTheme::default();
    let layout = compute_toolbar_layout(
        &cfg.toolbar,
        (1920, 1080),
        msgs,
        true,
        make_snapshot(&cfg, SettingsTab::Toolbar),
        &text,
    );

    let both_btn = layout
        .find_button(ToolbarButtonKind::Action(CaptureAction::Both))
        .expect("Default toolbar must include CaptureAction::Both");
    assert_eq!(both_btn.tooltip, msgs.action_both);

    let action_chips: Vec<_> = layout
        .settings_controls
        .iter()
        .filter(|c| matches!(c.visual, ControlVisual::ActionChip(_)))
        .collect();
    assert_eq!(action_chips.len(), 6);

    let motion = UiMotionState::settled_for_test(&cfg, false);
    let mut pix = Pixmap::new(1920, 1080).expect("pixmap");
    draw_toolbar_capsule_mut(
        &mut pix.as_mut(),
        &layout,
        CaptureMode::Smart,
        CaptureAction::Both,
        None,
        false,
        false,
        theme,
        &motion,
        1.0,
        &text,
    );
    assert!(pix.data().iter().any(|&b| b != 0));
}

#[test]
fn test_resolve_wheel_target_matrix_and_labels() {
    assert_eq!(
        resolve_wheel_target(WheelMode::Modes, false),
        Some(WheelTarget::Mode)
    );
    assert_eq!(
        resolve_wheel_target(WheelMode::Modes, true),
        Some(WheelTarget::Action)
    );
    assert_eq!(
        resolve_wheel_target(WheelMode::Actions, false),
        Some(WheelTarget::Action)
    );
    assert_eq!(
        resolve_wheel_target(WheelMode::Actions, true),
        Some(WheelTarget::Mode)
    );
    assert_eq!(resolve_wheel_target(WheelMode::Off, false), None);
    assert_eq!(resolve_wheel_target(WheelMode::Off, true), None);

    let en = get_messages(ResolvedLanguage::En);
    let ru = get_messages(ResolvedLanguage::Ru);
    assert_eq!(wheel_mode_label(WheelMode::Modes, en), en.wheel_modes);
    assert_eq!(wheel_mode_label(WheelMode::Actions, en), en.wheel_actions);
    assert_eq!(wheel_mode_label(WheelMode::Off, en), en.settings_disabled);
    assert_eq!(wheel_mode_label(WheelMode::Modes, ru), ru.wheel_modes);
    assert_eq!(wheel_mode_label(WheelMode::Actions, ru), ru.wheel_actions);
    assert_eq!(wheel_mode_label(WheelMode::Off, ru), ru.settings_disabled);
}

#[test]
fn test_cycle_mode_and_action_wrap_around_and_edge_cases() {
    let modes = [CaptureMode::Rect, CaptureMode::Lasso, CaptureMode::Smart];
    assert_eq!(cycle_mode(&modes, CaptureMode::Smart, 1), CaptureMode::Rect);
    assert_eq!(
        cycle_mode(&modes, CaptureMode::Rect, -1),
        CaptureMode::Smart
    );
    assert_eq!(
        cycle_mode(&[], CaptureMode::Ellipse, 1),
        CaptureMode::Ellipse
    );
    assert_eq!(
        cycle_mode(&[CaptureMode::Full], CaptureMode::Full, 1),
        CaptureMode::Full
    );
    assert_eq!(
        cycle_mode(&modes, CaptureMode::Ellipse, 1),
        CaptureMode::Lasso
    );

    let actions = [
        CaptureAction::Copy,
        CaptureAction::Save,
        CaptureAction::Both,
    ];
    assert_eq!(
        cycle_action(&actions, CaptureAction::Both, 1),
        CaptureAction::Copy
    );
    assert_eq!(
        cycle_action(&actions, CaptureAction::Copy, -1),
        CaptureAction::Both
    );
    assert_eq!(
        cycle_action(&[], CaptureAction::Lens, -1),
        CaptureAction::Lens
    );
    assert_eq!(
        cycle_action(&[CaptureAction::Save], CaptureAction::Save, -1),
        CaptureAction::Save
    );
    assert_eq!(
        cycle_action(&actions, CaptureAction::Lens, 1),
        CaptureAction::Save
    );
}

#[test]
fn test_search_engine_and_action_labels_en_ru() {
    let en = get_messages(ResolvedLanguage::En);
    let ru = get_messages(ResolvedLanguage::Ru);

    assert_eq!(
        search_engine_label(VisualSearchEngine::Google, en),
        en.engine_google
    );
    assert_eq!(
        search_engine_label(VisualSearchEngine::GoogleLensV3, en),
        en.engine_google_lens_v3
    );
    assert_eq!(
        search_engine_label(VisualSearchEngine::Bing, en),
        en.engine_bing
    );

    assert_eq!(
        action_label_for_engine(CaptureAction::Lens, VisualSearchEngine::Google, en),
        en.action_lens
    );
    assert_eq!(
        action_label_for_engine(CaptureAction::Lens, VisualSearchEngine::GoogleLensV3, en),
        en.action_lens
    );
    assert_eq!(
        action_label_for_engine(CaptureAction::Lens, VisualSearchEngine::Bing, en),
        en.action_bing
    );
    assert_eq!(
        action_label_for_engine(CaptureAction::Lens, VisualSearchEngine::Bing, ru),
        ru.action_bing
    );
    assert_eq!(
        action_label_for_engine(CaptureAction::Lens, VisualSearchEngine::Google, ru),
        ru.action_lens
    );
    assert_eq!(
        action_label_for_engine(CaptureAction::Copy, VisualSearchEngine::Bing, en),
        en.action_copy
    );
}

#[test]
fn test_system_tab_contains_cycle_search_engine_control() {
    let cfg = Config::default();
    let msgs = get_messages(ResolvedLanguage::En);
    let renderer = TextRenderer::load_system_font("Noto Sans");
    let layout = compute_toolbar_layout(
        &cfg.toolbar,
        (1920, 1080),
        msgs,
        true,
        make_snapshot(&cfg, SettingsTab::System),
        &renderer,
    );
    assert!(
        layout
            .settings_controls
            .iter()
            .any(|ctrl| ctrl.action == SettingsAction::CycleSearchEngine),
        "System tab must expose search engine CycleRow"
    );
}

#[test]
fn test_ensure_engine_host_allowed_appends_without_duplicates() {
    let mut domains = vec!["lens.google.com".to_string(), "www.google.com".to_string()];
    ensure_engine_host_allowed(&mut domains, VisualSearchEngine::Bing);
    assert_eq!(
        domains,
        vec![
            "lens.google.com".to_string(),
            "www.google.com".to_string(),
            "www.bing.com".to_string(),
        ]
    );

    ensure_engine_host_allowed(&mut domains, VisualSearchEngine::Google);
    ensure_engine_host_allowed(&mut domains, VisualSearchEngine::Bing);
    assert_eq!(domains.len(), 3);

    let mut upper = vec!["WWW.BING.COM.".to_string()];
    ensure_engine_host_allowed(&mut upper, VisualSearchEngine::Bing);
    assert_eq!(upper.len(), 1);
}

#[test]
fn test_ocr_action_in_toolbar_and_localized_labels() {
    let en = get_messages(ResolvedLanguage::En);
    let ru = get_messages(ResolvedLanguage::Ru);

    assert_eq!(ALL_CAPTURE_ACTIONS.len(), 6);
    assert!(ALL_CAPTURE_ACTIONS.contains(&CaptureAction::Ocr));
    assert_eq!(action_label(CaptureAction::Ocr, en), en.action_ocr);
    assert_eq!(action_label(CaptureAction::Ocr, ru), ru.action_ocr);
    assert_eq!(
        action_label_for_engine(CaptureAction::Ocr, VisualSearchEngine::Bing, en),
        en.action_ocr
    );
    assert_eq!(
        action_label_for_engine(CaptureAction::Ocr, VisualSearchEngine::Google, ru),
        ru.action_ocr
    );

    let mut actions = vec![CaptureAction::Copy, CaptureAction::Lens];
    toggle_action_in_list(&mut actions, CaptureAction::Ocr);
    assert_eq!(
        actions,
        vec![CaptureAction::Copy, CaptureAction::Ocr, CaptureAction::Lens]
    );

    let cfg = Config::default();
    let text = TextRenderer::empty();
    let theme = ToolbarTheme::default();
    let layout = compute_toolbar_layout(
        &cfg.toolbar,
        (1920, 1080),
        ru,
        true,
        make_snapshot(&cfg, SettingsTab::Toolbar),
        &text,
    );
    let ocr_btn = layout
        .find_button(ToolbarButtonKind::Action(CaptureAction::Ocr))
        .expect("Default toolbar must include CaptureAction::Ocr");
    assert_eq!(ocr_btn.tooltip, ru.action_ocr);

    let motion = UiMotionState::settled_for_test(&cfg, false);
    let mut pix = Pixmap::new(1920, 1080).expect("pixmap");
    draw_toolbar_capsule_mut(
        &mut pix.as_mut(),
        &layout,
        CaptureMode::Smart,
        CaptureAction::Ocr,
        None,
        false,
        false,
        theme,
        &motion,
        1.0,
        &text,
    );
    assert!(pix.data().iter().any(|&b| b != 0));
}

#[test]
fn test_system_tab_ocr_and_notify_switches_no_overlap_across_font_sizes() {
    use crate::motion::SwitchId;

    let text = TextRenderer::load_system_font("Noto Sans");
    let screen = (1920u32, 1080u32);

    for lang in [ResolvedLanguage::En, ResolvedLanguage::Ru] {
        let msgs = get_messages(lang);
        for font_size in [11u32, 13, 18] {
            let mut cfg = Config::default();
            cfg.theme.font_size = font_size;
            cfg.ocr.fix_homoglyphs = false;
            cfg.notifications.on_ocr = true;

            let layout = compute_toolbar_layout(
                &cfg.toolbar,
                screen,
                msgs,
                true,
                make_snapshot(&cfg, SettingsTab::System),
                &text,
            );
            let panel = layout.settings_panel_rect.expect("system panel rect");
            assert!(
                panel.x >= 0.0
                    && panel.y >= 0.0
                    && panel.x + panel.w <= screen.0 as f32
                    && panel.y + panel.h <= screen.1 as f32,
                "lang={lang:?} font={font_size} panel escapes screen: {panel:?}"
            );

            let ocr_fix = layout
                .settings_controls
                .iter()
                .find(|c| c.action == SettingsAction::ToggleOcrFixHomoglyphs)
                .expect("System tab must include ToggleOcrFixHomoglyphs");
            assert_eq!(ocr_fix.label, msgs.settings_ocr_fix_homoglyphs);
            assert!(!ocr_fix.active);
            assert!(matches!(
                ocr_fix.visual,
                ControlVisual::SwitchRow {
                    id: SwitchId::OcrFixHomoglyphs,
                    ..
                }
            ));

            let notify_ocr = layout
                .settings_controls
                .iter()
                .find(|c| c.action == SettingsAction::ToggleNotifyOcr)
                .expect("System tab must include ToggleNotifyOcr");
            assert_eq!(notify_ocr.label, msgs.settings_notify_ocr);
            assert!(notify_ocr.active);
            assert!(matches!(
                notify_ocr.visual,
                ControlVisual::SwitchRow {
                    id: SwitchId::NotifyOcr,
                    ..
                }
            ));

            for (i, a_ctrl) in layout.settings_controls.iter().enumerate() {
                let a = a_ctrl.rect;
                assert!(
                    a.x >= panel.x
                        && a.y >= panel.y
                        && a.x + a.w <= panel.x + panel.w + 0.5
                        && a.y + a.h <= panel.y + panel.h + 0.5,
                    "control {:?} escapes panel {:?} (lang={lang:?}, font={font_size})",
                    a_ctrl.action,
                    panel
                );
                if text.is_loaded() && matches!(a_ctrl.visual, ControlVisual::SwitchRow { .. }) {
                    let (tw, _) = text.measure_text(a_ctrl.label, font_size as f32);
                    let max_label_w = a.w - 12.0 - 40.0 - 10.0 - 4.0;
                    assert!(
                        tw <= max_label_w,
                        "switch label '{}' ({tw:.1}px) overflows control width ({max_label_w:.1}px avail) at lang={lang:?} font={font_size}",
                        a_ctrl.label
                    );
                }
                for b_ctrl in &layout.settings_controls[(i + 1)..] {
                    let b = b_ctrl.rect;
                    let separated = a.x + a.w <= b.x + 0.5
                        || b.x + b.w <= a.x + 0.5
                        || a.y + a.h <= b.y + 0.5
                        || b.y + b.h <= a.y + 0.5;
                    assert!(
                        separated,
                        "controls {:?} and {:?} overlap on System tab (lang={lang:?}, font={font_size}): {:?} vs {:?}",
                        a_ctrl.action, b_ctrl.action, a, b
                    );
                }
            }
        }
    }
}
