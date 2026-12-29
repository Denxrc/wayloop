//! Unit tests for `wayloop_core::config`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::error::CoreError;
use std::fs;

#[test]
fn test_default_config() {
    let config = Config::default();
    assert_eq!(config.general.default_mode, CaptureMode::Lasso);
    assert_eq!(config.general.default_action, CaptureAction::Copy);
    assert_eq!(
        config.toolbar.actions,
        vec![
            CaptureAction::Copy,
            CaptureAction::Save,
            CaptureAction::Both,
            CaptureAction::Ocr,
            CaptureAction::Lens,
        ]
    );
    assert_eq!(config.security.overlay_idle_timeout_secs, 90);
    assert_eq!(config.security.max_ipc_payload_mb, 50);
    assert_eq!(config.selection.min_selection_px, 8);
    assert_eq!(config.selection.lasso_padding, 4);
}

#[test]
fn test_visual_search_engine_defaults_and_cycle() {
    assert_eq!(VisualSearchEngine::default(), VisualSearchEngine::Google);
    assert_eq!(
        VisualSearchEngine::Google.next(),
        VisualSearchEngine::GoogleLensV3
    );
    assert_eq!(
        VisualSearchEngine::GoogleLensV3.next(),
        VisualSearchEngine::Bing
    );
    assert_eq!(VisualSearchEngine::Bing.next(), VisualSearchEngine::Google);
    assert_eq!(VisualSearchEngine::Google.host(), "www.google.com");
    assert_eq!(VisualSearchEngine::GoogleLensV3.host(), "lens.google.com");
    assert_eq!(VisualSearchEngine::Bing.host(), "www.bing.com");

    let cfg = Config::default();
    assert_eq!(cfg.providers.google_lens.engine, VisualSearchEngine::Google);
    assert_eq!(
        cfg.providers.google_lens.allowed_domains,
        vec![
            "www.google.com".to_string(),
            "lens.google.com".to_string(),
            "www.bing.com".to_string(),
        ]
    );
}

#[test]
fn test_legacy_google_lens_config_without_engine_parses() {
    let toml_str = r#"
        [providers.google_lens]
        max_dimension = 1100
        upload_format = "jpeg"
        quality = 85
        timeout_secs = 10
        allowed_domains = ["lens.google.com", "www.google.com"]
    "#;
    let cfg = Config::from_toml(toml_str).expect("legacy config must parse cleanly");
    assert_eq!(cfg.providers.google_lens.engine, VisualSearchEngine::Google);
    assert_eq!(
        cfg.providers.google_lens.allowed_domains,
        vec!["lens.google.com".to_string(), "www.google.com".to_string()]
    );
}

#[test]
fn test_default_templates_document_engine_and_bare_hosts() {
    for lang in [ResolvedLanguage::En, ResolvedLanguage::Ru] {
        let tpl = default_config_template(lang);
        assert!(tpl.contains("google-lens-v3"));
        assert!(tpl.contains("www.google.com"));
        assert!(tpl.contains("www.bing.com"));
        assert!(tpl.contains("lens"));
    }
}

#[test]
fn test_parse_spec_config() {
    let toml_str = r##"
        [general]
        default_mode = "lasso"
        default_action = "copy"
        show_toolbar = true
        scroll_switches_action = true

        [security]
        overlay_idle_timeout_secs = 90
        overlay_kill_grace_ms = 200
        max_ipc_payload_mb = 50
        offline_only = false

        [toolbar]
        position = "top-center"
        margin = 16

        [selection]
        min_selection_px = 8
        lasso_padding = 4
        dim_opacity = 0.42
        stroke_width = 2.5

        [theme]
        background = "#181825E6"
        accent = "#38BDF8FF"
        foreground = "#F8FAFCFF"
        corner_radius = 12
        font_family = "Noto Sans"

        [storage]
        save_dir = "~/Pictures/Screenshots"
        filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"

        [providers.google_lens]
        max_dimension = 1100
        upload_format = "jpeg"
        quality = 85
        timeout_secs = 10
        allowed_domains = ["lens.google.com", "www.google.com"]

        [notifications]
        on_error = true
        on_save = true
        on_copy = false

        [result_window]
        backend = "toplevel"
        width = 460
        height = 540
    "##;

    let config = Config::from_toml(toml_str).expect("Spec config must parse successfully");
    assert_eq!(config.general.default_mode, CaptureMode::Lasso);
    assert_eq!(config.general.wheel_mode, WheelMode::Actions);
    assert_eq!(
        config.toolbar.position,
        ToolbarPosition::Preset(ToolbarPreset::TopCenter)
    );
    assert_eq!(config.providers.google_lens.quality, 85);
    assert_eq!(config.result_window.width, 460);
}

