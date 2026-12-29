//! Unit tests for `wayloop_core::i18n`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn test_i18n_messages() {
    let en = get_messages(ResolvedLanguage::En);
    assert_eq!(en.cmd_daemon, "Run background daemon");
    assert_eq!(
        en.daemon_already_running,
        "Wayloop daemon is already running in another process. Exiting."
    );

    let ru = get_messages(ResolvedLanguage::Ru);
    assert_eq!(ru.cmd_daemon, "Запуск фонового демона");
    assert_eq!(
        ru.daemon_already_running,
        "Фоновый демон wayloop уже запущен другим процессом. Завершение работы."
    );
}

#[test]
fn test_stage2_messages_localized() {
    let en = get_messages(ResolvedLanguage::En);
    let ru = get_messages(ResolvedLanguage::Ru);

    let pairs = [
        (en.notify_saved_title, ru.notify_saved_title),
        (en.notify_saved_body_prefix, ru.notify_saved_body_prefix),
        (en.notify_copied_title, ru.notify_copied_title),
        (en.notify_copied_body, ru.notify_copied_body),
        (en.notify_error_title, ru.notify_error_title),
        (en.notify_action_unsupported, ru.notify_action_unsupported),
        (en.crop_invalid_payload, ru.crop_invalid_payload),
        (
            en.ipc_payload_too_large_prefix,
            ru.ipc_payload_too_large_prefix,
        ),
        (en.ipc_frame_too_large, ru.ipc_frame_too_large),
        (en.crop_accepted_dispatch, ru.crop_accepted_dispatch),
        (en.crop_copied_log, ru.crop_copied_log),
        (en.notify_clipboard_failed, ru.notify_clipboard_failed),
        (en.notify_save_failed, ru.notify_save_failed),
        (en.notify_internal_task_error, ru.notify_internal_task_error),
        (en.cli_invalid_crop_dims, ru.cli_invalid_crop_dims),
        (en.cli_payload_exceeds_limit, ru.cli_payload_exceeds_limit),
        (en.daemon_busy, ru.daemon_busy),
        (en.config_load_error, ru.config_load_error),
    ];

    for (en_str, ru_str) in pairs {
        assert!(!en_str.is_empty());
        assert!(!ru_str.is_empty());
        assert_ne!(en_str, ru_str);
    }
}

