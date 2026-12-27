#![allow(clippy::expect_used, clippy::unwrap_used)]

use super::*;
use tiny_skia::Pixmap;

#[test]
fn test_text_renderer_measure_and_draw_smoke() {
    let renderer = TextRenderer::load_system_font("Inter");
    let mut pixmap = Pixmap::new(260, 80).expect("allocate pixmap");
    let (w, h) = renderer.measure_text("Привет Wayloop", 14.0);
    renderer.draw_text_mut(
        &mut pixmap.as_mut(),
        8.0,
        8.0,
        "Привет Wayloop",
        14.0,
        (255, 255, 255, 255),
    );
    let (mw, mh) = renderer.measure_text_medium("Заголовок", 12.0);
    renderer.draw_text_medium_mut(
        &mut pixmap.as_mut(),
        8.0,
        36.0,
        "Заголовок",
        12.0,
        (168, 199, 250, 255),
    );
    if renderer.is_loaded() {
        assert!(w > 0.0 && h > 0.0);
        assert!(mw > 0.0 && mh > 0.0);
        assert!(pixmap.data().iter().any(|&b| b != 0));
        let count_after_first = renderer.cached_glyph_count();
        assert!(count_after_first > 0);
        // Second draw hits cache without duplicating entries.
        renderer.draw_text_mut(
            &mut pixmap.as_mut(),
            8.0,
            8.0,
            "Привет Wayloop",
            14.0,
            (255, 255, 255, 255),
        );
        assert_eq!(renderer.cached_glyph_count(), count_after_first);
    }
}

#[test]
fn test_text_renderer_empty_invalid_size_and_oob_draw_no_panic() {
    let empty = TextRenderer::empty();
    assert!(!empty.is_loaded());
    assert_eq!(empty.measure_text("hello", 14.0), (0.0, 0.0));
    assert_eq!(empty.measure_text_medium("hello", 14.0), (0.0, 0.0));

    let mut pixmap = Pixmap::new(64, 32).expect("allocate pixmap");
    empty.draw_text_mut(
        &mut pixmap.as_mut(),
        4.0,
        4.0,
        "hello",
        14.0,
        (255, 255, 255, 255),
    );
    empty.draw_text_medium_mut(
        &mut pixmap.as_mut(),
        4.0,
        16.0,
        "world",
        14.0,
        (255, 255, 255, 255),
    );
    assert!(pixmap.data().iter().all(|&b| b == 0));

    let loaded = TextRenderer::load_system_font("Inter");
    for px in [0.0, -10.0, f32::NAN] {
        let _ = loaded.measure_text("Wayloop", px);
        loaded.draw_text_mut(
            &mut pixmap.as_mut(),
            4.0,
            4.0,
            "Wayloop",
            px,
            (255, 255, 255, 255),
        );
    }
    let _ = loaded.measure_text("", 14.0);
    loaded.draw_text_mut(
        &mut pixmap.as_mut(),
        -500.0,
        -500.0,
        "OOB",
        14.0,
        (255, 255, 255, 255),
    );
    loaded.draw_text_mut(
        &mut pixmap.as_mut(),
        500.0,
        500.0,
        "OOB",
        14.0,
        (255, 255, 255, 255),
    );
}

#[test]
fn test_variable_font_paths_excluded() {
    assert!(is_variable_font_path(Path::new(
        "/usr/share/fonts/inter/InterVariable.ttf"
    )));
    assert!(!is_variable_font_path(Path::new(
        "/usr/share/fonts/inter/Inter.ttc"
    )));
    assert!(!is_variable_font_path(Path::new(
        "/usr/share/fonts/open-sans/OpenSans-Regular.ttf"
    )));
}

#[test]
fn test_draw_text_mut_and_medium_mut_smoke() {
    let renderer = TextRenderer::load_system_font("Inter");
    let mut backing = vec![0u8; 260 * 80 * 4];
    let mut pm = PixmapMut::from_bytes(&mut backing, 260, 80).expect("pixmap mut");
    renderer.draw_text_mut(&mut pm, 8.0, 8.0, "Привет", 14.0, (255, 255, 255, 255));
    renderer.draw_text_medium_mut(&mut pm, 8.0, 36.0, "Wayloop", 13.0, (168, 199, 250, 255));
    if renderer.is_loaded() {
        assert!(backing.iter().any(|&b| b != 0));
    }
}

#[test]
fn test_gamma_lut_matches_powf_for_all_values() {
    for (gamma, lut) in [(0.78f32, &*GAMMA_LIGHT_LUT), (0.92f32, &*GAMMA_DARK_LUT)] {
        for i in 0u16..=255 {
            let expected = ((f32::from(i as u8) / 255.0).powf(gamma) * 255.0).round() as u8;
            assert_eq!(
                lut[usize::from(i)],
                expected,
                "gamma {gamma} mismatch at {i}"
            );
        }
    }
}

#[test]
fn test_truncate_and_tail_truncate_fit_ascii_and_cyrillic() {
    let renderer = TextRenderer::load_system_font("Inter");
    if !renderer.is_loaded() {
        return;
    }

    let sample = "Привет мир — длинная строка Wayloop 123456";
    let (full_w, _) = renderer.measure_text(sample, 13.0);

    // Fits as-is without ellipsis.
    assert_eq!(
        renderer.truncate_text_fit(sample, 13.0, full_w + 1.0, false),
        sample
    );
    assert_eq!(
        renderer.tail_truncate_fit(sample, 13.0, full_w + 1.0),
        sample
    );

    // Truncated output ends/starts with ellipsis and stays within width budget.
    let budget = full_w * 0.45;
    let head = renderer.truncate_text_fit(sample, 13.0, budget, false);
    assert!(head.ends_with('…'));
    assert!(renderer.measure_text(&head, 13.0).0 <= budget + 0.5);

    let tail = renderer.tail_truncate_fit(sample, 13.0, budget);
    assert!(tail.starts_with('…'));
    assert!(renderer.measure_text(&tail, 13.0).0 <= budget + 0.5);

    // Tight/zero budgets never panic.
    assert_eq!(renderer.truncate_text_fit(sample, 13.0, 0.0, false), "");
    assert_eq!(renderer.tail_truncate_fit(sample, 13.0, 0.0), "…");
}
