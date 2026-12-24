#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use wayloop_capture::{CapturedFrame, OutputTransform};

fn make_output(
    name: Option<&str>,
    global_name: u32,
    pos: (i32, i32),
    w: u32,
    h: u32,
) -> CapturedOutput {
    CapturedOutput {
        output_name: name.map(str::to_string),
        global_name,
        logical_position: pos,
        logical_size: Some((w as i32, h as i32)),
        scale_factor: 1,
        transform: OutputTransform::Normal,
        frame: CapturedFrame::new(vec![0u8; (w * h * 4) as usize], w, h),
    }
}

#[test]
fn test_select_shm_format_prefers_abgr8888_and_falls_back_to_argb8888() {
    assert_eq!(
        select_shm_format(&[wl_shm::Format::Argb8888, wl_shm::Format::Abgr8888]),
        ShmTargetFormat::Abgr8888
    );
    assert_eq!(
        select_shm_format(&[wl_shm::Format::Argb8888, wl_shm::Format::Xrgb8888]),
        ShmTargetFormat::Argb8888
    );
    assert_eq!(select_shm_format(&[]), ShmTargetFormat::Argb8888);
}

#[test]
fn test_parse_hex_rgba_valid_and_invalid() {
    assert_eq!(parse_hex_rgba("#181825"), Some((0x18, 0x18, 0x25, 0xFF)));
    assert_eq!(parse_hex_rgba("#38BDF8E6"), Some((0x38, 0xBD, 0xF8, 0xE6)));
    assert_eq!(parse_hex_rgba("181825"), None);
    assert_eq!(parse_hex_rgba("#12345"), None);
    assert_eq!(parse_hex_rgba("#ZZZZZZ"), None);
}

#[test]
fn test_bake_dimmed_pixmap_opacity_bounds_and_invalid_inputs() {
    let white = [255, 255, 255, 255];

    // Zero dimming keeps pixel untouched.
    let untouched = bake_dimmed_pixmap(&white, 1, 1, 0.0).expect("0.0 opacity");
    assert_eq!(untouched.data(), &[255, 255, 255, 255]);

    // NaN is sanitized to 0.0.
    let nan_dim = bake_dimmed_pixmap(&white, 1, 1, f32::NAN).expect("NaN opacity");
    assert_eq!(nan_dim.data(), &[255, 255, 255, 255]);

    // 1.0 (or >1.0 clamped) turns opaque white into black.
    let full_dim = bake_dimmed_pixmap(&white, 1, 1, 2.5).expect("clamped 1.0 opacity");
    assert_eq!(full_dim.data(), &[0, 0, 0, 255]);

    // 0.5 halves luminance approximately.
    let half_dim = bake_dimmed_pixmap(&white, 1, 1, 0.5).expect("0.5 opacity");
    assert!(half_dim.data()[0] > 120 && half_dim.data()[0] < 135);
    assert_eq!(half_dim.data()[3], 255);

    // Semi-transparent pixel preserves premultiplied alpha invariant (r, g, b <= a).
    let semi = [200, 100, 50, 128];
    let semi_dim = bake_dimmed_pixmap(&semi, 1, 1, 0.5).expect("semi-transparent dim");
    let p = semi_dim.data();
    assert!(p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]);
    assert!(p[0] > 45 && p[0] < 55);
    assert!(p[1] > 20 && p[1] < 30);
    assert!(p[2] > 8 && p[2] < 18);
    assert!(p[3] > 185 && p[3] < 200);

    // Invalid dimensions and undersized buffer fail cleanly.
    assert!(bake_dimmed_pixmap(&white, 0, 1, 0.4).is_err());
    assert!(bake_dimmed_pixmap(&white, 1, 0, 0.4).is_err());
    assert!(bake_dimmed_pixmap(&[0, 0], 1, 1, 0.4).is_err());

    // Opacity tracking reports true when all source pixels are opaque and false otherwise.
    let (_, opaque_flag) =
        bake_dimmed_pixmap_with_opacity_info(&white, 1, 1, 0.4).expect("opaque flag");
    assert!(opaque_flag);
    let (_, semi_flag) = bake_dimmed_pixmap_with_opacity_info(&semi, 1, 1, 0.4).expect("semi flag");
    assert!(!semi_flag);
    let (_, zero_scrim_semi_flag) =
        bake_dimmed_pixmap_with_opacity_info(&semi, 1, 1, 0.0).expect("zero scrim semi flag");
    assert!(!zero_scrim_semi_flag);
}

