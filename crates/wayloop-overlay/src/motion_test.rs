//! Unit tests for `wayloop_overlay::motion`.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use super::*;

#[test]
fn test_expressive_spring_overshoots_and_settles_cleanly() {
    let mut s = SpringValue::new(0.0);
    s.set_target(1.0, MotionScheme::Expressive);
    let (k, d) = spatial_params(MotionScheme::Expressive);

    let mut max_val = 0.0f32;
    let mut active = true;
    for _ in 0..120 {
        active = s.step(1.0 / 60.0, k, d);
        max_val = max_val.max(s.value);
        if !active {
            break;
        }
    }
    assert!(
        max_val > 1.01,
        "Expressive spring should overshoot slightly, got max={max_val}"
    );
    assert!(!active);
    assert!((s.value - 1.0).abs() < 1e-4);
    assert_eq!(s.velocity, 0.0);
}

#[test]
fn test_standard_spring_settles_without_overshoot_and_off_snaps() {
    let mut std_s = SpringValue::new(0.0);
    std_s.set_target(1.0, MotionScheme::Standard);
    let (k, d) = spatial_params(MotionScheme::Standard);
    let mut max_val = 0.0f32;
    for _ in 0..120 {
        std_s.step(1.0 / 60.0, k, d);
        max_val = max_val.max(std_s.value);
    }
    assert!(max_val < 1.01, "Standard spring should stay restrained");
    assert!((std_s.value - 1.0).abs() < 1e-3);

    let mut off_s = SpringValue::new(0.0);
    off_s.set_target(1.0, MotionScheme::Off);
    assert_eq!(off_s.value, 1.0);
    assert!(off_s.is_settled());
}

#[test]
fn test_large_dt_remains_finite_and_stable() {
    let mut s = SpringValue::new(0.0);
    s.set_target(100.0, MotionScheme::Expressive);
    let (k, d) = spatial_params(MotionScheme::Expressive);
    s.step(10.0, k, d);
    assert!(s.value.is_finite());
    assert!(s.velocity.is_finite());
    assert!(s.value > 0.0 && s.value < 200.0);
}

#[test]
fn test_clipboard_switch_targets_synced() {
    let mut cfg = Config::default();
    cfg.clipboard.enabled = false;
    cfg.clipboard.persist = true;
    cfg.clipboard.ignore_passwords = false;

    let mut motion = UiMotionState::new(&Config::default());
    motion.sync_switches(&cfg, MotionScheme::Off);
    assert_eq!(motion.switches[SwitchId::ClipEnabled as usize].value, 0.0);
    assert_eq!(motion.switches[SwitchId::ClipPersist as usize].value, 1.0);
    assert_eq!(
        motion.switches[SwitchId::ClipIgnorePasswords as usize].value,
        0.0
    );
}

#[test]
fn test_ocr_switch_targets_synced() {
    assert_eq!(SwitchId::OcrFixHomoglyphs as usize, 10);
    assert_eq!(SwitchId::NotifyOcr as usize, 11);
    assert_eq!(SwitchId::COUNT, 12);

    let default_cfg = Config::default();
    let mut motion = UiMotionState::new(&default_cfg);
    assert_eq!(
        motion.switches[SwitchId::OcrFixHomoglyphs as usize].value,
        1.0
    );
    assert_eq!(motion.switches[SwitchId::NotifyOcr as usize].value, 1.0);

    let mut cfg = default_cfg;
    cfg.ocr.fix_homoglyphs = false;
    cfg.notifications.on_ocr = false;
    motion.sync_switches(&cfg, MotionScheme::Off);
    assert_eq!(
        motion.switches[SwitchId::OcrFixHomoglyphs as usize].value,
        0.0
    );
    assert_eq!(motion.switches[SwitchId::NotifyOcr as usize].value, 0.0);

    cfg.ocr.fix_homoglyphs = true;
    motion.sync_switches(&cfg, MotionScheme::Off);
    assert_eq!(
        motion.switches[SwitchId::OcrFixHomoglyphs as usize].value,
        1.0
    );
    assert_eq!(motion.switches[SwitchId::NotifyOcr as usize].value, 0.0);
}

