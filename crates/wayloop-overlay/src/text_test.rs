#![allow(clippy::expect_used, clippy::unwrap_used)]

use super::*;

#[test]
fn test_text_renderer_measure_and_draw_smoke() {
    let renderer = TextRenderer::load_system_font("Inter");
    let mut pixmap = Pixmap::new(260, 80).expect("allocate pixmap");
    let (w, h) = renderer.measure_text("Привет Wayloop", 14.0);
    renderer.draw_text(
        &mut pixmap,
        8.0,
        8.0,
        "Привет Wayloop",
        14.0,
        (255, 255, 255, 255),
    );
    let (mw, mh) = renderer.measure_text_medium("Заголовок", 12.0);
    renderer.draw_text_medium(
        &mut pixmap,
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
        renderer.draw_text(
            &mut pixmap,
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
    empty.draw_text(&mut pixmap, 4.0, 4.0, "hello", 14.0, (255, 255, 255, 255));
    empty.draw_text_medium(&mut pixmap, 4.0, 16.0, "world", 14.0, (255, 255, 255, 255));
    assert!(pixmap.data().iter().all(|&b| b == 0));

    let loaded = TextRenderer::load_system_font("Inter");
    for px in [0.0, -10.0, f32::NAN] {
        let _ = loaded.measure_text("Wayloop", px);
        loaded.draw_text(&mut pixmap, 4.0, 4.0, "Wayloop", px, (255, 255, 255, 255));
    }
    let _ = loaded.measure_text("", 14.0);
    loaded.draw_text(
        &mut pixmap,
        -500.0,
        -500.0,
        "OOB",
        14.0,
        (255, 255, 255, 255),
    );
    loaded.draw_text(&mut pixmap, 500.0, 500.0, "OOB", 14.0, (255, 255, 255, 255));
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
