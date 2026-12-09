//! Geometric calculations, lasso curve processing, and interface positioning.

use crate::config::{ToolbarPosition, ToolbarPreset};
use serde::{Deserialize, Serialize};

/// Two-dimensional point in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
}

impl Point {
    /// Creates a new point.
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// Area or screen dimensions in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dimensions {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl Dimensions {
    /// Creates a new dimensions struct.
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

/// Rectangular crop area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CropRect {
    /// Starting X coordinate.
    pub x: u32,
    /// Starting Y coordinate.
    pub y: u32,
    /// Crop width.
    pub width: u32,
    /// Crop height.
    pub height: u32,
}

impl CropRect {
    /// Creates a new crop rectangle.
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Checks if the selection satisfies the minimum accidental click threshold.
    pub fn is_valid(&self, min_selection_px: u32) -> bool {
        self.width >= min_selection_px && self.height >= min_selection_px
    }

    /// Applies lasso padding with clamping against screen boundaries.
    pub fn apply_padding_and_clamp(&self, padding: u32, screen: Dimensions) -> Self {
        let x = self.x.saturating_sub(padding);
        let y = self.y.saturating_sub(padding);

        let max_x = self
            .x
            .saturating_add(self.width)
            .saturating_add(padding)
            .min(screen.width);
        let max_y = self
            .y
            .saturating_add(self.height)
            .saturating_add(padding)
            .min(screen.height);

        let width = max_x.saturating_sub(x);
        let height = max_y.saturating_sub(y);

        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Scales logical coordinates to physical pixels using HiDPI scale factor.
    pub fn to_physical(&self, scale_factor: f64) -> Self {
        let factor = if scale_factor <= 0.0 {
            1.0
        } else {
            scale_factor
        };
        Self {
            x: (self.x as f64 * factor).round() as u32,
            y: (self.y as f64 * factor).round() as u32,
            width: (self.width as f64 * factor).round() as u32,
            height: (self.height as f64 * factor).round() as u32,
        }
    }
}

/// Computes the minimal bounding box around a set of curve points.
pub fn bounding_box_from_points(points: &[Point]) -> Option<CropRect> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut found = false;

    for pt in points {
        if !pt.x.is_finite() || !pt.y.is_finite() {
            continue;
        }
        found = true;
        min_x = min_x.min(pt.x);
        min_y = min_y.min(pt.y);
        max_x = max_x.max(pt.x);
        max_y = max_y.max(pt.y);
    }

    if !found {
        return None;
    }

    let x0 = min_x.max(0.0).floor() as u32;
    let y0 = min_y.max(0.0).floor() as u32;
    let x1 = max_x.max(0.0).ceil() as u32;
    let y1 = max_y.max(0.0).ceil() as u32;

    Some(CropRect::new(
        x0,
        y0,
        x1.saturating_sub(x0),
        y1.saturating_sub(y0),
    ))
}

/// Computes toolbar screen coordinates with automatic clamping within display bounds.
pub fn compute_toolbar_position(
    position: &ToolbarPosition,
    margin: i32,
    toolbar_size: Dimensions,
    screen: Dimensions,
) -> (i32, i32) {
    let margin = margin.max(0);
    let tb_width = i32::try_from(toolbar_size.width).unwrap_or(i32::MAX);
    let tb_height = i32::try_from(toolbar_size.height).unwrap_or(i32::MAX);
    let screen_w = i32::try_from(screen.width).unwrap_or(i32::MAX);
    let screen_h = i32::try_from(screen.height).unwrap_or(i32::MAX);

    let (raw_x, raw_y) = match position {
        ToolbarPosition::Preset(preset) => match preset {
            ToolbarPreset::TopCenter => ((screen_w.saturating_sub(tb_width)) / 2, margin),
            ToolbarPreset::TopLeft => (margin, margin),
            ToolbarPreset::TopRight => (
                screen_w.saturating_sub(tb_width).saturating_sub(margin),
                margin,
            ),
            ToolbarPreset::BottomCenter => (
                (screen_w.saturating_sub(tb_width)) / 2,
                screen_h.saturating_sub(tb_height).saturating_sub(margin),
            ),
            ToolbarPreset::BottomLeft => (
                margin,
                screen_h.saturating_sub(tb_height).saturating_sub(margin),
            ),
            ToolbarPreset::BottomRight => (
                screen_w.saturating_sub(tb_width).saturating_sub(margin),
                screen_h.saturating_sub(tb_height).saturating_sub(margin),
            ),
        },
        ToolbarPosition::Exact { x, y } => (*x, *y),
    };

    // Clamp coordinates so the capsule never extends outside the screen
    let max_x = screen_w.saturating_sub(tb_width).max(0);
    let max_y = screen_h.saturating_sub(tb_height).max(0);

    let clamped_x = raw_x.clamp(0, max_x);
    let clamped_y = raw_y.clamp(0, max_y);

    (clamped_x, clamped_y)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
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

        let rect = bounding_box_from_points(&points)
            .expect("Bounding box must be calculated successfully");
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
}