#[test]
fn test_parse_exact_coordinates_toolbar() {
    let toml_str = r#"
        [toolbar]
        position = { x = 640, y = 24 }
        margin = 12
    "#;

    let config = Config::from_toml(toml_str).expect("Exact coordinates must parse successfully");
    assert_eq!(
        config.toolbar.position,
        ToolbarPosition::Exact { x: 640, y: 24 }
    );
    assert_eq!(config.toolbar.margin, 12);
}

#[test]
fn test_resolved_save_dir_with_tilde() {
    let storage = StorageConfig {
        save_dir: "~/Pictures/Screenshots".to_string(),
        filename_format: "test.png".to_string(),
    };

    let resolved = storage.resolved_save_dir();
    if let Ok(home) = std::env::var("HOME") {
        assert_eq!(resolved, PathBuf::from(home).join("Pictures/Screenshots"));
    }
}

#[test]
fn test_language_preference_parsing() {
    let toml_ru = r#"
        [general]
        language = "ru"
    "#;
    let config_ru = Config::from_toml(toml_ru).expect("Parsing ru language");
    assert_eq!(config_ru.general.language, LanguagePreference::Ru);
    assert_eq!(config_ru.general.resolved_language(), ResolvedLanguage::Ru);

    let toml_en = r#"
        [general]
        language = "en"
    "#;
    let config_en = Config::from_toml(toml_en).expect("Parsing en language");
    assert_eq!(config_en.general.language, LanguagePreference::En);
    assert_eq!(config_en.general.resolved_language(), ResolvedLanguage::En);
}

