//! Selection geometry, drag modifiers, curve smoothing, and alpha-masked CPU cropping.

use crate::error::{OverlayError, OverlayResult};
use tiny_skia::{FillRule, Mask, Path, PathBuilder, Rect, Transform};
use wayloop_capture::CapturedFrame;
use wayloop_core::{CaptureMode, CropRect, Point, bounding_box_from_points};

/// Active keyboard modifiers influencing interactive selection geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputModifiers {
    /// Locks rectangle/ellipse aspect ratio to `1:1` (square / circle).
    pub shift: bool,
    /// Expands rectangle/ellipse symmetrically from the initial drag anchor.
    pub ctrl: bool,
    /// Repositions the existing drag selection while preserving its size.
    pub space: bool,
}

/// Floating-point selection rectangle in surface-local logical coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalRect {
    /// Left X coordinate.
    pub x: f64,
    /// Top Y coordinate.
    pub y: f64,
    /// Selection width.
    pub width: f64,
    /// Selection height.
    pub height: f64,
}

impl LogicalRect {
    /// Builds a clamped logical selection rectangle from drag anchor and current pointer position.
    pub fn from_drag(
        anchor: (f64, f64),
        current: (f64, f64),
        modifiers: InputModifiers,
        bounds: (f64, f64),
    ) -> Self {
        let max_w = bounds.0.max(0.0);
        let max_h = bounds.1.max(0.0);
        let ax = anchor.0.clamp(0.0, max_w);
        let ay = anchor.1.clamp(0.0, max_h);

        let mut dx = current.0 - ax;
        let mut dy = current.1 - ay;

        if modifiers.shift {
            let side = dx.abs().max(dy.abs());
            let sx = if dx < 0.0 { -1.0 } else { 1.0 };
            let sy = if dy < 0.0 { -1.0 } else { 1.0 };
            dx = side * sx;
            dy = side * sy;
        }

        let (raw_x0, raw_x1, raw_y0, raw_y1) = if modifiers.ctrl {
            let hx = dx.abs();
            let hy = dy.abs();
            (ax - hx, ax + hx, ay - hy, ay + hy)
        } else {
            let x1 = ax + dx;
            let y1 = ay + dy;
            (ax.min(x1), ax.max(x1), ay.min(y1), ay.max(y1))
        };

        let x0 = raw_x0.clamp(0.0, max_w);
        let y0 = raw_y0.clamp(0.0, max_h);
        let x1 = raw_x1.clamp(0.0, max_w);
        let y1 = raw_y1.clamp(0.0, max_h);

        Self {
            x: x0,
            y: y0,
            width: (x1 - x0).max(0.0),
            height: (y1 - y0).max(0.0),
        }
    }

    /// Converts this logical rectangle into an integer `CropRect` (floor origin, ceil far edge).
    pub fn to_crop_rect(self) -> CropRect {
        let x0 = self.x.max(0.0).floor() as u32;
        let y0 = self.y.max(0.0).floor() as u32;
        let x1 = (self.x + self.width).max(0.0).ceil() as u32;
        let y1 = (self.y + self.height).max(0.0).ceil() as u32;
        CropRect::new(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
    }

    /// Maps this logical rectangle into physical pixels clamped strictly inside `physical_bounds`.
    pub fn to_physical_crop(
        self,
        logical_bounds: (u32, u32),
        physical_bounds: (u32, u32),
    ) -> CropRect {
        let lw = f64::from(logical_bounds.0.max(1));
        let lh = f64::from(logical_bounds.1.max(1));
        let pw = f64::from(physical_bounds.0);
        let ph = f64::from(physical_bounds.1);

        let sx = pw / lw;
        let sy = ph / lh;

        let x0 = (self.x * sx).floor().clamp(0.0, pw) as u32;
        let y0 = (self.y * sy).floor().clamp(0.0, ph) as u32;
        let x1 = ((self.x + self.width) * sx).ceil().clamp(0.0, pw) as u32;
        let y1 = ((self.y + self.height) * sy).ceil().clamp(0.0, ph) as u32;

        let width = x1
            .saturating_sub(x0)
            .min(physical_bounds.0.saturating_sub(x0));
        let height = y1
            .saturating_sub(y0)
            .min(physical_bounds.1.saturating_sub(y0));
        CropRect::new(x0, y0, width, height)
    }
}

/// Active mouse drag gesture on a single output surface.
#[derive(Debug, Clone)]
pub struct ActiveGesture {
    /// Selection mode active when the gesture started.
    pub mode: CaptureMode,
    /// Initial pointer position where LMB was pressed.
    pub anchor: (f64, f64),
    /// Latest effective drag endpoint.
    pub current: (f64, f64),
    /// Last raw pointer coordinates (used for `Space` pan deltas).
    pub last_pointer: (f64, f64),
    /// Captured freeform curve points (used by `Lasso` and `Cutout`).
    pub points: Vec<Point>,
}

impl ActiveGesture {
    /// Starts a new selection gesture at `pos`.
    pub fn start(mode: CaptureMode, pos: (f64, f64)) -> Self {
        let points = match mode {
            CaptureMode::Lasso | CaptureMode::Smart | CaptureMode::Cutout => {
                vec![Point::new(pos.0, pos.1)]
            }
            CaptureMode::Rect | CaptureMode::Rounded | CaptureMode::Ellipse | CaptureMode::Full => {
                Vec::new()
            }
        };
        Self {
            mode,
            anchor: pos,
            current: pos,
            last_pointer: pos,
            points,
        }
    }