#[test]
fn test_bake_solid_dimmed_pixmap_and_clean_errors() {
    let zero = bake_solid_dimmed_pixmap(2, 2, 0.0).expect("0.0 solid dim");
    assert_eq!(zero.data()[3], 0);

    let nan = bake_solid_dimmed_pixmap(2, 2, f32::NAN).expect("NaN solid dim");
    assert_eq!(nan.data()[3], 0);

    let half = bake_solid_dimmed_pixmap(2, 2, 0.5).expect("0.5 solid dim");
    assert!(half.data()[3] > 120 && half.data()[3] < 135);

    let full = bake_solid_dimmed_pixmap(2, 2, 2.0).expect("clamped solid dim");
    assert_eq!(full.data()[3], 255);

    assert!(bake_solid_dimmed_pixmap(0, 2, 0.5).is_err());
    assert!(bake_solid_dimmed_pixmap(2, 0, 0.5).is_err());

    assert!(bake_clean_pixmap(&[255; 16], 0, 2).is_err());
    assert!(bake_clean_pixmap(&[255; 16], 2, 0).is_err());
    assert!(bake_clean_pixmap(&[255; 4], 2, 2).is_err());
}

#[test]
fn test_blit_pixmap_to_shm_abgr_and_argb_and_undersized_dst() {
    let src_rgba = [10, 20, 30, 255];
    let pixmap = bake_dimmed_pixmap(&src_rgba, 1, 1, 0.0).expect("1x1 pixmap");

    let mut abgr_dst = [0u8; 4];
    blit_pixmap_to_shm(&pixmap, &mut abgr_dst, ShmTargetFormat::Abgr8888).expect("abgr blit");
    assert_eq!(abgr_dst, [10, 20, 30, 255]);

    let mut argb_dst = [0u8; 4];
    blit_pixmap_to_shm(&pixmap, &mut argb_dst, ShmTargetFormat::Argb8888).expect("argb blit");
    assert_eq!(argb_dst, [30, 20, 10, 255]);

    let mut too_small = [0u8; 3];
    assert!(blit_pixmap_to_shm(&pixmap, &mut too_small, ShmTargetFormat::Abgr8888).is_err());
}

#[test]
fn test_match_captured_output_priority_name_pos_index() {
    let outputs = vec![
        make_output(Some("DP-1"), 1, (0, 0), 2560, 1440),
        make_output(Some("HDMI-A-1"), 2, (2560, 0), 1920, 1080),
    ];

    // Priority 1: exact name wins over position and index.
    let by_name =
        match_captured_output(&outputs, Some("HDMI-A-1"), Some((0, 0)), 0).expect("match by name");
    assert_eq!(by_name.output_name.as_deref(), Some("HDMI-A-1"));

    // Priority 2: logical position wins over index when name does not match.
    let by_pos =
        match_captured_output(&outputs, Some("UNKNOWN"), Some((2560, 0)), 0).expect("match by pos");
    assert_eq!(by_pos.output_name.as_deref(), Some("HDMI-A-1"));

    // Priority 3: index fallback when neither name nor position matches.
    let by_idx = match_captured_output(&outputs, None, Some((9999, 0)), 1).expect("match by index");
    assert_eq!(by_idx.output_name.as_deref(), Some("HDMI-A-1"));

    // Out-of-bounds fallback returns None.
    assert!(match_captured_output(&outputs, None, Some((9999, 0)), 5).is_none());
    assert_eq!(
        match_captured_output_index(&outputs, Some("HDMI-A-1"), Some((0, 0)), 0),
        Some(1)
    );
    assert_eq!(
        match_captured_output_index(&outputs, None, Some((0, 0)), 1),
        Some(0)
    );
    assert_eq!(
        match_captured_output_index(&outputs, None, Some((9999, 0)), 5),
        None
    );
}

