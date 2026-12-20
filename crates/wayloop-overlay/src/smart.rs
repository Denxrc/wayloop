//! Pure-CPU Circle-to-Search smart selection engine.
//!
//! Analyzes freeform circles and horizontal underlines directly against the captured RGBA8
//! frame buffer in a few milliseconds without GPU contexts or ML models.

use wayloop_capture::CapturedFrame;
use wayloop_core::{CropRect, Dimensions, Point, bounding_box_from_points};

/// Output of analyzing a freeform gesture in `CaptureMode::Smart`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmartSelectionResult {
    /// Final physical pixel crop rectangle clamped strictly within the frame.
    pub rect: CropRect,
    /// `true` when content snapping adjusted the box; `false` on graceful fallback.
    pub snapped: bool,
    /// `true` when the gesture was classified as a horizontal underline/scribble.
    pub is_scribble: bool,
}

/// Analyzes a freeform gesture against `frame` and returns a snapped physical crop rectangle.
///
/// Returns `None` for degenerate inputs or accidental tiny clicks below `min_selection_px`.
pub fn analyze_smart_selection(
    frame: &CapturedFrame,
    raw_points: &[Point],
    logical_bounds: (u32, u32),
    min_selection_px: u32,
    lasso_padding: u32,
) -> Option<SmartSelectionResult> {
    if frame.width == 0 || frame.height == 0 || raw_points.len() < 2 {
        return None;
    }

    let expected_len = (frame.width as usize)
        .checked_mul(frame.height as usize)
        .and_then(|px| px.checked_mul(4))?;
    if frame.rgba.len() < expected_len {
        return None;
    }

    let logical_box = bounding_box_from_points(raw_points)?;
    let is_scribble = logical_box.width >= min_selection_px.max(16)
        && (f64::from(logical_box.height))
            < (f64::from(logical_box.width) * 0.28).max(f64::from(min_selection_px))
        && logical_box.height < 40;

    if !is_scribble && !logical_box.is_valid(min_selection_px) {
        return None;
    }

    let sx = f64::from(frame.width) / f64::from(logical_bounds.0.max(1));
    let sy = f64::from(frame.height) / f64::from(logical_bounds.1.max(1));
    let avg_scale = ((sx + sy) * 0.5).max(0.01);
    let screen = Dimensions::new(frame.width, frame.height);

    // Map logical bounding box to physical pixels strictly inside the frame.
    let bx0 = (f64::from(logical_box.x) * sx)
        .floor()
        .clamp(0.0, f64::from(frame.width)) as u32;
    let by0 = (f64::from(logical_box.y) * sy)
        .floor()
        .clamp(0.0, f64::from(frame.height)) as u32;
    let bx1 = (f64::from(logical_box.x.saturating_add(logical_box.width)) * sx)
        .ceil()
        .clamp(0.0, f64::from(frame.width)) as u32;
    let by1 = (f64::from(logical_box.y.saturating_add(logical_box.height)) * sy)
        .ceil()
        .clamp(0.0, f64::from(frame.height)) as u32;

    let mut base_rect = CropRect::new(bx0, by0, bx1.saturating_sub(bx0), by1.saturating_sub(by0));

    // Horizontal underlines pass through text/buttons; expand vertically to search the full row.
    if is_scribble {
        let mid_y = base_rect.y.saturating_add(base_rect.height / 2);
        let half_band = (28.0 * sy).round() as u32;
        let top = mid_y.saturating_sub(half_band);
        let bottom = mid_y.saturating_add(half_band).min(frame.height);
        base_rect = CropRect::new(
            base_rect.x,
            top,
            base_rect.width,
            bottom.saturating_sub(top),
        );
    }

    let phys_padding = (f64::from(lasso_padding.max(4)) * avg_scale).round() as u32;
    let fallback_rect = base_rect.apply_padding_and_clamp(phys_padding, screen);
    if base_rect.width == 0 || base_rect.height == 0 {
        return None;
    }

    // Estimate background color and uniformity (MAD) along the contour or scribble borders.
    let samples = sample_background_pixels(frame, raw_points, sx, sy, base_rect, is_scribble);
    let Some(((bg_r, bg_g, bg_b), bg_mad)) = estimate_background_stats(&samples) else {
        return Some(SmartSelectionResult {
            rect: fallback_rect,
            snapped: false,
            is_scribble,
        });
    };

    // On noisy or textured photographs, avoid aggressive snapping and preserve user bounds.
    if bg_mad > 28 {
        return Some(SmartSelectionResult {
            rect: fallback_rect,
            snapped: false,
            is_scribble,
        });
    }

    let expand_margin = (22.0 * avg_scale).round() as u32;
    let roi = base_rect.apply_padding_and_clamp(expand_margin, screen);
    let roi_area = u64::from(roi.width) * u64::from(roi.height);
    let step: u32 = if roi_area <= 250_000 {
        1
    } else if roi_area <= 1_000_000 {
        2
    } else if roi_area <= 2_250_000 {
        3
    } else {
        4
    };

    let gw = roi.width.div_ceil(step).max(1) as usize;
    let gh = roi.height.div_ceil(step).max(1) as usize;
    let color_thresh = (42u32 + bg_mad * 2).clamp(42, 110);

    let mut mask = vec![false; gw * gh];
    for gy in 0..gh {
        let py = (roi.y + (gy as u32) * step).min(frame.height - 1);
        for gx in 0..gw {
            let px = (roi.x + (gx as u32) * step).min(frame.width - 1);
            let [r, g, b] = sample_rgb(frame, px, py);
            let dist = rgb_l1_dist((r, g, b), (bg_r, bg_g, bg_b));
            if dist >= color_thresh {
                mask[gy * gw + gx] = true;
            }
        }
    }

    // Locate `base_rect` bounds inside the downsampled ROI grid (inclusive indices).
    let g_bx0 = (base_rect.x.saturating_sub(roi.x) / step) as usize;
    let g_by0 = (base_rect.y.saturating_sub(roi.y) / step) as usize;
    let g_bx1 = base_rect
        .x
        .saturating_add(base_rect.width)
        .saturating_sub(1)
        .saturating_sub(roi.x)
        .div_euclid(step) as usize;
    let g_by1 = base_rect
        .y
        .saturating_add(base_rect.height)
        .saturating_sub(1)
        .saturating_sub(roi.y)
        .div_euclid(step) as usize;
    let g_bx0 = g_bx0.min(gw - 1);
    let g_by0 = g_by0.min(gh - 1);
    let g_bx1 = g_bx1.clamp(g_bx0, gw - 1);
    let g_by1 = g_by1.clamp(g_by0, gh - 1);

    let mut fg_count: usize = 0;
    let mut base_cells: usize = 0;
    let mut tx0 = usize::MAX;
    let mut ty0 = usize::MAX;
    let mut tx1 = 0usize;
    let mut ty1 = 0usize;

    for gy in g_by0..=g_by1 {
        let row_off = gy * gw;
        for gx in g_bx0..=g_bx1 {
            base_cells += 1;
            if mask[row_off + gx] {
                fg_count += 1;
                tx0 = tx0.min(gx);
                ty0 = ty0.min(gy);
                tx1 = tx1.max(gx);
                ty1 = ty1.max(gy);
            }
        }
    }

    // Ignore empty solid backgrounds or completely filled blocks.
    if fg_count < 4 || fg_count * 100 > base_cells * 94 {
        return Some(SmartSelectionResult {
            rect: fallback_rect,
            snapped: false,
            is_scribble,
        });
    }

    let mut fx0 = tx0;
    let mut fx1 = tx1;
    let mut fy0 = ty0;
    let mut fy1 = ty1;

    // Controlled outward expansion for hastily clipped edges with runaway-boundary revert.
    if tx0 <= g_bx0.saturating_add(2) {
        while fx0 > 0 && has_fg_in_col(&mask, gw, fx0 - 1, ty0, ty1) {
            fx0 -= 1;
        }
        if fx0 == 0 && has_fg_in_col(&mask, gw, 0, ty0, ty1) {
            fx0 = tx0;
        }
    }

    if tx1 >= g_bx1.saturating_sub(2) {
        while fx1 + 1 < gw && has_fg_in_col(&mask, gw, fx1 + 1, ty0, ty1) {
            fx1 += 1;
        }
        if fx1 + 1 == gw && has_fg_in_col(&mask, gw, gw - 1, ty0, ty1) {
            fx1 = tx1;
        }
    }

    if ty0 <= g_by0.saturating_add(2) {
        while fy0 > 0 && has_fg_in_row(&mask, gw, fy0 - 1, fx0, fx1) {
            fy0 -= 1;
        }
        if fy0 == 0 && has_fg_in_row(&mask, gw, 0, fx0, fx1) {
            fy0 = ty0;
        }
    }

    if ty1 >= g_by1.saturating_sub(2) {
        while fy1 + 1 < gh && has_fg_in_row(&mask, gw, fy1 + 1, fx0, fx1) {
            fy1 += 1;
        }
        if fy1 + 1 == gh && has_fg_in_row(&mask, gw, gh - 1, fx0, fx1) {
            fy1 = ty1;
        }
    }

    let px0 = roi.x.saturating_add((fx0 as u32) * step);
    let py0 = roi.y.saturating_add((fy0 as u32) * step);
    let px1 = roi
        .x
        .saturating_add((fx1 as u32 + 1) * step)
        .min(frame.width);
    let py1 = roi
        .y
        .saturating_add((fy1 as u32 + 1) * step)
        .min(frame.height);

    let snapped_core = CropRect::new(px0, py0, px1.saturating_sub(px0), py1.saturating_sub(py0));
    let final_rect = snapped_core.apply_padding_and_clamp(phys_padding, screen);

    let min_snapped_dim = (f64::from(min_selection_px) * avg_scale * 0.5).max(4.0) as u32;
    if final_rect.width < min_snapped_dim || final_rect.height < min_snapped_dim {
        return Some(SmartSelectionResult {
            rect: fallback_rect,
            snapped: false,
            is_scribble,
        });
    }

    Some(SmartSelectionResult {
        rect: final_rect,
        snapped: true,
        is_scribble,
    })
}

