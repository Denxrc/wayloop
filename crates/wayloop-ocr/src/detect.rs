//! DBNet probability-map decoding, line grouping, and horizontal box merging.

use crate::error::{OcrError, OcrResult};
use crate::preprocess::prepare_det_tensor;
use image::RgbImage;
use rten::Model;
use rten_tensor::{AsView, Layout, NdTensorView};
use std::collections::VecDeque;

/// Pixel binarization threshold applied to the DBNet probability map.
pub const DET_THRESH: f32 = 0.3;
/// Minimum mean probability score required to retain a connected component.
pub const DET_BOX_THRESH: f32 = 0.6;
/// DBNet unclip expansion ratio applied to convert shrunk text cores into full crop bounds.
pub const DET_UNCLIP_RATIO: f32 = 1.5;

const DET_MIN_BOX_SIZE: f32 = 3.0;
const LINE_Y_OVERLAP_RATIO: f32 = 0.5;
const LINE_MERGE_GAP_RATIO: f32 = 0.75;
const MAX_MERGED_CROP_ASPECT: f32 = 66.0;
const SINGLE_LINE_FALLBACK_MAX_HEIGHT: u32 = 100;

const NEIGHBORS_8: [(isize, isize); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

/// Axis-aligned pixel rectangle `[x0..x1, y0..y1)` in padded image coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    /// Left X coordinate (inclusive).
    pub x0: u32,
    /// Top Y coordinate (inclusive).
    pub y0: u32,
    /// Right X coordinate (exclusive).
    pub x1: u32,
    /// Bottom Y coordinate (exclusive).
    pub y1: u32,
}

impl PixelRect {
    /// Returns the rectangle width in pixels.
    #[must_use]
    pub fn width(self) -> u32 {
        self.x1.saturating_sub(self.x0)
    }

    /// Returns the rectangle height in pixels.
    #[must_use]
    pub fn height(self) -> u32 {
        self.y1.saturating_sub(self.y0)
    }

    /// Returns `true` when either dimension is zero.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    /// Returns the vertical center coordinate.
    #[must_use]
    pub fn y_center(self) -> f32 {
        (self.y0 as f32 + self.y1 as f32) * 0.5
    }

    /// Returns the smallest rectangle enclosing both `self` and `other`.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }
}

/// Detected text box retaining both pre-unclip (`raw`) and post-unclip (`crop`) bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextBox {
    /// Pre-unclip bounding box in padded coordinates (used strictly for line grouping and gap checks).
    pub raw: PixelRect,
    /// Post-unclip bounding box clamped to padded coordinates (used for cropping and aspect checks).
    pub crop: PixelRect,
    /// Mean probability map score over the connected component.
    pub det_score: f32,
}

#[derive(Clone, Copy)]
struct MapScale {
    x: f32,
    y: f32,
    max_w: u32,
    max_h: u32,
}

fn scale_and_clamp_rect(x0: f32, y0: f32, x1: f32, y1: f32, scale: MapScale) -> PixelRect {
    let max_w_f = scale.max_w as f32;
    let max_h_f = scale.max_h as f32;
    PixelRect {
        x0: (x0 * scale.x).floor().clamp(0.0, max_w_f) as u32,
        y0: (y0 * scale.y).floor().clamp(0.0, max_h_f) as u32,
        x1: (x1 * scale.x).ceil().clamp(0.0, max_w_f) as u32,
        y1: (y1 * scale.y).ceil().clamp(0.0, max_h_f) as u32,
    }
}

fn is_active_prob(prob: f32) -> bool {
    prob.is_finite() && prob >= DET_THRESH
}