#[test]
fn test_load_from_path_failure_handling() {
    let dir = std::env::temp_dir().join(format!("wayloop_cfg_test_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);

    let missing = dir.join("missing.toml");
    assert!(matches!(
        Config::load_from_path(&missing),
        Err(CoreError::Io { .. })
    ));

    let invalid = dir.join("invalid.toml");
    std::fs::write(&invalid, "[security\nmax_ipc_payload_mb = \"bad\"").expect("write invalid");
    assert!(matches!(
        Config::load_from_path(&invalid),
        Err(CoreError::Config(_))
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_effective_max_ipc_payload_bytes() {
    let mut sec = SecurityConfig::default();
    assert_eq!(sec.effective_max_ipc_payload_bytes(), 50 * 1024 * 1024);

    sec.max_ipc_payload_mb = 0;
    assert_eq!(sec.effective_max_ipc_payload_bytes(), 1024 * 1024);

    sec.max_ipc_payload_mb = u32::MAX;
    assert_eq!(sec.effective_max_ipc_payload_bytes(), u32::MAX);
}

#[test]
fn test_default_config_templates_parse_and_match_default() {
    let en = Config::from_toml(default_config_template(ResolvedLanguage::En))
        .expect("English template must parse cleanly");
    assert_eq!(en, Config::default());

    let ru = Config::from_toml(default_config_template(ResolvedLanguage::Ru))
        .expect("Russian template must parse cleanly");
    assert_eq!(ru, Config::default());
    assert!(ru.security.inhibit_shortcuts);
}

#[test]
fn test_write_default_config_atomic_and_respects_overwrite() {
    let dir = std::env::temp_dir().join(format!("wayloop_cfg_init_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let cfg_path = dir.join("nested").join("config.toml");

    let created = write_default_config(&cfg_path, ResolvedLanguage::En, false)
        .expect("Initial config creation must succeed");
    assert_eq!(created, ConfigInitOutcome::Created(cfg_path.clone()));

    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(&cfg_path).expect("Config metadata");
    assert_eq!(meta.mode() & 0o777, 0o600);

    // Customize content and verify overwrite=false preserves it.
    fs::write(&cfg_path, "[general]\nlanguage = \"ru\"\n").expect("Write custom config");
    let existing = write_default_config(&cfg_path, ResolvedLanguage::En, false)
        .expect("Non-overwrite call must return AlreadyExists");
    assert_eq!(existing, ConfigInitOutcome::AlreadyExists(cfg_path.clone()));
    assert!(
        fs::read_to_string(&cfg_path)
            .expect("Read custom config")
            .contains("language = \"ru\"")
    );

    // overwrite=true replaces with default template.
    let overwritten = write_default_config(&cfg_path, ResolvedLanguage::Ru, true)
        .expect("Overwrite call must succeed");
    assert_eq!(
        overwritten,
        ConfigInitOutcome::Overwritten(cfg_path.clone())
    );
    assert_eq!(
        fs::read_to_string(&cfg_path).expect("Read overwritten config"),
        default_config_template(ResolvedLanguage::Ru)
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_parse_all_capture_modes() {
    let cases = [
        ("rect", CaptureMode::Rect),
        ("lasso", CaptureMode::Lasso),
        ("smart", CaptureMode::Smart),
        ("cutout", CaptureMode::Cutout),
        ("ellipse", CaptureMode::Ellipse),
        ("rounded", CaptureMode::Rounded),
        ("full", CaptureMode::Full),
    ];

    for (raw, expected) in cases {
        let toml_str = format!("[general]\ndefault_mode = \"{}\"\n", raw);
        let cfg = Config::from_toml(&toml_str).expect("capture mode parses");
        assert_eq!(cfg.general.default_mode, expected);
    }

    let both_cfg = Config::from_toml("[general]\ndefault_action = \"both\"\n")
        .expect("both action must parse");
    assert_eq!(both_cfg.general.default_action, CaptureAction::Both);
}

#[test]
fn test_wheel_mode_parsing_and_legacy_migration() {
    assert_eq!(Config::default().general.wheel_mode, WheelMode::Modes);

    for (raw, expected) in [
        ("modes", WheelMode::Modes),
        ("actions", WheelMode::Actions),
        ("off", WheelMode::Off),
    ] {
        let cfg = Config::from_toml(&format!("[general]\nwheel_mode = \"{raw}\"\n"))
            .expect("wheel_mode parses");
        assert_eq!(cfg.general.wheel_mode, expected);
    }

    let legacy_on = Config::from_toml("[general]\nscroll_switches_action = true\n")
        .expect("legacy true parses");
    assert_eq!(legacy_on.general.wheel_mode, WheelMode::Actions);

    let legacy_off = Config::from_toml("[general]\nscroll_switches_action = false\n")
        .expect("legacy false parses");
    assert_eq!(legacy_off.general.wheel_mode, WheelMode::Off);

    let explicit_wins =
        Config::from_toml("[general]\nwheel_mode = \"modes\"\nscroll_switches_action = false\n")
            .expect("explicit wheel_mode wins");
    assert_eq!(explicit_wins.general.wheel_mode, WheelMode::Modes);
}

#[test]
fn test_config_save_and_reload_roundtrip() {
    let dir = std::env::temp_dir().join(format!("wayloop_cfg_save_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let cfg_path = dir.join("config.toml");

    let mut cfg = Config::default();
    cfg.toolbar.modes = vec![CaptureMode::Smart, CaptureMode::Rect, CaptureMode::Cutout];
    cfg.toolbar.show_labels = true;
    cfg.selection.dim_opacity = 0.65;

    cfg.save_to_path(&cfg_path)
        .expect("Saving config must succeed");

    use std::os::unix::fs::MetadataExt;
    assert_eq!(fs::metadata(&cfg_path).expect("meta").mode() & 0o777, 0o600);

    let reloaded = Config::load_from_path(&cfg_path).expect("Reloading saved config");
    assert_eq!(reloaded, cfg);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_clipboard_config_defaults_and_clamping() {
    let clip = ClipboardConfig::default();
    assert!(clip.enabled);
    assert!(!clip.persist);
    assert_eq!(clip.max_entries, 100);
    assert_eq!(clip.max_memory_mb, 64);
    assert_eq!(clip.max_entry_mb, 10);
    assert!(clip.ignore_passwords);
    assert_eq!(clip.ignore_mime_types, vec!["x-kde-passwordManagerHint"]);

    let low = ClipboardConfig {
        max_entries: 0,
        max_memory_mb: 0,
        max_entry_mb: 0,
        ..ClipboardConfig::default()
    };
    assert_eq!(low.effective_max_entries(), 10);
    assert_eq!(low.effective_max_memory_bytes(), 8 * 1024 * 1024);
    assert_eq!(low.effective_max_entry_bytes(), 1024 * 1024);

    let high = ClipboardConfig {
        max_entries: 10_000,
        max_memory_mb: 9_999,
        max_entry_mb: 999,
        ..ClipboardConfig::default()
    };
    assert_eq!(high.effective_max_entries(), 500);
    assert_eq!(high.effective_max_memory_bytes(), 512 * 1024 * 1024);
    assert_eq!(high.effective_max_entry_bytes(), 50 * 1024 * 1024);
}

#[test]
fn test_clipboard_config_toml_roundtrip_and_partial() {
    let full_toml = r#"
        [clipboard]
        enabled = false
        persist = true
        max_entries = 250
        max_memory_mb = 128
        max_entry_mb = 20
        ignore_passwords = false
        ignore_mime_types = ["x-kde-passwordManagerHint", "application/x-secret"]
    "#;
    let parsed = Config::from_toml(full_toml).expect("Full clipboard config must parse");
    assert!(!parsed.clipboard.enabled);
    assert!(parsed.clipboard.persist);
    assert_eq!(parsed.clipboard.max_entries, 250);
    assert_eq!(parsed.clipboard.max_memory_mb, 128);
    assert_eq!(parsed.clipboard.max_entry_mb, 20);
    assert!(!parsed.clipboard.ignore_passwords);
    assert_eq!(
        parsed.clipboard.ignore_mime_types,
        vec!["x-kde-passwordManagerHint", "application/x-secret"]
    );

    let partial = Config::from_toml("[clipboard]\n").expect("Empty clipboard section parses");
    assert_eq!(partial.clipboard, ClipboardConfig::default());

    let dir = std::env::temp_dir().join(format!("wayloop_cfg_clip_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let cfg_path = dir.join("config.toml");
    parsed
        .save_to_path(&cfg_path)
        .expect("Save clipboard config");
    let reloaded = Config::load_from_path(&cfg_path).expect("Reload clipboard config");
    assert_eq!(reloaded.clipboard, parsed.clipboard);
    let _ = fs::remove_dir_all(&dir);

    let invalid = Config::from_toml("[clipboard]\nmax_entries = \"abc\"\n");
    assert!(matches!(invalid, Err(CoreError::Config(_))));
}

#[test]
fn test_clipboard_default_history_path() {
    let has_xdg = std::env::var("XDG_STATE_HOME")
        .ok()
        .is_some_and(|v| !v.trim().is_empty());
    let has_home = std::env::var("HOME")
        .ok()
        .is_some_and(|v| !v.trim().is_empty());

    let path = ClipboardConfig::default_history_path();
    if has_xdg || has_home {
        let p =
            path.expect("default_history_path must return Some when XDG_STATE_HOME or HOME is set");
        assert!(
            p.ends_with("wayloop/clipboard_history.bin"),
            "unexpected history path: {p:?}"
        );
    } else {
        assert!(path.is_none());
    }
}

#[test]
fn test_load_from_path_or_default_propagates_permission_denied() {
    use std::os::unix::fs::PermissionsExt;

    if rustix::process::geteuid().as_raw() == 0 {
        return;
    }

    struct LockedDir(PathBuf);
    impl Drop for LockedDir {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let dir = std::env::temp_dir().join(format!("wayloop_cfg_eacces_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    let guard = LockedDir(dir.clone());
    fs::set_permissions(&guard.0, fs::Permissions::from_mode(0o000)).expect("chmod 000");

    let err = Config::load_from_path_or_default(&guard.0.join("config.toml"))
        .expect_err("EACCES must not silently fall back to Config::default()");
    assert!(
        matches!(err, CoreError::Io { .. }),
        "expected CoreError::Io, got {err:?}"
    );
}

#[test]
fn test_v13_config_without_ocr_section_loads_defaults() {
    let toml_str = r#"
        [general]
        default_mode = "rect"
        default_action = "copy"

        [notifications]
        on_error = true
        on_save = false
        on_copy = true
    "#;
    let cfg = Config::from_toml(toml_str).expect("v1.3.x config without [ocr] must parse");
    assert!(cfg.notifications.on_ocr);
    assert!(!cfg.notifications.on_save);
    assert!(cfg.notifications.on_copy);
    assert_eq!(cfg.ocr.timeout_secs, 15);
    assert_eq!(cfg.ocr.max_side_len, 1536);
    assert_eq!(cfg.ocr.min_confidence, 0.5);
    assert!(cfg.ocr.fix_homoglyphs);
    assert!(cfg.ocr.use_system_certs);
    assert!(cfg.ocr.mirror_base_url.is_empty());
    assert!(cfg.ocr.models_dir.is_empty());
}

#[test]
fn test_ocr_config_clamping_and_nan() {
    let low = OcrConfig {
        timeout_secs: 1,
        max_side_len: 10,
        min_confidence: -1.0,
        ..OcrConfig::default()
    };
    assert_eq!(low.effective_timeout_secs(), 5);
    assert_eq!(low.effective_max_side_len(), 320);
    assert_eq!(low.effective_min_confidence(), 0.0);

    let high = OcrConfig {
        timeout_secs: 999,
        max_side_len: 9999,
        min_confidence: 2.0,
        ..OcrConfig::default()
    };
    assert_eq!(high.effective_timeout_secs(), 120);
    assert_eq!(high.effective_max_side_len(), 4096);
    assert_eq!(high.effective_min_confidence(), 1.0);

    let nan_cfg = OcrConfig {
        min_confidence: f32::NAN,
        ..OcrConfig::default()
    };
    assert_eq!(nan_cfg.effective_min_confidence(), 0.5);

    let inf_cfg = OcrConfig {
        min_confidence: f32::INFINITY,
        ..OcrConfig::default()
    };
    assert_eq!(inf_cfg.effective_min_confidence(), 0.5);
}

#[test]
fn test_ocr_default_toolbar_includes_ocr() {
    assert_eq!(
        Config::default().toolbar.actions,
        vec![
            CaptureAction::Copy,
            CaptureAction::Save,
            CaptureAction::Both,
            CaptureAction::Ocr,
            CaptureAction::Lens,
        ]
    );
    let parsed = Config::from_toml("[general]\ndefault_action = \"ocr\"\n")
        .expect("default_action = ocr must parse");
    assert_eq!(parsed.general.default_action, CaptureAction::Ocr);
}

#[test]
fn test_ocr_models_dir_resolution() {
    assert_eq!(
        OcrConfig::resolve_models_dir_from("~/custom/models", Some("/xdg"), Some("/home/alice")),
        PathBuf::from("/home/alice/custom/models")
    );
    assert_eq!(
        OcrConfig::resolve_models_dir_from("~", Some("/xdg"), Some("/home/alice")),
        PathBuf::from("/home/alice")
    );
    assert_eq!(
        OcrConfig::resolve_models_dir_from("/opt/ppocrv5", Some("/xdg"), Some("/home/alice")),
        PathBuf::from("/opt/ppocrv5")
    );
    assert_eq!(
        OcrConfig::resolve_models_dir_from("", Some("/tmp/xdg-data"), Some("/home/alice")),
        PathBuf::from("/tmp/xdg-data/wayloop/models/ppocrv5")
    );
    assert_eq!(
        OcrConfig::resolve_models_dir_from("   ", Some("  "), Some("/home/alice")),
        PathBuf::from("/home/alice/.local/share/wayloop/models/ppocrv5")
    );
    assert_eq!(
        OcrConfig::resolve_models_dir_from("", None, Some("/home/alice")),
        PathBuf::from("/home/alice/.local/share/wayloop/models/ppocrv5")
    );
}

#[test]
fn test_templates_contain_ocr_section_and_parse() {
    for lang in [ResolvedLanguage::En, ResolvedLanguage::Ru] {
        let tpl = default_config_template(lang);
        assert!(tpl.contains("[ocr]"), "template {lang:?} missing [ocr]");
        assert!(
            tpl.contains("on_ocr = true"),
            "template {lang:?} missing on_ocr = true"
        );
        let cfg = Config::from_toml(tpl).expect("template with [ocr] must parse cleanly");
        assert!(cfg.notifications.on_ocr);
        assert_eq!(cfg.ocr, OcrConfig::default());
        assert!(cfg.toolbar.actions.contains(&CaptureAction::Ocr));
    }
}
