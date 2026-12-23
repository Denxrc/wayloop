//! Unit tests for `wayloop_overlay::toolbar`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use wayloop_core::{ResolvedLanguage, get_messages};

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
            draw_toolbar_capsule(
                &mut pixmap,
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
            draw_settings_panel(
                &mut pixmap,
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
