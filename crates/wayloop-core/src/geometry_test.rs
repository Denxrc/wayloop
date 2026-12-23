#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn test_bounding_box_empty() {
    assert_eq!(bounding_box_from_points(&[]), None);
}

#[test]
fn test_bounding_box_calculation() {
    let points = [
        Point::new(10.2, 20.7),
        Point::new(100.5, 50.1),
        Point::new(50.0, 150.9),
    ];

    let rect =
        bounding_box_from_points(&points).expect("Bounding box must be calculated successfully");
    assert_eq!(rect.x, 10);
    assert_eq!(rect.y, 20);
    assert_eq!(rect.width, 91);
    assert_eq!(rect.height, 131);
}

#[test]
fn test_min_selection_px() {
    let rect = CropRect::new(0, 0, 7, 100);
    assert!(!rect.is_valid(8));

    let rect_valid = CropRect::new(0, 0, 8, 8);
    assert!(rect_valid.is_valid(8));
}

#[test]
fn test_apply_padding_and_clamp() {
    let screen = Dimensions::new(1920, 1080);
    let rect = CropRect::new(2, 2, 50, 50);
    let padded = rect.apply_padding_and_clamp(4, screen);

    // x and y saturate to 0
    assert_eq!(padded.x, 0);
    assert_eq!(padded.y, 0);
    assert_eq!(padded.width, 56);
    assert_eq!(padded.height, 56);

    // Bottom right corner
    let corner_rect = CropRect::new(1900, 1060, 20, 20);
    let corner_padded = corner_rect.apply_padding_and_clamp(10, screen);
    assert_eq!(corner_padded.x, 1890);
    assert_eq!(corner_padded.y, 1050);
    assert_eq!(corner_padded.width, 30); // 1920 - 1890 = 30
    assert_eq!(corner_padded.height, 30); // 1080 - 1050 = 30
}

#[test]
fn test_hidpi_scale() {
    let rect = CropRect::new(10, 20, 100, 200);
    let scaled = rect.to_physical(1.5);
    assert_eq!(scaled.x, 15);
    assert_eq!(scaled.y, 30);
    assert_eq!(scaled.width, 150);
    assert_eq!(scaled.height, 300);

    // Non-positive and non-finite scale factors fall back to 1.0.
    assert_eq!(rect.to_physical(0.0), rect);
    assert_eq!(rect.to_physical(-1.5), rect);
    assert_eq!(rect.to_physical(f64::NAN), rect);
    assert_eq!(rect.to_physical(f64::INFINITY), rect);
    assert_eq!(rect.to_physical(f64::NEG_INFINITY), rect);
}

#[test]
fn test_toolbar_position_clamp() {
    let screen = Dimensions::new(1920, 1080);
    let toolbar = Dimensions::new(200, 40);

    // TopCenter preset
    let (x, y) = compute_toolbar_position(
        &ToolbarPosition::Preset(ToolbarPreset::TopCenter),
        16,
        toolbar,
        screen,
    );
    assert_eq!(x, (1920 - 200) / 2);
    assert_eq!(y, 16);

    // Exact coordinates exceeding screen bounds (clamp must engage)
    let (cx, cy) = compute_toolbar_position(
        &ToolbarPosition::Exact { x: 2500, y: -50 },
        16,
        toolbar,
        screen,
    );
    assert_eq!(cx, 1920 - 200);
    assert_eq!(cy, 0);
}

#[test]
fn test_toolbar_position_all_presets_and_oversized_toolbar() {
    let screen = Dimensions::new(1000, 600);
    let toolbar = Dimensions::new(200, 40);
    let margin = 10;

    assert_eq!(
        compute_toolbar_position(
            &ToolbarPosition::Preset(ToolbarPreset::TopLeft),
            margin,
            toolbar,
            screen,
        ),
        (10, 10)
    );
    assert_eq!(
        compute_toolbar_position(
            &ToolbarPosition::Preset(ToolbarPreset::TopCenter),
            margin,
            toolbar,
            screen,
        ),
        (400, 10)
    );
    assert_eq!(
        compute_toolbar_position(
            &ToolbarPosition::Preset(ToolbarPreset::TopRight),
            margin,
            toolbar,
            screen,
        ),
        (790, 10)
    );
    assert_eq!(
        compute_toolbar_position(
            &ToolbarPosition::Preset(ToolbarPreset::BottomLeft),
            margin,
            toolbar,
            screen,
        ),
        (10, 550)
    );
    assert_eq!(
        compute_toolbar_position(
            &ToolbarPosition::Preset(ToolbarPreset::BottomCenter),
            margin,
            toolbar,
            screen,
        ),
        (400, 550)
    );
    assert_eq!(
        compute_toolbar_position(
            &ToolbarPosition::Preset(ToolbarPreset::BottomRight),
            margin,
            toolbar,
            screen,
        ),
        (790, 550)
    );

    // Negative margin clamps to 0.
    assert_eq!(
        compute_toolbar_position(
            &ToolbarPosition::Preset(ToolbarPreset::TopLeft),
            -20,
            toolbar,
            screen,
        ),
        (0, 0)
    );

    // Toolbar larger than screen clamps cleanly to (0, 0).
    assert_eq!(
        compute_toolbar_position(
            &ToolbarPosition::Preset(ToolbarPreset::BottomRight),
            12,
            Dimensions::new(500, 100),
            Dimensions::new(300, 50),
        ),
        (0, 0)
    );
}

#[test]
fn test_bounding_box_negative_and_non_finite_points() {
    // Crossing negative into positive origin must clamp start to 0 and keep right edge at 10, 15
    let crossing = [Point::new(-10.0, -5.0), Point::new(10.0, 15.0)];
    let rect = bounding_box_from_points(&crossing).expect("crossing points");
    assert_eq!(rect, CropRect::new(0, 0, 10, 15));

    // All negative points clamp cleanly to 0x0
    let all_neg = [Point::new(-50.0, -50.0), Point::new(-10.0, -10.0)];
    let neg_rect = bounding_box_from_points(&all_neg).expect("all negative points");
    assert_eq!(neg_rect, CropRect::new(0, 0, 0, 0));

    // Non-finite points are skipped; all non-finite yields None
    assert_eq!(
        bounding_box_from_points(&[Point::new(f64::NAN, 1.0), Point::new(2.0, f64::INFINITY)]),
        None
    );

    let mixed = [
        Point::new(f64::NAN, f64::NEG_INFINITY),
        Point::new(5.0, 10.0),
        Point::new(25.0, 30.0),
    ];
    assert_eq!(
        bounding_box_from_points(&mixed),
        Some(CropRect::new(5, 10, 20, 20))
    );
}

#[test]
fn test_apply_padding_and_clamp_saturates_u32_max() {
    let screen = Dimensions::new(1920, 1080);
    let rect = CropRect::new(u32::MAX - 5, u32::MAX - 5, 100, 100);
    let padded = rect.apply_padding_and_clamp(50, screen);
    assert_eq!(padded.x, u32::MAX - 55);
    assert_eq!(padded.y, u32::MAX - 55);
    assert_eq!(padded.width, 0);
    assert_eq!(padded.height, 0);
}