    /// Updates the gesture with a new pointer position, applying `Space` panning when active.
    pub fn update(&mut self, pos: (f64, f64), modifiers: InputModifiers, bounds: (f64, f64)) {
        match self.mode {
            CaptureMode::Rect | CaptureMode::Rounded | CaptureMode::Ellipse => {
                if modifiers.space {
                    let dx = pos.0 - self.last_pointer.0;
                    let dy = pos.1 - self.last_pointer.1;
                    self.shift_drag_clamped(dx, dy, bounds);
                } else {
                    self.current = (pos.0.clamp(0.0, bounds.0), pos.1.clamp(0.0, bounds.1));
                }
            }
            CaptureMode::Lasso | CaptureMode::Smart | CaptureMode::Cutout => {
                let clamped_x = pos.0.clamp(0.0, bounds.0);
                let clamped_y = pos.1.clamp(0.0, bounds.1);
                let should_push = match self.points.last() {
                    Some(last) => {
                        let dx = clamped_x - last.x;
                        let dy = clamped_y - last.y;
                        (dx * dx + dy * dy) >= 4.0
                    }
                    None => true,
                };
                if should_push {
                    self.points.push(Point::new(clamped_x, clamped_y));
                }
                self.current = (clamped_x, clamped_y);
            }
            CaptureMode::Full => {
                self.current = pos;
            }
        }
        self.last_pointer = pos;
    }

    fn shift_drag_clamped(&mut self, dx: f64, dy: f64, bounds: (f64, f64)) {
        let min_x = self.anchor.0.min(self.current.0);
        let max_x = self.anchor.0.max(self.current.0);
        let min_y = self.anchor.1.min(self.current.1);
        let max_y = self.anchor.1.max(self.current.1);

        let allowed_dx = dx.clamp(-min_x, (bounds.0 - max_x).max(0.0));
        let allowed_dy = dy.clamp(-min_y, (bounds.1 - max_y).max(0.0));

        self.anchor.0 += allowed_dx;
        self.current.0 += allowed_dx;
        self.anchor.1 += allowed_dy;
        self.current.1 += allowed_dy;
    }