/// Extracts axis-aligned text boxes from a 2D DBNet probability map using iterative 8-CC BFS.
#[must_use]
pub fn extract_boxes_from_prob_map(
    probs: NdTensorView<'_, f32, 2>,
    orig_w: u32,
    orig_h: u32,
) -> Vec<TextBox> {
    let map_h = probs.size(0);
    let map_w = probs.size(1);
    if map_h == 0 || map_w == 0 || orig_w == 0 || orig_h == 0 {
        return Vec::new();
    }

    let Some(total) = map_h.checked_mul(map_w) else {
        return Vec::new();
    };

    let scale = MapScale {
        x: orig_w as f32 / map_w as f32,
        y: orig_h as f32 / map_h as f32,
        max_w: orig_w,
        max_h: orig_h,
    };
    let mut visited = vec![false; total];
    let mut queue = VecDeque::new();
    let mut boxes = Vec::new();

    for start_y in 0..map_h {
        let row_offset = start_y.saturating_mul(map_w);
        for start_x in 0..map_w {
            let start_idx = row_offset.saturating_add(start_x);
            if visited.get(start_idx).copied().unwrap_or(true) {
                continue;
            }
            let Some(&start_prob) = probs.get([start_y, start_x]) else {
                continue;
            };
            if !is_active_prob(start_prob) {
                continue;
            }

            if let Some(flag) = visited.get_mut(start_idx) {
                *flag = true;
            }
            queue.clear();
            queue.push_back((start_x, start_y));

            let mut min_x = start_x;
            let mut max_x = start_x;
            let mut min_y = start_y;
            let mut max_y = start_y;
            let mut score_sum = 0.0_f64;
            let mut count = 0_u64;

            while let Some((cx, cy)) = queue.pop_front() {
                let prob = probs.get([cy, cx]).copied().unwrap_or(0.0);
                score_sum += f64::from(prob);
                count = count.saturating_add(1);

                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);

                for (dx, dy) in NEIGHBORS_8 {
                    let (Some(nx), Some(ny)) =
                        (cx.checked_add_signed(dx), cy.checked_add_signed(dy))
                    else {
                        continue;
                    };
                    if nx >= map_w || ny >= map_h {
                        continue;
                    }
                    let n_idx = ny.saturating_mul(map_w).saturating_add(nx);
                    if visited.get(n_idx).copied().unwrap_or(true) {
                        continue;
                    }
                    let Some(&n_prob) = probs.get([ny, nx]) else {
                        continue;
                    };
                    if !is_active_prob(n_prob) {
                        continue;
                    }
                    if let Some(flag) = visited.get_mut(n_idx) {
                        *flag = true;
                    }
                    queue.push_back((nx, ny));
                }
            }

            if count == 0 {
                continue;
            }
            let mean_prob = (score_sum / count as f64) as f32;
            if !mean_prob.is_finite() || mean_prob < DET_BOX_THRESH {
                continue;
            }

            let bw = (max_x.saturating_sub(min_x).saturating_add(1)) as f32;
            let bh = (max_y.saturating_sub(min_y).saturating_add(1)) as f32;
            if bw.min(bh) < DET_MIN_BOX_SIZE {
                continue;
            }

            let raw_x0 = min_x as f32;
            let raw_y0 = min_y as f32;
            let raw_x1 = max_x.saturating_add(1) as f32;
            let raw_y1 = max_y.saturating_add(1) as f32;

            let unclip_dist = (bw * bh * DET_UNCLIP_RATIO) / (2.0 * (bw + bh));
            let raw = scale_and_clamp_rect(raw_x0, raw_y0, raw_x1, raw_y1, scale);
            let crop = scale_and_clamp_rect(
                raw_x0 - unclip_dist,
                raw_y0 - unclip_dist,
                raw_x1 + unclip_dist,
                raw_y1 + unclip_dist,
                scale,
            );

            if raw.is_empty() || crop.is_empty() {
                continue;
            }

            boxes.push(TextBox {
                raw,
                crop,
                det_score: mean_prob,
            });
        }
    }

    boxes
}

struct LineGroup {
    // Anchor on the tallest `raw` box in the group so short punctuation does not shift the band.
    anchor_raw: PixelRect,
    boxes: Vec<TextBox>,
}

fn raw_vertical_overlap(a: PixelRect, b: PixelRect) -> Option<f32> {
    let overlap = a.y1.min(b.y1) as f32 - a.y0.max(b.y0) as f32;
    if overlap <= 0.0 {
        return None;
    }
    let min_h = (a.height().min(b.height())) as f32;
    if min_h > 0.0 && overlap > LINE_Y_OVERLAP_RATIO * min_h {
        Some(overlap)
    } else {
        None
    }
}