#[test]
fn test_compute_buffer_dimensions_with_and_without_viewporter() {
    // Viewporter prefers native captured dimensions for 1:1 sharpness.
    assert_eq!(
        compute_buffer_dimensions(1536, 864, Some(150), 2, Some((1920, 1080)), true),
        (1920, 1080)
    );

    // Viewporter without captured dims uses fractional scale (150/120 = 1.25).
    assert_eq!(
        compute_buffer_dimensions(1536, 864, Some(150), 2, None, true),
        (1920, 1080)
    );

    // Without viewporter, integer scale is enforced (ignoring captured/fractional dims).
    assert_eq!(
        compute_buffer_dimensions(1536, 864, Some(150), 2, Some((1920, 1080)), false),
        (3072, 1728)
    );

    // Never returns zero dimensions.
    assert_eq!(
        compute_buffer_dimensions(0, 0, None, 0, None, false),
        (1, 1)
    );
}

#[test]
fn test_compose_selection_frame_reveals_clean_interior_and_draws_accent_border() {
    let w = 100u32;
    let h = 100u32;
    let white: Vec<u8> = std::iter::repeat_n([255u8, 255, 255, 255], (w * h) as usize)
        .flatten()
        .collect();
    let clean = bake_clean_pixmap(&white, w, h).expect("clean pixmap");
    let dimmed = bake_dimmed_pixmap(&white, w, h, 0.5).expect("dimmed pixmap");
    let mut out = Pixmap::new(w, h).expect("out pixmap");

    let mut gesture = ActiveGesture::start(CaptureMode::Rect, (20.0, 20.0));
    gesture.update((60.0, 60.0), InputModifiers::default(), (100.0, 100.0));

    let style = SelectionStyle {
        accent_rgba: (56, 189, 248, 255),
        stroke_width: 2.0,
        corner_radius: 12.0,
    };
    compose_selection_frame(
        &mut out,
        &clean,
        &dimmed,
        CaptureMode::Rect,
        &gesture,
        InputModifiers::default(),
        (w, h),
        style,
        None,
    );

    let px = |x: u32, y: u32| -> [u8; 4] {
        let idx = ((y * w + x) * 4) as usize;
        [
            out.data()[idx],
            out.data()[idx + 1],
            out.data()[idx + 2],
            out.data()[idx + 3],
        ]
    };

    // Outside remains dimmed.
    assert!(px(5, 5)[0] < 140);
    // Interior is bright original white.
    assert_eq!(px(40, 40), [255, 255, 255, 255]);
    // Border pixel carries the accent tint (blue channel > red channel).
    let border = px(20, 40);
    assert!(border[2] > border[0]);
}

#[test]
fn test_copy_and_blit_pixmap_rect_matches_full_blit() {
    let (w, h) = (32u32, 24u32);
    let mut src = Pixmap::new(w, h).expect("src");
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let d = src.data_mut();
            d[i] = (x * 7) as u8;
            d[i + 1] = (y * 9) as u8;
            d[i + 2] = (x.wrapping_add(y) * 5) as u8;
            d[i + 3] = 255;
        }
    }

    let mut dst_copy = Pixmap::new(w, h).expect("dst_copy");
    copy_pixmap_rect(&src, &mut dst_copy, 5, 4, 12, 10);

    for fmt in [ShmTargetFormat::Abgr8888, ShmTargetFormat::Argb8888] {
        let mut full = vec![0u8; (w * h * 4) as usize];
        let mut partial = vec![0u8; (w * h * 4) as usize];
        blit_pixmap_to_shm(&src, &mut full, fmt).expect("full blit");
        blit_pixmap_rect_to_shm(&dst_copy, &mut partial, fmt, 5, 4, 12, 10).expect("partial blit");
        for y in 4..14 {
            for x in 5..17 {
                let i = ((y * w + x) * 4) as usize;
                assert_eq!(&partial[i..i + 4], &full[i..i + 4]);
            }
        }
        // Outside damaged rect stays zeroed.
        assert_eq!(&partial[0..4], &[0, 0, 0, 0]);
    }
}