#[test]
fn test_stage3_messages_localized() {
    let en = get_messages(ResolvedLanguage::En);
    let ru = get_messages(ResolvedLanguage::Ru);

    let pairs = [
        (en.overlay_started, ru.overlay_started),
        (en.overlay_cancelled, ru.overlay_cancelled),
        (en.overlay_spawn_failed, ru.overlay_spawn_failed),
        (en.overlay_no_outputs, ru.overlay_no_outputs),
        (en.cmd_config, ru.cmd_config),
        (en.cmd_config_init, ru.cmd_config_init),
        (en.cmd_config_path, ru.cmd_config_path),
        (en.arg_config_force, ru.arg_config_force),
        (en.config_created, ru.config_created),
        (en.config_overwritten, ru.config_overwritten),
        (en.config_already_exists, ru.config_already_exists),
        (en.config_path_unavailable, ru.config_path_unavailable),
        (en.mode_smart, ru.mode_smart),
        (en.mode_rect, ru.mode_rect),
        (en.mode_lasso, ru.mode_lasso),
        (en.mode_cutout, ru.mode_cutout),
        (en.mode_ellipse, ru.mode_ellipse),
        (en.mode_rounded, ru.mode_rounded),
        (en.mode_full, ru.mode_full),
        (en.action_copy, ru.action_copy),
        (en.action_save, ru.action_save),
        (en.action_both, ru.action_both),
        (en.notify_both_title, ru.notify_both_title),
        (en.notify_both_body_prefix, ru.notify_both_body_prefix),
        (en.action_lens, ru.action_lens),
        (en.action_ai, ru.action_ai),
        (en.tooltip_settings, ru.tooltip_settings),
        (en.tooltip_close, ru.tooltip_close),
        (en.settings_title_modes, ru.settings_title_modes),
        (en.settings_position, ru.settings_position),
        (en.settings_dim, ru.settings_dim),
        (en.settings_scroll, ru.settings_scroll),
        (en.wheel_modes, ru.wheel_modes),
        (en.wheel_actions, ru.wheel_actions),
        (en.settings_inhibit, ru.settings_inhibit),
        (en.settings_labels, ru.settings_labels),
        (en.settings_save, ru.settings_save),
        (en.settings_saved, ru.settings_saved),
        (en.pos_top_center, ru.pos_top_center),
        (en.pos_bottom_center, ru.pos_bottom_center),
        (en.pos_top_left, ru.pos_top_left),
        (en.pos_top_right, ru.pos_top_right),
        (en.pos_bottom_left, ru.pos_bottom_left),
        (en.pos_bottom_right, ru.pos_bottom_right),
        (en.pos_custom, ru.pos_custom),
        (en.overlay_idle_timeout, ru.overlay_idle_timeout),
        (en.tab_toolbar, ru.tab_toolbar),
        (en.tab_selection, ru.tab_selection),
        (en.tab_theme, ru.tab_theme),
        (en.tab_system, ru.tab_system),
        (en.settings_actions, ru.settings_actions),
        (en.settings_default_mode, ru.settings_default_mode),
        (en.settings_default_action, ru.settings_default_action),
        (en.settings_margin, ru.settings_margin),
        (en.settings_show_toolbar, ru.settings_show_toolbar),
        (en.settings_language, ru.settings_language),
        (en.lang_auto, ru.lang_auto),
        (en.settings_stroke_width, ru.settings_stroke_width),
        (en.settings_corner_radius, ru.settings_corner_radius),
        (en.settings_lasso_padding, ru.settings_lasso_padding),
        (en.settings_min_selection, ru.settings_min_selection),
        (en.settings_palette, ru.settings_palette),
        (en.settings_accent_hex, ru.settings_accent_hex),
        (en.settings_colors_file, ru.settings_colors_file),
        (en.settings_font_family, ru.settings_font_family),
        (en.settings_termonet_ok, ru.settings_termonet_ok),
        (en.settings_termonet_missing, ru.settings_termonet_missing),
        (en.settings_reload, ru.settings_reload),
        (en.settings_default_btn, ru.settings_default_btn),
        (en.settings_save_dir, ru.settings_save_dir),
        (en.settings_filename_fmt, ru.settings_filename_fmt),
        (en.settings_idle_timeout, ru.settings_idle_timeout),
        (en.settings_max_ipc, ru.settings_max_ipc),
        (en.settings_offline_only, ru.settings_offline_only),
        (en.settings_notify_save, ru.settings_notify_save),
        (en.settings_notify_copy, ru.settings_notify_copy),
        (en.settings_notify_error, ru.settings_notify_error),
        (en.settings_reset, ru.settings_reset),
        (en.settings_edit_hint, ru.settings_edit_hint),
        (en.settings_disabled, ru.settings_disabled),
        (en.settings_motion, ru.settings_motion),
        (en.motion_expressive, ru.motion_expressive),
        (en.motion_standard, ru.motion_standard),
        (en.settings_font_size, ru.settings_font_size),
    ];

    for (en_str, ru_str) in pairs {
        assert!(!en_str.is_empty());
        assert!(!ru_str.is_empty());
        assert_ne!(en_str, ru_str);
    }
}