fn sample_rgb(frame: &CapturedFrame, x: u32, y: u32) -> [u8; 3] {
    let idx = ((y as usize) * (frame.width as usize) + (x as usize)) * 4;
    [frame.rgba[idx], frame.rgba[idx + 1], frame.rgba[idx + 2]]
}

fn rgb_l1_dist(a: (u8, u8, u8), b: (u8, u8, u8)) -> u32 {
    u32::from(a.0.abs_diff(b.0)) + u32::from(a.1.abs_diff(b.1)) + u32::from(a.2.abs_diff(b.2))
}

fn sample_background_pixels(
    frame: &CapturedFrame,
    raw_points: &[Point],
    sx: f64,
    sy: f64,
    base_rect: CropRect,
    is_scribble: bool,
) -> Vec<[u8; 3]> {
    const MAX_SAMPLES: usize = 64;
    let mut samples = Vec::with_capacity(MAX_SAMPLES);

    if is_scribble {
        let half = MAX_SAMPLES / 2;
        let top_y = base_rect.y.min(frame.height - 1);
        let bot_y = base_rect
            .y
            .saturating_add(base_rect.height.saturating_sub(1))
            .min(frame.height - 1);
        let w = base_rect.width.max(1);
        for i in 0..half {
            let x = base_rect
                .x
                .saturating_add(
                    ((i as u64 * u64::from(w.saturating_sub(1))) / (half as u64)) as u32,
                )
                .min(frame.width - 1);
            samples.push(sample_rgb(frame, x, top_y));
            samples.push(sample_rgb(frame, x, bot_y));
        }
    } else {
        // Sample evenly by arc length along the polyline segments to avoid vertex aliasing
        // on fast mouse drags or sparse contours.
        let mut total_len = 0.0f64;
        let mut seg_lens = Vec::with_capacity(raw_points.len());
        for pair in raw_points.windows(2) {
            let (p0, p1) = (pair[0], pair[1]);
            let len =
                if p0.x.is_finite() && p0.y.is_finite() && p1.x.is_finite() && p1.y.is_finite() {
                    (p1.x - p0.x).hypot(p1.y - p0.y)
                } else {
                    0.0
                };
            seg_lens.push(len);
            total_len += len;
        }

        if total_len <= f64::EPSILON {
            let pt = raw_points[0];
            if pt.x.is_finite() && pt.y.is_finite() {
                let px = (pt.x * sx).round().clamp(0.0, f64::from(frame.width - 1)) as u32;
                let py = (pt.y * sy).round().clamp(0.0, f64::from(frame.height - 1)) as u32;
                samples.push(sample_rgb(frame, px, py));
            }
        } else {
            let denom = (MAX_SAMPLES - 1) as f64;
            let mut seg_idx = 0usize;
            let mut seg_start_dist = 0.0f64;

            for i in 0..MAX_SAMPLES {
                let target_dist = (i as f64 / denom) * total_len;
                while seg_idx + 1 < seg_lens.len()
                    && seg_start_dist + seg_lens[seg_idx] < target_dist
                {
                    seg_start_dist += seg_lens[seg_idx];
                    seg_idx += 1;
                }
                let p0 = raw_points[seg_idx];
                let p1 = raw_points[seg_idx + 1];
                let seg_len = seg_lens[seg_idx];
                let t = if seg_len > f64::EPSILON {
                    ((target_dist - seg_start_dist) / seg_len).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let x = p0.x + (p1.x - p0.x) * t;
                let y = p0.y + (p1.y - p0.y) * t;
                if x.is_finite() && y.is_finite() {
                    let px = (x * sx).round().clamp(0.0, f64::from(frame.width - 1)) as u32;
                    let py = (y * sy).round().clamp(0.0, f64::from(frame.height - 1)) as u32;
                    samples.push(sample_rgb(frame, px, py));
                }
            }
        }
    }

    samples
}

fn estimate_background_stats(samples: &[[u8; 3]]) -> Option<((u8, u8, u8), u32)> {
    if samples.is_empty() {
        return None;
    }

    let mut rs: Vec<u8> = samples.iter().map(|s| s[0]).collect();
    let mut gs: Vec<u8> = samples.iter().map(|s| s[1]).collect();
    let mut bs: Vec<u8> = samples.iter().map(|s| s[2]).collect();
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();

    let mid = samples.len() / 2;
    let bg = (rs[mid], gs[mid], bs[mid]);

    let mut devs: Vec<u32> = samples
        .iter()
        .map(|s| rgb_l1_dist((s[0], s[1], s[2]), bg) / 3)
        .collect();
    devs.sort_unstable();
    // Use the 75th percentile so bimodal/noisy backgrounds are rejected while allowing
    // up to 25% of a fast contour stroke to graze a clipped object edge.
    let p75_idx = ((samples.len() - 1) * 3) / 4;
    let p75_dev = devs[p75_idx];

    Some((bg, p75_dev))
}

fn has_fg_in_col(mask: &[bool], gw: usize, x: usize, y0: usize, y1: usize) -> bool {
    (y0..=y1).any(|y| mask[y * gw + x])
}

fn has_fg_in_row(mask: &[bool], gw: usize, y: usize, x0: usize, x1: usize) -> bool {
    let row_off = y * gw;
    (x0..=x1).any(|x| mask[row_off + x])
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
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

        let res = analyze_smart_selection(&frame, &pts, (300, 200), 8, 4)
            .expect("smart selection succeeds");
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

        let res = analyze_smart_selection(&frame, &pts, (300, 200), 8, 4)
            .expect("smart expansion succeeds");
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

        let res = analyze_smart_selection(&frame, &pts, (200, 200), 8, 4)
            .expect("fallback result returned");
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
}