#[test]
fn test_copy_and_blit_rect_edge_cases() {
    let (w, h) = (16u32, 16u32);
    let src = Pixmap::new(w, h).expect("src");
    let mut dst = Pixmap::new(w, h).expect("dst");

    // Zero-size and out-of-bounds rectangles must not panic.
    copy_pixmap_rect(&src, &mut dst, 0, 0, 0, 10);
    copy_pixmap_rect(&src, &mut dst, 0, 0, 10, 0);
    copy_pixmap_rect(&src, &mut dst, 100, 100, 20, 20);
    copy_pixmap_rect(&src, &mut dst, 10, 10, 50, 50);

    let mut shm = vec![0u8; (w * h * 4) as usize];
    assert!(blit_pixmap_rect_to_shm(&src, &mut shm, ShmTargetFormat::Abgr8888, 0, 0, 0, 8).is_ok());
    assert!(
        blit_pixmap_rect_to_shm(&src, &mut shm, ShmTargetFormat::Abgr8888, 50, 50, 8, 8).is_ok()
    );
    assert!(
        blit_pixmap_rect_to_shm(&src, &mut shm, ShmTargetFormat::Argb8888, 8, 8, 40, 40).is_ok()
    );

    let mut too_small = vec![0u8; 8];
    assert!(
        blit_pixmap_rect_to_shm(&src, &mut too_small, ShmTargetFormat::Abgr8888, 0, 0, 4, 4)
            .is_err()
    );
}

#[test]
fn test_copy_pixmap_rect_different_widths_preserves_rows() {
    let (sw, sh) = (16u32, 10u32);
    let (dw, dh) = (24u32, 12u32);
    let mut src = Pixmap::new(sw, sh).expect("src");
    for y in 0..sh {
        for x in 0..sw {
            let i = ((y * sw + x) * 4) as usize;
            let d = src.data_mut();
            d[i] = (x * 11) as u8;
            d[i + 1] = (y * 17) as u8;
            d[i + 2] = (x.wrapping_add(y) * 7) as u8;
            d[i + 3] = 255;
        }
    }

    let mut dst = Pixmap::new(dw, dh).expect("dst");
    copy_pixmap_rect(&src, &mut dst, 3, 2, 8, 5);

    for y in 0..dh {
        for x in 0..dw {
            let di = ((y * dw + x) * 4) as usize;
            if (3..11).contains(&x) && (2..7).contains(&y) {
                let si = ((y * sw + x) * 4) as usize;
                assert_eq!(&dst.data()[di..di + 4], &src.data()[si..si + 4]);
            } else {
                assert_eq!(&dst.data()[di..di + 4], &[0, 0, 0, 0]);
            }
        }
    }
}

#[test]
#[ignore]
fn bench_bake_dimmed_pixmap_4k() {
    let w = 3840u32;
    let h = 2160u32;
    let rgba: Vec<u8> = std::iter::repeat_n([200u8, 150, 100, 255], (w * h) as usize)
        .flatten()
        .collect();

    for _ in 0..2 {
        let _ = std::hint::black_box(
            bake_dimmed_pixmap(std::hint::black_box(&rgba), w, h, 0.5).expect("warmup bake"),
        );
    }

    let iters = 20u32;
    let start = std::time::Instant::now();
    for _ in 0..iters {
        let _ = std::hint::black_box(
            bake_dimmed_pixmap(std::hint::black_box(&rgba), w, h, 0.5).expect("bench bake"),
        );
    }
    let elapsed = start.elapsed();
    let avg_ms = elapsed.as_secs_f64() * 1000.0 / f64::from(iters);
    let mpix_per_s = (f64::from(w) * f64::from(h) / 1_000_000.0) / (avg_ms / 1000.0);
    println!(
        "bench_bake_dimmed_pixmap_4k: avg={avg_ms:.3} ms/frame, throughput={mpix_per_s:.1} MPix/s ({iters} iters, total={elapsed:?})"
    );
}