#[test]
fn test_clipboard_messages_localized() {
    let en = get_messages(ResolvedLanguage::En);
    let ru = get_messages(ResolvedLanguage::Ru);

    let pairs = [
        (en.cmd_clip, ru.cmd_clip),
        (en.cmd_clip_open, ru.cmd_clip_open),
        (en.cmd_clip_list, ru.cmd_clip_list),
        (en.cmd_clip_select, ru.cmd_clip_select),
        (en.cmd_clip_delete, ru.cmd_clip_delete),
        (en.cmd_clip_pin, ru.cmd_clip_pin),
        (en.cmd_clip_unpin, ru.cmd_clip_unpin),
        (en.cmd_clip_clear, ru.cmd_clip_clear),
        (en.arg_clip_limit, ru.arg_clip_limit),
        (en.arg_clip_json, ru.arg_clip_json),
        (en.arg_clip_id, ru.arg_clip_id),
        (en.arg_clip_all, ru.arg_clip_all),
        (en.clip_picker_started, ru.clip_picker_started),
        (en.clip_picker_cancelled, ru.clip_picker_cancelled),
        (en.clip_picker_spawn_failed, ru.clip_picker_spawn_failed),
        (en.clip_not_found, ru.clip_not_found),
        (en.clip_selected, ru.clip_selected),
        (en.clip_deleted, ru.clip_deleted),
        (en.clip_pinned, ru.clip_pinned),
        (en.clip_unpinned, ru.clip_unpinned),
        (en.clip_cleared, ru.clip_cleared),
        (en.clip_empty, ru.clip_empty),
        (en.config_reloaded, ru.config_reloaded),
        (en.tab_clipboard, ru.tab_clipboard),
        (en.settings_clip_enabled, ru.settings_clip_enabled),
        (en.settings_clip_persist, ru.settings_clip_persist),
        (en.settings_clip_ignore_pw, ru.settings_clip_ignore_pw),
        (en.settings_clip_max_entries, ru.settings_clip_max_entries),
        (en.settings_clip_max_mem, ru.settings_clip_max_mem),
        (en.settings_clip_max_entry, ru.settings_clip_max_entry),
        (en.clip_search_placeholder, ru.clip_search_placeholder),
        (en.clip_filter_all, ru.clip_filter_all),
        (en.clip_filter_text, ru.clip_filter_text),
        (en.clip_filter_images, ru.clip_filter_images),
        (en.clip_filter_pinned, ru.clip_filter_pinned),
        (en.clip_clear_btn, ru.clip_clear_btn),
        (en.clip_clear_confirm, ru.clip_clear_confirm),
        (en.clip_mode_ram, ru.clip_mode_ram),
        (en.clip_mode_disk, ru.clip_mode_disk),
        (en.clip_hints, ru.clip_hints),
        (en.clip_empty_state, ru.clip_empty_state),
        (en.clip_no_matches, ru.clip_no_matches),
        (en.clip_just_now, ru.clip_just_now),
        (en.clip_min_ago, ru.clip_min_ago),
        (en.clip_hr_ago, ru.clip_hr_ago),
        (en.clip_day_ago, ru.clip_day_ago),
        (en.clip_kind_text, ru.clip_kind_text),
        (en.clip_kind_image, ru.clip_kind_image),
    ];

    for (en_str, ru_str) in pairs {
        assert!(!en_str.is_empty());
        assert!(!ru_str.is_empty());
        assert_ne!(en_str, ru_str);
    }
}