    /// Computes the current logical selection bounding box for rendering and validation.
    pub fn logical_rect(
        &self,
        modifiers: InputModifiers,
        bounds: (f64, f64),
    ) -> Option<LogicalRect> {
        match self.mode {
            CaptureMode::Rect | CaptureMode::Rounded | CaptureMode::Ellipse => Some(
                LogicalRect::from_drag(self.anchor, self.current, modifiers, bounds),
            ),
            CaptureMode::Lasso | CaptureMode::Smart | CaptureMode::Cutout => {
                let rect = bounding_box_from_points(&self.points)?;
                Some(LogicalRect {
                    x: f64::from(rect.x),
                    y: f64::from(rect.y),
                    width: f64::from(rect.width),
                    height: f64::from(rect.height),
                })
            }
            CaptureMode::Full => Some(LogicalRect {
                x: 0.0,
                y: 0.0,
                width: bounds.0.max(0.0),
                height: bounds.1.max(0.0),
            }),
        }
    }
}

/// Applies Chaikin corner-cutting smoothing to a freeform curve.
pub fn smooth_curve_points(points: &[Point], iterations: usize) -> Vec<Point> {
    if points.len() < 3 || iterations == 0 {
        return points.to_vec();
    }

    let mut current = points.to_vec();
    for _ in 0..iterations {
        let mut next = Vec::with_capacity(current.len() * 2);
        next.push(current[0]);
        for pair in current.windows(2) {
            let p0 = pair[0];
            let p1 = pair[1];
            next.push(Point::new(
                0.75 * p0.x + 0.25 * p1.x,
                0.75 * p0.y + 0.25 * p1.y,
            ));
            next.push(Point::new(
                0.25 * p0.x + 0.75 * p1.x,
                0.25 * p0.y + 0.75 * p1.y,
            ));
        }
        if let Some(&last) = current.last() {
            next.push(last);
        }
        current = next;
    }

    current
}

/// Builds a clockwise rounded-rectangle `tiny-skia` path using cubic Bezier corner arcs.
pub fn build_rounded_rect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = radius.max(0.0).min(w * 0.5).min(h * 0.5);
    if r <= 0.01 {
        return Some(PathBuilder::from_rect(Rect::from_xywh(x, y, w, h)?));
    }

