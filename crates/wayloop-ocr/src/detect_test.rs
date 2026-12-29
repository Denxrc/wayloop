#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use rten_tensor::NdTensor;

fn fill_rect(map: &mut NdTensor<f32, 2>, x0: usize, y0: usize, x1: usize, y1: usize, val: f32) {
    for y in y0..y1 {
        for x in x0..x1 {
            map[[y, x]] = val;
        }
    }
}

#[test]
fn test_extract_boxes_filters_low_score_and_small_components() {
    let mut probs = NdTensor::<f32, 2>::zeros([64, 64]);

    // Sub-threshold noise (below DET_THRESH = 0.3)
    fill_rect(&mut probs, 2, 2, 20, 12, 0.25);
    // Above DET_THRESH but below DET_BOX_THRESH = 0.6
    fill_rect(&mut probs, 2, 16, 20, 26, 0.45);
    // High score but too narrow (width = 2 < 3.0)
    fill_rect(&mut probs, 30, 2, 32, 14, 0.95);
    // High score but too short (height = 2 < 3.0)
    fill_rect(&mut probs, 36, 2, 56, 4, 0.95);
    // Non-finite noise
    probs[[50, 50]] = f32::NAN;
    probs[[50, 51]] = f32::INFINITY;
    // Valid component
    fill_rect(&mut probs, 10, 36, 30, 46, 0.90);

    let boxes = extract_boxes_from_prob_map(probs.view(), 64, 64);
    assert_eq!(boxes.len(), 1);
    assert_eq!(
        boxes[0].raw,
        PixelRect {
            x0: 10,
            y0: 36,
            x1: 30,
            y1: 46,
        }
    );
    assert!((boxes[0].det_score - 0.90).abs() < 1e-4);

    let empty = NdTensor::<f32, 2>::zeros([0, 0]);
    assert!(extract_boxes_from_prob_map(empty.view(), 64, 64).is_empty());
    assert!(extract_boxes_from_prob_map(probs.view(), 0, 64).is_empty());
}

#[test]
fn test_extract_boxes_keeps_raw_and_unclipped_crop_clamped_to_bounds() {
    let mut probs = NdTensor::<f32, 2>::zeros([100, 100]);
    // 20x10 component near top-left edge: d = (20 * 10 * 1.5) / (2 * 30) = 5.0
    fill_rect(&mut probs, 2, 1, 22, 11, 0.90);
    // 20x10 component near bottom-right edge
    fill_rect(&mut probs, 85, 92, 99, 100, 0.85);

    let boxes = extract_boxes_from_prob_map(probs.view(), 100, 100);
    assert_eq!(boxes.len(), 2);

    let top_left = boxes[0];
    assert_eq!(
        top_left.raw,
        PixelRect {
            x0: 2,
            y0: 1,
            x1: 22,
            y1: 11,
        }
    );
    assert_eq!(
        top_left.crop,
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 27,
            y1: 16,
        }
    );

    let bottom_right = boxes[1];
    assert_eq!(
        bottom_right.raw,
        PixelRect {
            x0: 85,
            y0: 92,
            x1: 99,
            y1: 100,
        }
    );
    assert!(bottom_right.crop.x0 < bottom_right.raw.x0);
    assert!(bottom_right.crop.y0 < bottom_right.raw.y0);
    assert_eq!(bottom_right.crop.x1, 100);
    assert_eq!(bottom_right.crop.y1, 100);

    // Verify scaling back to larger padded dimensions and clamping
    let mut small = NdTensor::<f32, 2>::zeros([50, 50]);
    fill_rect(&mut small, 10, 10, 20, 15, 0.95);
    let scaled = extract_boxes_from_prob_map(small.view(), 100, 200);
    assert_eq!(scaled.len(), 1);
    assert_eq!(
        scaled[0].raw,
        PixelRect {
            x0: 20,
            y0: 40,
            x1: 40,
            y1: 60,
        }
    );
    assert!(scaled[0].crop.x0 < scaled[0].raw.x0);
    assert!(scaled[0].crop.x1 > scaled[0].raw.x1);
    assert!(scaled[0].crop.y0 < scaled[0].raw.y0);
    assert!(scaled[0].crop.y1 > scaled[0].raw.y1);
}