#[test]
fn test_stage4_messages_localized() {
    let en = get_messages(ResolvedLanguage::En);
    let ru = get_messages(ResolvedLanguage::Ru);

    assert!(!en.engine_bing.is_empty());
    assert!(!ru.engine_bing.is_empty());

    let pairs = [
        (en.engine_google, ru.engine_google),
        (en.engine_google_lens_v3, ru.engine_google_lens_v3),
        (en.action_bing, ru.action_bing),
        (en.settings_search_engine, ru.settings_search_engine),
        (en.trampoline_title, ru.trampoline_title),
        (en.trampoline_searching, ru.trampoline_searching),
        (en.trampoline_noscript, ru.trampoline_noscript),
        (en.trampoline_error_prefix, ru.trampoline_error_prefix),
        (en.trampoline_manual_submit, ru.trampoline_manual_submit),
        (en.lens_opened, ru.lens_opened),
        (en.lens_offline_blocked, ru.lens_offline_blocked),
        (en.lens_disallowed_domain, ru.lens_disallowed_domain),
        (en.lens_hint_bare_host, ru.lens_hint_bare_host),
        (en.lens_hint_missing_www, ru.lens_hint_missing_www),
        (en.lens_hint_add_host, ru.lens_hint_add_host),
        (en.lens_hint_found, ru.lens_hint_found),
        (en.lens_hint_expected, ru.lens_hint_expected),
        (en.lens_browser_failed, ru.lens_browser_failed),
        (en.lens_exit_code, ru.lens_exit_code),
        (en.lens_seconds_short, ru.lens_seconds_short),
        (en.lens_timeout, ru.lens_timeout),
        (en.lens_client_failed, ru.lens_client_failed),
        (en.lens_image_failed, ru.lens_image_failed),
    ];

    for (en_str, ru_str) in pairs {
        assert!(!en_str.is_empty());
        assert!(!ru_str.is_empty());
        assert_ne!(en_str, ru_str);
    }
}

#[test]
fn test_ocr_messages_localized() {
    let en = get_messages(ResolvedLanguage::En);
    let ru = get_messages(ResolvedLanguage::Ru);

    let pairs = [
        (en.action_ocr, ru.action_ocr),
        (en.cmd_ocr, ru.cmd_ocr),
        (en.cmd_ocr_download, ru.cmd_ocr_download),
        (en.cmd_ocr_status, ru.cmd_ocr_status),
        (en.cmd_ocr_install, ru.cmd_ocr_install),
        (en.cmd_ocr_path, ru.cmd_ocr_path),
        (en.cmd_ocr_remove, ru.cmd_ocr_remove),
        (en.arg_ocr_mirror, ru.arg_ocr_mirror),
        (en.arg_ocr_from_dir, ru.arg_ocr_from_dir),
        (en.arg_ocr_skip_verify, ru.arg_ocr_skip_verify),
        (en.arg_ocr_verify, ru.arg_ocr_verify),
        (en.arg_ocr_image, ru.arg_ocr_image),
        (en.arg_ocr_json, ru.arg_ocr_json),
        (en.arg_ocr_no_copy, ru.arg_ocr_no_copy),
        (en.arg_ocr_force, ru.arg_ocr_force),
        (en.ocr_models_ready, ru.ocr_models_ready),
        (en.ocr_models_present, ru.ocr_models_present),
        (en.ocr_models_downloaded, ru.ocr_models_downloaded),
        (en.ocr_no_text, ru.ocr_no_text),
        (
            en.settings_ocr_fix_homoglyphs,
            ru.settings_ocr_fix_homoglyphs,
        ),
        (en.settings_notify_ocr, ru.settings_notify_ocr),
        (en.notify_ocr_copied_title, ru.notify_ocr_copied_title),
        (en.notify_ocr_empty_title, ru.notify_ocr_empty_title),
        (en.notify_ocr_empty_body, ru.notify_ocr_empty_body),
        (en.ocr_models_missing, ru.ocr_models_missing),
        (en.ocr_timeout, ru.ocr_timeout),
        (en.ocr_invalid_image, ru.ocr_invalid_image),
        (en.ocr_failed, ru.ocr_failed),
        (en.ocr_offline_blocked, ru.ocr_offline_blocked),
        (en.ocr_busy, ru.ocr_busy),
        (en.ocr_feature_disabled, ru.ocr_feature_disabled),
        (en.ocr_models_installed, ru.ocr_models_installed),
        (en.ocr_models_removed, ru.ocr_models_removed),
        (en.ocr_checksum_failed, ru.ocr_checksum_failed),
    ];

    for (en_str, ru_str) in pairs {
        assert!(!en_str.is_empty());
        assert!(!ru_str.is_empty());
        assert_ne!(en_str, ru_str);
    }
}