    // Standard cubic Bezier approximation constant for a quarter circle.
    let k = 0.552_284_8 * r;
    let x1 = x + w;
    let y1 = y + h;

    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x1 - r, y);
    pb.cubic_to(x1 - r + k, y, x1, y + r - k, x1, y + r);
    pb.line_to(x1, y1 - r);
    pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    pb.line_to(x + r, y1);
    pb.cubic_to(x + r - k, y1, x, y1 - r + k, x, y1 - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Builds an elliptical `tiny-skia` path inscribed in `(x, y, w, h)`.
pub fn build_ellipse_path(x: f32, y: f32, w: f32, h: f32) -> Option<Path> {
    PathBuilder::from_oval(Rect::from_xywh(x, y, w, h)?)
}

/// Builds an open or closed polyline `tiny-skia` path from `(x, y)` vertices.
pub fn build_curve_path(points: &[(f32, f32)], closed: bool) -> Option<Path> {
    let &(first_x, first_y) = points.first()?;
    if points.len() < 2 {
        return None;
    }

    let mut pb = PathBuilder::new();
    pb.move_to(first_x, first_y);
    for &(px, py) in &points[1..] {
        pb.line_to(px, py);
    }
    if closed {
        pb.close();
    }
    pb.finish()
}

/// Applies an anti-aliased `tiny-skia::Mask` directly onto straight RGBA8 pixels in place.
pub fn apply_alpha_mask_to_straight_rgba(rgba: &mut [u8], mask: &Mask) {
    let mask_data = mask.data();
    let (pixels, _) = rgba.as_chunks_mut::<4>();
    for (px, &mask_a) in pixels.iter_mut().zip(mask_data.iter()) {
        if mask_a == 255 {
            continue;
        }
        if mask_a == 0 {
            *px = [0, 0, 0, 0];
        } else {
            px[3] = ((u16::from(px[3]) * u16::from(mask_a) + 127) / 255) as u8;
        }
    }
}

/// Extracts a cropped (and optionally alpha-masked) `CapturedFrame` from a completed gesture.
/// Returns `Ok(None)` when the selection is smaller than `min_selection_px`.
#[allow(clippy::too_many_arguments)]
pub fn extract_masked_crop(
    frame: &CapturedFrame,
    mode: CaptureMode,
    logical_bounds: (u32, u32),
    gesture: &ActiveGesture,
    modifiers: InputModifiers,
    min_selection_px: u32,
    lasso_padding: u32,
    corner_radius_logical: u32,
) -> OverlayResult<Option<CapturedFrame>> {
    if mode == CaptureMode::Full {
        return Ok(Some(frame.clone()));
    }

    // Handle Smart before the generic bbox height check so thin horizontal underlines still trigger.
    if mode == CaptureMode::Smart {
        let Some(res) = crate::smart::analyze_smart_selection(
            frame,
            &gesture.points,
            logical_bounds,
            min_selection_px,
            lasso_padding,
        ) else {
            return Ok(None);
        };
        return Ok(Some(frame.crop(&res.rect)?));
    }

    let bounds_f = (f64::from(logical_bounds.0), f64::from(logical_bounds.1));
    let Some(logical_rect) = gesture.logical_rect(modifiers, bounds_f) else {
        return Ok(None);
    };

    if !logical_rect.to_crop_rect().is_valid(min_selection_px) {
        return Ok(None);
    }

    let phys_bounds = (frame.width, frame.height);
    let phys_rect = logical_rect.to_physical_crop(logical_bounds, phys_bounds);
    if phys_rect.width == 0 || phys_rect.height == 0 {
        return Ok(None);
    }

    let sx = f64::from(frame.width) / f64::from(logical_bounds.0.max(1));
    let sy = f64::from(frame.height) / f64::from(logical_bounds.1.max(1));
    let avg_scale = ((sx + sy) * 0.5).max(0.01);
    let phys_padding = (f64::from(lasso_padding) * avg_scale).round() as u32;
    let screen_dims = wayloop_core::Dimensions::new(frame.width, frame.height);

    match mode {
        CaptureMode::Rect => Ok(Some(frame.crop(&phys_rect)?)),
        CaptureMode::Lasso => {
            let padded = phys_rect.apply_padding_and_clamp(phys_padding, screen_dims);
            if padded.width == 0 || padded.height == 0 {
                return Ok(None);
            }
            Ok(Some(frame.crop(&padded)?))
        }
        CaptureMode::Rounded => {
            let mut crop = frame.crop(&phys_rect)?;
            let mut mask = Mask::new(crop.width, crop.height)
                .ok_or_else(|| OverlayError::Render("Failed to allocate rounded mask".into()))?;
            let radius_px = (f64::from(corner_radius_logical) * avg_scale) as f32;
            if let Some(path) =
                build_rounded_rect_path(0.0, 0.0, crop.width as f32, crop.height as f32, radius_px)
            {
                mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
                apply_alpha_mask_to_straight_rgba(&mut crop.rgba, &mask);
            }
            Ok(Some(crop))
        }
        CaptureMode::Ellipse => {
            let mut crop = frame.crop(&phys_rect)?;
            let mut mask = Mask::new(crop.width, crop.height)
                .ok_or_else(|| OverlayError::Render("Failed to allocate ellipse mask".into()))?;
            if let Some(path) = build_ellipse_path(0.0, 0.0, crop.width as f32, crop.height as f32)
            {
                mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
                apply_alpha_mask_to_straight_rgba(&mut crop.rgba, &mask);
            }
            Ok(Some(crop))
        }
        CaptureMode::Cutout => {
            if gesture.points.len() < 3 {
                return Ok(None);
            }
            let padded = phys_rect.apply_padding_and_clamp(phys_padding, screen_dims);
            if padded.width == 0 || padded.height == 0 {
                return Ok(None);
            }
            let mut crop = frame.crop(&padded)?;
            let mut mask = Mask::new(crop.width, crop.height)
                .ok_or_else(|| OverlayError::Render("Failed to allocate cutout mask".into()))?;

            let smoothed = smooth_curve_points(&gesture.points, 2);
            let local_pts: Vec<(f32, f32)> = smoothed
                .into_iter()
                .map(|pt| {
                    (
                        (pt.x * sx - f64::from(padded.x)) as f32,
                        (pt.y * sy - f64::from(padded.y)) as f32,
                    )
                })
                .collect();

            let Some(path) = build_curve_path(&local_pts, true) else {
                return Ok(None);
            };
            mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
            apply_alpha_mask_to_straight_rgba(&mut crop.rgba, &mask);
            Ok(Some(crop))
        }
        CaptureMode::Full | CaptureMode::Smart => Ok(Some(frame.clone())),
    }
}

#[cfg(test)]
#[path = "selection_test.rs"]
mod tests;