#[test]
fn test_dense_lines_stay_separate_despite_unclip_overlap() {
    let line1 = TextBox {
        raw: PixelRect {
            x0: 10,
            y0: 10,
            x1: 200,
            y1: 20,
        },
        crop: PixelRect {
            x0: 2,
            y0: 2,
            x1: 208,
            y1: 28,
        },
        det_score: 0.9,
    };
    let line2 = TextBox {
        raw: PixelRect {
            x0: 10,
            y0: 22,
            x1: 200,
            y1: 32,
        },
        crop: PixelRect {
            x0: 2,
            y0: 14,
            x1: 208,
            y1: 40,
        },
        det_score: 0.9,
    };

    // Sanity check: crop boxes overlap by 14 / 26 = 53.8% (> 50%)
    let crop_overlap = line1.crop.y1.min(line2.crop.y1) - line1.crop.y0.max(line2.crop.y0);
    let min_crop_h = line1.crop.height().min(line2.crop.height());
    assert!(f32::from(crop_overlap as u16) > 0.5 * f32::from(min_crop_h as u16));

    // Feed out of vertical order to verify sorting too
    let lines = group_boxes_into_lines(vec![line2, line1]);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].len(), 1);
    assert_eq!(lines[1].len(), 1);
    assert_eq!(lines[0][0].raw.y0, 10);
    assert_eq!(lines[1][0].raw.y0, 22);

    // Boxes with >50% raw vertical overlap belong on the same line, sorted left-to-right
    let right_tok = TextBox {
        raw: PixelRect {
            x0: 120,
            y0: 11,
            x1: 150,
            y1: 21,
        },
        crop: PixelRect {
            x0: 116,
            y0: 5,
            x1: 154,
            y1: 27,
        },
        det_score: 0.85,
    };
    let grouped = group_boxes_into_lines(vec![right_tok, line2, line1]);
    assert_eq!(grouped.len(), 2);
    assert_eq!(grouped[0].len(), 2);
    assert_eq!(grouped[0][0].raw.x0, 10);
    assert_eq!(grouped[0][1].raw.x0, 120);
}

#[test]
fn test_merge_close_boxes_attaches_trailing_brace_and_rejects_wide_column_gap() {
    // avg_raw_h = 14, max_gap = (0.75 * 14).round() = 11
    let fn_sig = TextBox {
        raw: PixelRect {
            x0: 0,
            y0: 10,
            x1: 80,
            y1: 24,
        },
        crop: PixelRect {
            x0: 0,
            y0: 4,
            x1: 86,
            y1: 30,
        },
        det_score: 0.92,
    };
    let brace = TextBox {
        raw: PixelRect {
            x0: 86,
            y0: 10,
            x1: 94,
            y1: 24,
        },
        crop: PixelRect {
            x0: 80,
            y0: 4,
            x1: 100,
            y1: 30,
        },
        det_score: 0.70,
    };

    let merged = merge_close_boxes_on_line(vec![brace, fn_sig]);
    assert_eq!(merged.len(), 1);
    assert_eq!(
        merged[0].raw,
        PixelRect {
            x0: 0,
            y0: 10,
            x1: 94,
            y1: 24,
        }
    );
    assert_eq!(
        merged[0].crop,
        PixelRect {
            x0: 0,
            y0: 4,
            x1: 100,
            y1: 30,
        }
    );

    // Wide column gap (raw_gap = 12 > 11) must stay separate even though crop boxes overlap
    let col2 = TextBox {
        raw: PixelRect {
            x0: 92,
            y0: 10,
            x1: 140,
            y1: 24,
        },
        crop: PixelRect {
            x0: 82,
            y0: 4,
            x1: 148,
            y1: 30,
        },
        det_score: 0.90,
    };
    let separated = merge_close_boxes_on_line(vec![fn_sig, col2]);
    assert_eq!(separated.len(), 2);

    // Aspect ratio > 66.0 refuses merge even when raw_gap is tiny
    let long_left = TextBox {
        raw: PixelRect {
            x0: 0,
            y0: 10,
            x1: 650,
            y1: 20,
        },
        crop: PixelRect {
            x0: 0,
            y0: 10,
            x1: 650,
            y1: 20,
        },
        det_score: 0.90,
    };
    let too_wide_right = TextBox {
        raw: PixelRect {
            x0: 652,
            y0: 10,
            x1: 661,
            y1: 20,
        },
        crop: PixelRect {
            x0: 652,
            y0: 10,
            x1: 661,
            y1: 20,
        },
        det_score: 0.90,
    };
    let refused_aspect = merge_close_boxes_on_line(vec![long_left, too_wide_right]);
    assert_eq!(refused_aspect.len(), 2);

    // Aspect ratio exactly 66.0 is allowed
    let exact_right = TextBox {
        raw: PixelRect {
            x0: 652,
            y0: 10,
            x1: 660,
            y1: 20,
        },
        crop: PixelRect {
            x0: 652,
            y0: 10,
            x1: 660,
            y1: 20,
        },
        det_score: 0.90,
    };
    let accepted_aspect = merge_close_boxes_on_line(vec![long_left, exact_right]);
    assert_eq!(accepted_aspect.len(), 1);
}

#[test]
fn test_single_line_fallback_conditions() {
    assert!(should_use_single_line_fallback(0, 300, 40));
    assert!(should_use_single_line_fallback(0, 300, 100));
    assert!(!should_use_single_line_fallback(0, 300, 101));
    assert!(!should_use_single_line_fallback(0, 80, 80));
    assert!(!should_use_single_line_fallback(0, 60, 80));
    assert!(!should_use_single_line_fallback(1, 300, 40));
    assert!(!should_use_single_line_fallback(0, 300, 0));
}
