#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

fn solid_frame(w: u32, h: u32, rgba: [u8; 4]) -> CapturedFrame {
    let pixels: Vec<u8> = std::iter::repeat_n(rgba, (w * h) as usize)
        .flatten()
        .collect();
    CapturedFrame::new(pixels, w, h)
}

fn pixel_at(frame: &CapturedFrame, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * frame.width + x) * 4) as usize;
    [
        frame.rgba[idx],
        frame.rgba[idx + 1],
        frame.rgba[idx + 2],
        frame.rgba[idx + 3],
    ]
}

#[test]
fn test_logical_rect_drag_normal_shift_ctrl_and_clamp() {
    let bounds = (1000.0, 800.0);

    // Normal drag reversed (bottom-right to top-left).
    let rect = LogicalRect::from_drag(
        (200.0, 200.0),
        (100.0, 150.0),
        InputModifiers::default(),
        bounds,
    );
    assert_eq!(rect.x, 100.0);
    assert_eq!(rect.y, 150.0);
    assert_eq!(rect.width, 100.0);
    assert_eq!(rect.height, 50.0);

    // Shift locks to 1:1 square using the larger axis delta.
    let sq = LogicalRect::from_drag(
        (100.0, 100.0),
        (220.0, 140.0),
        InputModifiers {
            shift: true,
            ..Default::default()
        },
        bounds,
    );
    assert_eq!(sq.width, 120.0);
    assert_eq!(sq.height, 120.0);

    // Ctrl expands symmetrically around anchor and clamps to bounds.
    let centered = LogicalRect::from_drag(
        (50.0, 50.0),
        (130.0, 80.0),
        InputModifiers {
            ctrl: true,
            ..Default::default()
        },
        bounds,
    );
    assert_eq!(centered.x, 0.0);
    assert_eq!(centered.y, 20.0);
    assert_eq!(centered.width, 130.0);
    assert_eq!(centered.height, 60.0);
}

#[test]
fn test_active_gesture_space_drag_preserves_size_and_clamps() {
    let bounds = (200.0, 200.0);
    let mut g = ActiveGesture::start(CaptureMode::Rect, (20.0, 20.0));
    g.update((70.0, 60.0), InputModifiers::default(), bounds);

    let before = g
        .logical_rect(InputModifiers::default(), bounds)
        .expect("rect exists");
    assert_eq!((before.width, before.height), (50.0, 40.0));

    // Pan by (+50, +30) with Space held.
    g.update(
        (120.0, 90.0),
        InputModifiers {
            space: true,
            ..Default::default()
        },
        bounds,
    );
    let panned = g
        .logical_rect(InputModifiers::default(), bounds)
        .expect("panned rect exists");
    assert_eq!((panned.x, panned.y), (70.0, 50.0));
    assert_eq!((panned.width, panned.height), (50.0, 40.0));

    // Pan far beyond bounds; size must stay preserved and clamped at edge.
    g.update(
        (500.0, 500.0),
        InputModifiers {
            space: true,
            ..Default::default()
        },
        bounds,
    );
    let clamped = g
        .logical_rect(InputModifiers::default(), bounds)
        .expect("clamped rect exists");
    assert_eq!((clamped.x, clamped.y), (150.0, 160.0));
    assert_eq!((clamped.width, clamped.height), (50.0, 40.0));
}

#[test]
fn test_smooth_curve_points_and_small_inputs() {
    let two = vec![Point::new(0.0, 0.0), Point::new(10.0, 10.0)];
    assert_eq!(smooth_curve_points(&two, 2), two);

    let tri = vec![
        Point::new(0.0, 0.0),
        Point::new(50.0, 0.0),
        Point::new(50.0, 50.0),
    ];
    assert_eq!(smooth_curve_points(&tri, 0), tri);
    let smoothed = smooth_curve_points(&tri, 1);
    assert!(smoothed.len() > tri.len());
    assert_eq!(smoothed.first(), Some(&tri[0]));
    assert_eq!(smoothed.last(), Some(&tri[2]));
}

