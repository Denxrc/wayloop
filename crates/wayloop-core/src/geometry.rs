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
        let factor = if !scale_factor.is_finite() || scale_factor <= 0.0 {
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
#[path = "geometry_test.rs"]
mod tests;