/// Groups detected boxes into top-to-bottom visual lines using strictly `raw` (pre-unclip) bounds.
///
/// Post-unclip `crop` boxes expand significantly vertically and can overlap across tightly spaced
/// terminal or IDE lines, so line assignment must never inspect `crop`.
#[must_use]
pub fn group_boxes_into_lines(mut boxes: Vec<TextBox>) -> Vec<Vec<TextBox>> {
    if boxes.is_empty() {
        return Vec::new();
    }

    boxes.sort_by(|a, b| {
        a.raw
            .y_center()
            .total_cmp(&b.raw.y_center())
            .then_with(|| a.raw.x0.cmp(&b.raw.x0))
    });

    let mut groups: Vec<LineGroup> = Vec::new();
    for item in boxes {
        let mut best_group: Option<(usize, f32)> = None;
        for (idx, group) in groups.iter().enumerate() {
            if let Some(overlap) = raw_vertical_overlap(item.raw, group.anchor_raw)
                && best_group.is_none_or(|(_, best)| overlap > best)
            {
                best_group = Some((idx, overlap));
            }
        }

        if let Some((idx, _)) = best_group
            && let Some(group) = groups.get_mut(idx)
        {
            if item.raw.height() > group.anchor_raw.height() {
                group.anchor_raw = item.raw;
            }
            group.boxes.push(item);
        } else {
            groups.push(LineGroup {
                anchor_raw: item.raw,
                boxes: vec![item],
            });
        }
    }

    let mut lines: Vec<Vec<TextBox>> = groups
        .into_iter()
        .map(|mut group| {
            group.boxes.sort_by_key(|b| b.raw.x0);
            group.boxes
        })
        .collect();

    lines.sort_by(|a, b| {
        let avg_y = |line: &[TextBox]| -> f32 {
            if line.is_empty() {
                return 0.0;
            }
            let sum: f32 = line.iter().map(|b| b.raw.y_center()).sum();
            sum / line.len() as f32
        };
        avg_y(a).total_cmp(&avg_y(b))
    });

    lines
}

/// Horizontally merges adjacent boxes on a single line to keep trailing punctuation attached.
///
/// Horizontal gap distance is evaluated strictly on `raw` bounds (`<= round(0.75 * avg_raw_h)`),
/// while the merged aspect ratio guard (`<= 66.0`) uses `crop` bounds to stay within the
/// recognizer width cap.
#[must_use]
pub fn merge_close_boxes_on_line(mut line: Vec<TextBox>) -> Vec<TextBox> {
    if line.len() <= 1 {
        return line;
    }

    line.sort_by_key(|b| b.raw.x0);

    let total_raw_h: u64 = line.iter().map(|b| u64::from(b.raw.height())).sum();
    let avg_raw_h = total_raw_h as f32 / line.len() as f32;
    let max_gap = (LINE_MERGE_GAP_RATIO * avg_raw_h).round() as u32;

    let mut iter = line.into_iter();
    let Some(mut current) = iter.next() else {
        return Vec::new();
    };
    let mut merged = Vec::new();

    for next in iter {
        let raw_gap = next.raw.x0.saturating_sub(current.raw.x1);
        let merged_crop = current.crop.union(next.crop);
        let crop_h = merged_crop.height();
        let aspect_ok =
            crop_h > 0 && (merged_crop.width() as f32 / crop_h as f32) <= MAX_MERGED_CROP_ASPECT;

        if raw_gap <= max_gap && aspect_ok {
            let w1 = f64::from(current.raw.width().max(1));
            let w2 = f64::from(next.raw.width().max(1));
            let det_score = ((f64::from(current.det_score) * w1 + f64::from(next.det_score) * w2)
                / (w1 + w2)) as f32;
            current = TextBox {
                raw: current.raw.union(next.raw),
                crop: merged_crop,
                det_score,
            };
        } else {
            merged.push(current);
            current = next;
        }
    }
    merged.push(current);

    merged
}

/// Returns `true` when zero detected boxes on a narrow horizontal crop should fall back directly
/// to single-line recognition.
#[must_use]
pub fn should_use_single_line_fallback(det_box_count: usize, orig_w: u32, orig_h: u32) -> bool {
    det_box_count == 0 && orig_h > 0 && orig_h <= SINGLE_LINE_FALLBACK_MAX_HEIGHT && orig_w > orig_h
}

/// Runs DBNet detection on a border-padded RGB image and maps detected boxes back to `padded` coords.
pub fn detect_text_boxes(
    det_model: &Model,
    padded: &RgbImage,
    max_side_len: u32,
) -> OcrResult<Vec<TextBox>> {
    let (orig_w, orig_h) = padded.dimensions();
    if orig_w == 0 || orig_h == 0 {
        return Err(OcrError::InvalidImage(
            "empty image passed to text detector".to_string(),
        ));
    }

    let input = prepare_det_tensor(padded, max_side_len);
    let output = det_model
        .run_one(input.view().into(), None)
        .map_err(|err| OcrError::InferenceFailed(format!("detection model run failed: {err}")))?;

    let view: NdTensorView<'_, f32, 4> = (&output).try_into().map_err(|err| {
        OcrError::InferenceFailed(format!("unexpected detection output tensor: {err}"))
    })?;

    if view.size(0) != 1 || view.size(1) != 1 {
        return Err(OcrError::InferenceFailed(format!(
            "unexpected detection output shape {:?}",
            view.shape()
        )));
    }

    let probs = view.slice((0, 0));
    Ok(extract_boxes_from_prob_map(probs, orig_w, orig_h))
}

#[cfg(test)]
#[path = "detect_test.rs"]
mod tests;
