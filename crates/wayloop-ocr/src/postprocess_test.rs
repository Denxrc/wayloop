#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn test_homoglyph_fixes_spike_examples() {
    assert_eq!(
        normalize_mixed_script_homoglyphs("Wауlоор v1.3.1 — быстрый скриншотер под Wаyland."),
        "Wayloop v1.3.1 — быстрый скриншотер под Wayland."
    );
    assert_eq!(
        normalize_mixed_script_homoglyphs("Скопировать токен: wауIоор_2026-ok"),
        "Скопировать токен: wayloop_2026-ok"
    );
    assert_eq!(
        normalize_mixed_script_homoglyphs("Прозрачный сutout-режим"),
        "Прозрачный cutout-режим"
    );
}

#[test]
fn test_homoglyph_fixes_cyrillic_word_with_latin_lookalike() {
    assert_eq!(normalize_mixed_script_homoglyphs("привeт"), "привет");
    assert_eq!(normalize_mixed_script_homoglyphs("Сeрвeр"), "Сервер");
    assert_eq!(normalize_mixed_script_homoglyphs("рaботa"), "работа");
}

#[test]
fn test_homoglyph_preserves_pure_ascii_and_acronyms() {
    let input = "getId useInterval AI IO ID UI Ilya CI CLI";
    assert_eq!(normalize_mixed_script_homoglyphs(input), input);

    let pure_ru = "Привет мир ёжик йод ъыьэюя";
    assert_eq!(normalize_mixed_script_homoglyphs(pure_ru), pure_ru);
}

#[test]
fn test_homoglyph_mixed_camelcase_tradeoff_documented() {
    assert_eq!(normalize_mixed_script_homoglyphs("gеtId"), "getld");
}

#[test]
fn test_homoglyph_preserves_whitespace_and_indentation() {
    let input = "  \tWауlоор\n    сutout-режим\r\n\tпривeт  ";
    assert_eq!(
        normalize_mixed_script_homoglyphs(input),
        "  \tWayloop\n    cutout-режим\r\n\tпривет  "
    );
}

#[test]
fn test_homoglyph_leaves_ambiguous_or_mixed_exclusive_untouched() {
    assert_eq!(normalize_mixed_script_homoglyphs("gж"), "gж");
    assert_eq!(normalize_mixed_script_homoglyphs("АаA"), "АаA");
}

#[test]
fn test_assemble_text_joins_spans_and_lines() {
    let lines = vec![
        vec!["fn".to_string(), "main()".to_string(), "{".to_string()],
        vec!["println!(\"hi\");".to_string()],
        vec!["}".to_string()],
    ];
    assert_eq!(assemble_text(&lines), "fn main() {\nprintln!(\"hi\");\n}");

    assert_eq!(assemble_text(&[]), "");
    assert_eq!(
        assemble_text(&[vec!["".to_string()], vec!["ok".to_string()]]),
        "ok"
    );
}