#[test]
fn test_extract_masked_crop_rejects_accidental_click_below_min_px() {
    let frame = solid_frame(200, 200, [10, 20, 30, 255]);
    let mut g = ActiveGesture::start(CaptureMode::Rect, (50.0, 50.0));
    g.update((54.0, 54.0), InputModifiers::default(), (200.0, 200.0));

    let res = extract_masked_crop(
        &frame,
        CaptureMode::Rect,
        (200, 200),
        &g,
        InputModifiers::default(),
        8,
        4,
        12,
    )
    .expect("no error");
    assert!(res.is_none());
}

#[test]
fn test_extract_masked_crop_rect_and_lasso_padding() {
    let frame = solid_frame(200, 200, [100, 150, 200, 255]);

    // Rect at 1.5x HiDPI (logical 100x100 -> physical 200x200).
    let mut rect_g = ActiveGesture::start(CaptureMode::Rect, (10.0, 10.0));
    rect_g.update((30.0, 40.0), InputModifiers::default(), (100.0, 100.0));
    let cropped = extract_masked_crop(
        &frame,
        CaptureMode::Rect,
        (100, 100),
        &rect_g,
        InputModifiers::default(),
        8,
        4,
        12,
    )
    .expect("rect crop ok")
    .expect("rect crop some");
    assert_eq!((cropped.width, cropped.height), (40, 60));

    // Lasso applies padding and clamps at screen edges.
    let mut lasso_g = ActiveGesture::start(CaptureMode::Lasso, (2.0, 2.0));
    lasso_g.update((20.0, 2.0), InputModifiers::default(), (100.0, 100.0));
    lasso_g.update((20.0, 20.0), InputModifiers::default(), (100.0, 100.0));
    let lasso_crop = extract_masked_crop(
        &frame,
        CaptureMode::Lasso,
        (100, 100),
        &lasso_g,
        InputModifiers::default(),
        8,
        4,
        12,
    )
    .expect("lasso crop ok")
    .expect("lasso crop some");
    // Logical bbox is (2, 2, 18x18) -> physical (4, 4, 36x36) -> padded by 8 -> (0, 0, 48x48).
    assert_eq!((lasso_crop.width, lasso_crop.height), (48, 48));
}

#[test]
fn test_extract_masked_crop_ellipse_and_rounded_have_transparent_corners_and_opaque_center() {
    let frame = solid_frame(200, 200, [200, 100, 50, 255]);
    let mut g = ActiveGesture::start(CaptureMode::Ellipse, (20.0, 20.0));
    g.update((120.0, 120.0), InputModifiers::default(), (200.0, 200.0));

    let ellipse = extract_masked_crop(
        &frame,
        CaptureMode::Ellipse,
        (200, 200),
        &g,
        InputModifiers::default(),
        8,
        4,
        24,
    )
    .expect("ellipse ok")
    .expect("ellipse some");
    assert_eq!(pixel_at(&ellipse, 0, 0)[3], 0);
    assert_eq!(pixel_at(&ellipse, 50, 50), [200, 100, 50, 255]);

    let mut rg = ActiveGesture::start(CaptureMode::Rounded, (20.0, 20.0));
    rg.update((120.0, 120.0), InputModifiers::default(), (200.0, 200.0));
    let rounded = extract_masked_crop(
        &frame,
        CaptureMode::Rounded,
        (200, 200),
        &rg,
        InputModifiers::default(),
        8,
        4,
        24,
    )
    .expect("rounded ok")
    .expect("rounded some");
    assert_eq!(pixel_at(&rounded, 0, 0)[3], 0);
    assert_eq!(pixel_at(&rounded, 50, 50), [200, 100, 50, 255]);
}

#[test]
fn test_extract_masked_crop_cutout_masks_outside_polygon_transparent() {
    let frame = solid_frame(200, 200, [50, 180, 90, 255]);
    // Diamond centered at (100, 100): corners of bbox must be transparent, center opaque.
    let mut g = ActiveGesture::start(CaptureMode::Cutout, (100.0, 50.0));
    g.update((150.0, 100.0), InputModifiers::default(), (200.0, 200.0));
    g.update((100.0, 150.0), InputModifiers::default(), (200.0, 200.0));
    g.update((50.0, 100.0), InputModifiers::default(), (200.0, 200.0));

    let cutout = extract_masked_crop(
        &frame,
        CaptureMode::Cutout,
        (200, 200),
        &g,
        InputModifiers::default(),
        8,
        0,
        12,
    )
    .expect("cutout ok")
    .expect("cutout some");

    assert_eq!(pixel_at(&cutout, 0, 0)[3], 0);
    assert_eq!(pixel_at(&cutout, cutout.width - 1, cutout.height - 1)[3], 0);
    assert_eq!(
        pixel_at(&cutout, cutout.width / 2, cutout.height / 2),
        [50, 180, 90, 255]
    );
}

