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
