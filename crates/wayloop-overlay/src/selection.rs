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
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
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
}
