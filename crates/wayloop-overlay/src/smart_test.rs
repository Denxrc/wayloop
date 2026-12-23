#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

fn make_frame(w: u32, h: u32, bg: [u8; 4]) -> CapturedFrame {
    let pixels: Vec<u8> = std::iter::repeat_n(bg, (w * h) as usize)
        .flatten()
        .collect();
    CapturedFrame::new(pixels, w, h)
}

fn fill_rect(frame: &mut CapturedFrame, x: u32, y: u32, w: u32, h: u32, color: [u8; 4]) {
    for py in y..(y + h).min(frame.height) {
        for px in x..(x + w).min(frame.width) {
            let idx = ((py * frame.width + px) * 4) as usize;
            frame.rgba[idx..idx + 4].copy_from_slice(&color);
        }
    }
}

#[test]
fn test_smart_snaps_tightly_around_card_on_uniform_background() {
    let mut frame = make_frame(300, 200, [245, 245, 245, 255]);
    // Draw a 60x40 blue card at (120, 80).
    fill_rect(&mut frame, 120, 80, 60, 40, [40, 120, 220, 255]);

    // Sloppy wide circle around the card: bbox (70, 30) to (230, 170) -> 160x140.
    let pts = vec![
        Point::new(70.0, 100.0),
        Point::new(150.0, 30.0),
        Point::new(230.0, 100.0),
        Point::new(150.0, 170.0),
        Point::new(70.0, 100.0),
    ];

    let res =
        analyze_smart_selection(&frame, &pts, (300, 200), 8, 4).expect("smart selection succeeds");
    assert!(res.snapped);
    assert!(!res.is_scribble);
    // Snapped to card (120..180, 80..120) + padding 4 -> (116..184, 76..124).
    assert_eq!(res.rect, CropRect::new(116, 76, 68, 48));
}

#[test]
fn test_smart_expands_slightly_clipped_edge_to_full_object() {
    let mut frame = make_frame(300, 200, [250, 250, 250, 255]);
    // Card at (100, 80), size 80x40 -> right edge is 180.
    fill_rect(&mut frame, 100, 80, 80, 40, [30, 40, 60, 255]);

    // User circle clips off the right 8 px of the card (ends at x=172).
    let pts = vec![
        Point::new(90.0, 70.0),
        Point::new(172.0, 70.0),
        Point::new(172.0, 130.0),
        Point::new(90.0, 130.0),
        Point::new(90.0, 70.0),
    ];

    let res =
        analyze_smart_selection(&frame, &pts, (300, 200), 8, 4).expect("smart expansion succeeds");
    assert!(res.snapped);
    assert!(
        res.rect.x + res.rect.width >= 180,
        "Right edge must expand to cover the full card (got {:?})",
        res.rect
    );
    assert!(res.rect.x <= 100);
}

#[test]
fn test_smart_scribble_underline_captures_text_block() {
    let mut frame = make_frame(300, 200, [255, 255, 255, 255]);
    // Text band at (80, 90), size 100x20.
    fill_rect(&mut frame, 80, 90, 100, 20, [20, 20, 20, 255]);

    // Quick horizontal underline stroke (height 4 px) across the band.
    let pts = vec![
        Point::new(75.0, 102.0),
        Point::new(125.0, 104.0),
        Point::new(185.0, 100.0),
    ];

    let res = analyze_smart_selection(&frame, &pts, (300, 200), 8, 4)
        .expect("scribble selection succeeds");
    assert!(res.is_scribble);
    assert!(res.snapped);
    assert_eq!(res.rect, CropRect::new(76, 86, 108, 28));
}

#[test]
fn test_smart_noisy_photo_falls_back_gracefully_without_mangling() {
    let mut frame = make_frame(200, 200, [0, 0, 0, 255]);
    for y in 0..200u32 {
        for x in 0..200u32 {
            let idx = ((y * 200 + x) * 4) as usize;
            let v = if ((x / 2) + (y / 2)) % 2 == 0 {
                20u8
            } else {
                235u8
            };
            frame.rgba[idx..idx + 4].copy_from_slice(&[v, 255 - v, v, 255]);
        }
    }

    let pts = vec![
        Point::new(40.0, 40.0),
        Point::new(140.0, 40.0),
        Point::new(140.0, 120.0),
        Point::new(40.0, 120.0),
    ];

    let res =
        analyze_smart_selection(&frame, &pts, (200, 200), 8, 4).expect("fallback result returned");
    assert!(!res.snapped);
    assert_eq!(res.rect, CropRect::new(36, 36, 108, 88));
}

#[test]
fn test_smart_ignores_accidental_tiny_click() {
    let frame = make_frame(200, 200, [255, 255, 255, 255]);
    let pts = vec![Point::new(50.0, 50.0), Point::new(53.0, 53.0)];
    assert!(analyze_smart_selection(&frame, &pts, (200, 200), 8, 4).is_none());
}

#[test]
fn test_smart_does_not_runaway_expand_into_large_panel() {
    let mut frame = make_frame(300, 200, [255, 255, 255, 255]);
    // Huge dark bar spanning all the way past the right ROI edge, leaving top/bottom white.
    fill_rect(&mut frame, 100, 90, 200, 20, [30, 30, 30, 255]);

    // Circle sits at x=120..180, y=60..140; right ROI reaches 202 and still hits the bar.
    let pts = vec![
        Point::new(120.0, 60.0),
        Point::new(180.0, 60.0),
        Point::new(180.0, 140.0),
        Point::new(120.0, 140.0),
        Point::new(120.0, 60.0),
    ];

    let res =
        analyze_smart_selection(&frame, &pts, (300, 200), 8, 4).expect("smart result succeeds");
    assert!(res.snapped);
    // Right edge must revert back near 180 + padding (not balloon to ROI edge 202+padding).
    assert!(
        res.rect.x + res.rect.width <= 190,
        "Runaway right edge should have reverted (got {:?})",
        res.rect
    );
}

#[test]
fn test_smart_handles_empty_degenerate_and_non_finite_inputs() {
    let frame = make_frame(200, 200, [255, 255, 255, 255]);
    let valid_pts = vec![
        Point::new(20.0, 20.0),
        Point::new(100.0, 20.0),
        Point::new(100.0, 80.0),
    ];

    assert!(analyze_smart_selection(&frame, &[], (200, 200), 8, 4).is_none());
    assert!(analyze_smart_selection(&frame, &[Point::new(50.0, 50.0)], (200, 200), 8, 4).is_none());
    assert!(
        analyze_smart_selection(
            &frame,
            &[Point::new(f64::NAN, 10.0), Point::new(20.0, f64::INFINITY),],
            (200, 200),
            8,
            4
        )
        .is_none()
    );
    assert!(analyze_smart_selection(&frame, &valid_pts, (0, 0), 8, 4).is_none());
}
