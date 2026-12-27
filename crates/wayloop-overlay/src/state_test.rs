//! Unit tests for `wayloop_overlay::state` caches and helpers.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::{CachedToolbarLayout, SmartRectCacheKey};

#[test]
fn test_toolbar_layout_cache_hits_and_invalidates_on_generation_or_dims() {
    let cache: CachedToolbarLayout<&'static str, u32> = CachedToolbarLayout::default();
    let calls = std::cell::Cell::new(0u32);

    let fetch = |key: &'static str, w: u32, h: u32, pop: bool, generation: u64| {
        cache.get_or_compute(&key, w, h, pop, generation, || {
            let next = calls.get() + 1;
            calls.set(next);
            next
        })
    };

    // Identical lookup reuses cached value without recomputing.
    assert_eq!(fetch("dp1", 1920, 1080, false, 0), 1);
    assert_eq!(fetch("dp1", 1920, 1080, false, 0), 1);
    assert_eq!(calls.get(), 1);

    // Generation bump invalidates the cache.
    assert_eq!(fetch("dp1", 1920, 1080, false, 1), 2);
    assert_eq!(fetch("dp1", 1920, 1080, false, 1), 2);
    assert_eq!(calls.get(), 2);

    // Popover visibility change invalidates the cache.
    assert_eq!(fetch("dp1", 1920, 1080, true, 1), 3);

    // Viewport dimension change invalidates the cache.
    assert_eq!(fetch("dp1", 2560, 1440, true, 1), 4);

    // Surface key change invalidates the cache.
    assert_eq!(fetch("dp2", 2560, 1440, true, 1), 5);
    assert_eq!(calls.get(), 5);
}

#[test]
fn test_smart_rect_cache_key_distinguishes_gesture_origin_and_settings() {
    let base = SmartRectCacheKey {
        points_len: 2,
        first_bits: Some((10.0f64.to_bits(), 20.0f64.to_bits())),
        last_bits: Some((100.0f64.to_bits(), 200.0f64.to_bits())),
        buf_w: 1920,
        buf_h: 1080,
        min_selection_px: 8,
        lasso_padding: 4,
    };

    let diff_origin = SmartRectCacheKey {
        first_bits: Some((50.0f64.to_bits(), 60.0f64.to_bits())),
        ..base
    };
    let diff_buf = SmartRectCacheKey {
        buf_w: 2560,
        buf_h: 1440,
        ..base
    };
    let diff_min_sel = SmartRectCacheKey {
        min_selection_px: 16,
        ..base
    };
    let diff_padding = SmartRectCacheKey {
        lasso_padding: 12,
        ..base
    };

    assert_ne!(base, diff_origin);
    assert_ne!(base, diff_buf);
    assert_ne!(base, diff_min_sel);
    assert_ne!(base, diff_padding);
}