#[test]
fn test_capsule_dismiss_completes_under_160ms_without_overshoot() {
    let cfg = Config::default();
    let mut motion = UiMotionState::settled_for_test(&cfg, false);
    motion.set_capsule_visible(false, MotionScheme::Expressive);
    let (dk, dd) = dismiss_params(MotionScheme::Expressive);

    let mut dismissed_at_frame = None;
    for frame in 1..=10 {
        motion.capsule_enter.step(1.0 / 60.0, dk, dd);
        assert!(
            motion.capsule_enter.value >= 0.0 && motion.capsule_enter.value <= 1.0,
            "Dismiss spring must stay strictly within [0.0, 1.0], got {} at frame {}",
            motion.capsule_enter.value,
            frame
        );
        if motion.is_capsule_dismissed() && dismissed_at_frame.is_none() {
            dismissed_at_frame = Some(frame);
        }
    }
    assert!(
        dismissed_at_frame.is_some(),
        "Expected capsule to reach dismissed state within 10 frames (167ms), final value={}",
        motion.capsule_enter.value
    );
}

#[test]
fn test_capsule_off_scheme_snaps_immediately() {
    let cfg = Config::default();
    let mut motion = UiMotionState::settled_for_test(&cfg, false);
    motion.set_capsule_visible(false, MotionScheme::Off);
    assert_eq!(motion.capsule_enter.value, 0.0);
    assert!(!motion.is_capsule_visible());
    assert!(motion.is_capsule_dismissed());
}

#[test]
fn test_capsule_reappear_after_mid_dismiss() {
    let cfg = Config::default();
    let mut motion = UiMotionState::settled_for_test(&cfg, false);
    motion.set_capsule_visible(false, MotionScheme::Expressive);
    let (dk, dd) = dismiss_params(MotionScheme::Expressive);
    let (sk, sd) = spatial_params(MotionScheme::Expressive);

    for _ in 0..3 {
        motion.capsule_enter.step(1.0 / 60.0, dk, dd);
    }
    let mid_val = motion.capsule_enter.value;
    assert!(mid_val > 0.0 && mid_val < 0.9);

    motion.set_capsule_visible(true, MotionScheme::Expressive);
    for _ in 0..90 {
        motion.capsule_enter.step(1.0 / 60.0, sk, sd);
    }
    assert!(
        (motion.capsule_enter.value - 1.0).abs() < 0.01,
        "Expected capsule to settle back to 1.0, got {}",
        motion.capsule_enter.value
    );
}

#[test]
fn test_watchdog_status_disabled_when_timeout_zero() {
    use crate::state::{WatchdogStatus, evaluate_watchdog_status};
    use std::time::{Duration, Instant};

    let now = Instant::now();
    assert_eq!(evaluate_watchdog_status(0, now), WatchdogStatus::Disabled);
    assert!(matches!(
        evaluate_watchdog_status(30, now),
        WatchdogStatus::Remaining(d) if d <= Duration::from_secs(30)
    ));
    let expired_base = now
        .checked_sub(Duration::from_secs(10))
        .expect("subtract 10s");
    assert_eq!(
        evaluate_watchdog_status(5, expired_base),
        WatchdogStatus::Expired
    );
}

#[test]
fn test_accent_hex_escape_restores_backup() {
    use crate::state::restore_accent_backup;
    use wayloop_core::ThemePreset;

    let mut accent = "#FF0000FF".to_string();
    let mut preset = ThemePreset::Custom;
    let mut backup = Some(("#A8C7FAFF".to_string(), ThemePreset::MaterialBlue));

    assert!(restore_accent_backup(&mut backup, &mut accent, &mut preset));
    assert_eq!(accent, "#A8C7FAFF");
    assert_eq!(preset, ThemePreset::MaterialBlue);
    assert!(backup.is_none());
    assert!(!restore_accent_backup(
        &mut backup,
        &mut accent,
        &mut preset
    ));
}
