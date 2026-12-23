#![allow(clippy::expect_used, clippy::unwrap_used)]

use super::*;
use crate::config::ThemeConfig;

#[test]
fn test_parse_hex_color_formats_and_invalid() {
    assert_eq!(parse_hex_color("#A8C7FA"), Some((0xA8, 0xC7, 0xFA, 0xFF)));
    assert_eq!(parse_hex_color("#111318F0"), Some((0x11, 0x13, 0x18, 0xF0)));
    assert_eq!(parse_hex_color("0f8"), Some((0x00, 0xFF, 0x88, 0xFF)));
    assert_eq!(parse_hex_color("#abc"), Some((0xAA, 0xBB, 0xCC, 0xFF)));
    assert_eq!(parse_hex_color("12345"), None);
    assert_eq!(parse_hex_color("#GGGGGG"), None);
    assert_eq!(parse_hex_color(""), None);
}

#[test]
fn test_termonet_colors_toml_table_and_flat_and_partial() {
    let with_table = r##"
[colors]
primary = "#d0bcff"
on_primary = "#381e72"
primary_container = "#4f378b"
on_primary_container = "#eaddff"
secondary = "#ccc2dc"
surface = "#141218"
on_surface = "#e6e0e9"
error = "#f2b8b5"
outline = "#938f99"
"##;
    let pal = parse_termonet_palette_toml(with_table).expect("parse [colors] table");
    assert_eq!(pal.primary, (0xD0, 0xBC, 0xFF, 0xFF));
    assert_eq!(pal.surface, (0x14, 0x12, 0x18, 0xFF));
    assert!(!pal.is_light);
    // Omitted role falls back cleanly to default palette.
    assert_eq!(pal.on_error, MaterialPalette::material_blue().on_error);

    let flat_light = r##"
primary = "#1b5ec7"
surface = "#fef7ff"
"##;
    let light_pal = parse_termonet_palette_toml(flat_light).expect("parse flat light");
    assert_eq!(light_pal.primary, (0x1B, 0x5E, 0xC7, 0xFF));
    assert!(light_pal.is_light);
    assert_eq!(
        light_pal.on_surface,
        MaterialPalette::material_light().on_surface
    );

    assert!(parse_termonet_palette_toml("[colors]\nunknown = \"#ffffff\"").is_none());
    assert!(parse_termonet_palette_toml("not valid toml = [[[").is_none());
}

#[test]
fn test_derive_m3_palette_from_seed_dark_and_light_contrast() {
    let seed = (0x2A, 0x9D, 0x8F, 0xFF);
    let dark = derive_m3_palette_from_seed(seed, true);
    let light = derive_m3_palette_from_seed(seed, false);

    assert!(!dark.is_light);
    assert!(light.is_light);
    assert!(relative_luminance(dark.on_surface) > relative_luminance(dark.surface));
    assert!(relative_luminance(light.on_surface) < relative_luminance(light.surface));
    assert!(relative_luminance(dark.primary) > relative_luminance(dark.on_primary));
    assert!(relative_luminance(light.on_primary) > relative_luminance(light.primary));
}

#[test]
fn test_resolve_theme_termonet_fallback_when_missing() {
    let cfg = ThemeConfig {
        preset: ThemePreset::Termonet,
        colors_file: "/nonexistent/wayloop/termonet_colors_missing.toml".to_string(),
        ..Default::default()
    };
    let resolved = resolve_theme(&cfg);
    assert!(!resolved.termonet_loaded);
    assert_eq!(resolved.palette, MaterialPalette::material_blue());
}

#[test]
fn test_resolve_theme_all_presets_and_termonet_file_load() {
    let blue = resolve_theme(&ThemeConfig {
        preset: ThemePreset::MaterialBlue,
        ..Default::default()
    });
    assert_eq!(blue.palette, MaterialPalette::material_blue());
    assert!(!blue.termonet_loaded);

    let light = resolve_theme(&ThemeConfig {
        preset: ThemePreset::MaterialLight,
        ..Default::default()
    });
    assert!(light.palette.is_light);
    assert!(!light.termonet_loaded);

    let lavender = resolve_theme(&ThemeConfig {
        preset: ThemePreset::MaterialLavender,
        ..Default::default()
    });
    assert_ne!(lavender.palette, MaterialPalette::material_blue());
    assert!(!lavender.termonet_loaded);

    let sage = resolve_theme(&ThemeConfig {
        preset: ThemePreset::MaterialSage,
        ..Default::default()
    });
    assert_ne!(sage.palette, MaterialPalette::material_blue());
    assert!(!sage.termonet_loaded);

    let custom_valid = resolve_theme(&ThemeConfig {
        preset: ThemePreset::Custom,
        accent: "#2A9D8F".to_string(),
        ..Default::default()
    });
    assert_ne!(custom_valid.palette, MaterialPalette::material_blue());

    let custom_invalid = resolve_theme(&ThemeConfig {
        preset: ThemePreset::Custom,
        accent: "invalid".to_string(),
        ..Default::default()
    });
    assert_eq!(
        custom_invalid.palette,
        derive_m3_palette_from_seed((0xA8, 0xC7, 0xFA, 0xFF), true)
    );

    let temp_path = std::env::temp_dir().join(format!(
        "wayloop_theme_termonet_{}.toml",
        std::process::id()
    ));
    std::fs::write(
        &temp_path,
        "[colors]\nprimary = \"#ff5500\"\nsurface = \"#101010\"\n",
    )
    .expect("write temp termonet colors");

    let termonet = resolve_theme(&ThemeConfig {
        preset: ThemePreset::Termonet,
        colors_file: temp_path.to_string_lossy().into_owned(),
        ..Default::default()
    });
    assert!(termonet.termonet_loaded);
    assert_eq!(termonet.palette.primary, (0xFF, 0x55, 0x00, 0xFF));

    let _ = std::fs::remove_file(&temp_path);
}