#[test]
fn test_extract_masked_crop_smart_mode() {
    let mut frame = solid_frame(300, 200, [255, 255, 255, 255]);
    // Draw a 60x30 dark text band at (100, 85).
    for y in 85..115u32 {
        for x in 100..160u32 {
            let idx = ((y * 300 + x) * 4) as usize;
            frame.rgba[idx..idx + 4].copy_from_slice(&[20, 20, 20, 255]);
        }
    }

    // Thin horizontal underline (height = 2 px < min_selection_px = 8) still works in Smart mode.
    let mut g = ActiveGesture::start(CaptureMode::Smart, (95.0, 100.0));
    g.update((165.0, 102.0), InputModifiers::default(), (300.0, 200.0));

    let crop = extract_masked_crop(
        &frame,
        CaptureMode::Smart,
        (300, 200),
        &g,
        InputModifiers::default(),
        8,
        4,
        12,
    )
    .expect("smart crop ok")
    .expect("smart crop must not be rejected as tiny click");

    assert_eq!((crop.width, crop.height), (68, 38));
}

#[test]
fn test_extract_masked_crop_edge_cases() {
    let frame = solid_frame(120, 80, [12, 34, 56, 255]);

    // Full mode returns an exact copy of the full frame.
    let full_g = ActiveGesture::start(CaptureMode::Full, (0.0, 0.0));
    let full_crop = extract_masked_crop(
        &frame,
        CaptureMode::Full,
        (120, 80),
        &full_g,
        InputModifiers::default(),
        8,
        4,
        12,
    )
    .expect("full crop ok")
    .expect("full crop some");
    assert_eq!(
        (full_crop.width, full_crop.height),
        (frame.width, frame.height)
    );
    assert_eq!(full_crop.rgba, frame.rgba);

    // Shift + Ctrl combined yields a centered 1:1 square.
    let sq_centered = LogicalRect::from_drag(
        (200.0, 200.0),
        (260.0, 220.0),
        InputModifiers {
            shift: true,
            ctrl: true,
            ..Default::default()
        },
        (500.0, 500.0),
    );
    assert_eq!(sq_centered.x, 140.0);
    assert_eq!(sq_centered.y, 140.0);
    assert_eq!(sq_centered.width, 120.0);
    assert_eq!(sq_centered.height, 120.0);

    // Single-point cutout returns Ok(None) without panicking.
    let single_cutout = ActiveGesture::start(CaptureMode::Cutout, (10.0, 10.0));
    let single_res = extract_masked_crop(
        &frame,
        CaptureMode::Cutout,
        (120, 80),
        &single_cutout,
        InputModifiers::default(),
        8,
        0,
        12,
    )
    .expect("single-point cutout no error");
    assert!(single_res.is_none());

    // Two-point cutout currently passes build_curve_path (len >= 2) with zero enclosed area.
    let mut short_cutout = ActiveGesture::start(CaptureMode::Cutout, (10.0, 10.0));
    short_cutout.update((40.0, 40.0), InputModifiers::default(), (120.0, 80.0));
    let cutout_res = extract_masked_crop(
        &frame,
        CaptureMode::Cutout,
        (120, 80),
        &short_cutout,
        InputModifiers::default(),
        8,
        0,
        12,
    )
    .expect("2-point cutout no error");
    if let Some(crop) = cutout_res {
        assert!(crop.rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 0));
    }

    // Zero logical size does not panic.
    let mut rect_g = ActiveGesture::start(CaptureMode::Rect, (10.0, 10.0));
    rect_g.update((50.0, 50.0), InputModifiers::default(), (120.0, 80.0));
    let _ = extract_masked_crop(
        &frame,
        CaptureMode::Rect,
        (0, 0),
        &rect_g,
        InputModifiers::default(),
        8,
        4,
        12,
    );
}
