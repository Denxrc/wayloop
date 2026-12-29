//! Internationalization and localized messages module for Wayloop.

mod en;
mod ru;

use crate::config::ResolvedLanguage;
use en::EN_MESSAGES;
use ru::RU_MESSAGES;

/// Set of user-facing interface text messages for a specific language.
#[derive(Debug, Clone, Copy)]
pub struct Messages {
    /// Utility description.
    pub cli_about: &'static str,
    /// Daemon command description.
    pub cmd_daemon: &'static str,
    /// Capture command description.
    pub cmd_capture: &'static str,
    /// Status command description.
    pub cmd_status: &'static str,
    /// Stop command description.
    pub cmd_stop: &'static str,
    /// Description for `--mode` parameter.
    pub arg_mode: &'static str,
    /// Description for `--action` parameter.
    pub arg_action: &'static str,
    /// Description for `--no-toolbar` flag.
    pub arg_no_toolbar: &'static str,
    /// Description for `-h, --help` option.
    pub opt_help: &'static str,
    /// Description for `-V, --version` option.
    pub opt_version: &'static str,
    /// Active daemon status message.
    pub daemon_active: &'static str,
    /// Inactive daemon message.
    pub daemon_not_running: &'static str,
    /// Daemon stopping message.
    pub daemon_stopping: &'static str,
    /// Message when another daemon instance is already active.
    pub daemon_already_running: &'static str,
    /// Daemon initialization message.
    pub daemon_initializing: &'static str,
    /// Daemon listening message.
    pub daemon_listening: &'static str,
    /// Daemon shutdown via OS signal message.
    pub daemon_signal_shutdown: &'static str,
    /// Daemon shutdown via IPC command message.
    pub daemon_ipc_shutdown: &'static str,
    /// Daemon stopped gracefully message.
    pub daemon_stopped: &'static str,
    /// Capture request accepted message.
    pub capture_accepted: &'static str,
    /// Screenshot saved successfully message.
    pub capture_saved: &'static str,
    /// No Wayland compositor message.
    pub capture_no_compositor: &'static str,
    /// Direct full-screen capture in progress message.
    pub direct_capture_in_progress: &'static str,
    /// Daemon stop error message.
    pub daemon_stop_error: &'static str,
    /// Daemon unreachable message.
    pub daemon_unreachable: &'static str,
    /// Daemon socket unreachable message.
    pub daemon_socket_unreachable: &'static str,
    /// Capture processing error message.
    pub capture_error: &'static str,
    /// Unexpected daemon response message.
    pub unexpected_response: &'static str,
    /// Desktop notification title when a screenshot is saved.
    pub notify_saved_title: &'static str,
    /// Desktop notification body prefix when a screenshot is saved.
    pub notify_saved_body_prefix: &'static str,
    /// Desktop notification title when a screenshot is copied to clipboard.
    pub notify_copied_title: &'static str,
    /// Desktop notification body when a screenshot is copied to clipboard.
    pub notify_copied_body: &'static str,
    /// Desktop notification title for errors.
    pub notify_error_title: &'static str,
    /// Message when a requested capture action is not available in the current stage.
    pub notify_action_unsupported: &'static str,
    /// Message when SubmitCrop carries invalid dimensions or non-PNG payload.
    pub crop_invalid_payload: &'static str,
    /// Prefix when crop byte length exceeds configured IPC limit.
    pub ipc_payload_too_large_prefix: &'static str,
    /// Message when incoming IPC frame exceeds configured limit.
    pub ipc_frame_too_large: &'static str,
    /// Log message when PNG crop is accepted and worker dispatched.
    pub crop_accepted_dispatch: &'static str,
    /// Log message when PNG crop is published to clipboard.
    pub crop_copied_log: &'static str,
    /// Notification body when copying screenshot to clipboard fails.
    pub notify_clipboard_failed: &'static str,
    /// Notification body when saving screenshot to disk fails.
    pub notify_save_failed: &'static str,
    /// Notification body when a background task panics or fails unexpectedly.
    pub notify_internal_task_error: &'static str,
    /// CLI error when crop dimensions or payload size are zero.
    pub cli_invalid_crop_dims: &'static str,
    /// CLI error when PNG payload exceeds configured IPC limit.
    pub cli_payload_exceeds_limit: &'static str,
    /// Error message when daemon reaches concurrent crop worker limit.
    pub daemon_busy: &'static str,
    /// Error message when configuration file exists but fails to parse or read.
    pub config_load_error: &'static str,
    /// Log/status message when the interactive capture overlay is launched.
    pub overlay_started: &'static str,
    /// Log/status message when the interactive capture overlay is cancelled.
    pub overlay_cancelled: &'static str,
    /// Error message when spawning the overlay child process fails.
    pub overlay_spawn_failed: &'static str,
    /// Error message when no Wayland outputs are available for the overlay.
    pub overlay_no_outputs: &'static str,
    /// Config subcommand description.
    pub cmd_config: &'static str,
    /// Config init subcommand description.
    pub cmd_config_init: &'static str,
    /// Config path subcommand description.
    pub cmd_config_path: &'static str,
    /// Description for `--force` flag of `config init`.
    pub arg_config_force: &'static str,
    /// Log message when default config.toml is created.
    pub config_created: &'static str,
    /// Log message when existing config.toml is overwritten with defaults.
    pub config_overwritten: &'static str,
    /// Log message when config.toml already exists during `config init`.
    pub config_already_exists: &'static str,
    /// Error message when neither XDG_CONFIG_HOME nor HOME is set.
    pub config_path_unavailable: &'static str,
    /// Capsule label/tooltip for Smart selection mode.
    pub mode_smart: &'static str,
    /// Capsule label/tooltip for Rectangle selection mode.
    pub mode_rect: &'static str,
    /// Capsule label/tooltip for Lasso selection mode.
    pub mode_lasso: &'static str,
    /// Capsule label/tooltip for Cutout selection mode.
    pub mode_cutout: &'static str,
    /// Capsule label/tooltip for Ellipse selection mode.
    pub mode_ellipse: &'static str,
    /// Capsule label/tooltip for Rounded selection mode.
    pub mode_rounded: &'static str,
    /// Capsule label/tooltip for Full screen capture mode.
    pub mode_full: &'static str,
    /// Capsule tooltip for Copy action.
    pub action_copy: &'static str,
    /// Capsule tooltip for Save action.
    pub action_save: &'static str,
    /// Capsule tooltip for combined Copy & Save action.
    pub action_both: &'static str,
    /// Desktop notification title when a screenshot is both copied and saved.
    pub notify_both_title: &'static str,
    /// Desktop notification body prefix when a screenshot is both copied and saved.
    pub notify_both_body_prefix: &'static str,
    /// Capsule tooltip for Google Lens action.
    pub action_lens: &'static str,
    /// Capsule tooltip for AI Vision action.
    pub action_ai: &'static str,
    /// Capsule tooltip for Settings button.
    pub tooltip_settings: &'static str,
    /// Capsule tooltip for Close button.
    pub tooltip_close: &'static str,
    /// Settings popover section title for visible modes.
    pub settings_title_modes: &'static str,
    /// Settings row label for capsule position.
    pub settings_position: &'static str,
    /// Settings row label for screen dimming opacity.
    pub settings_dim: &'static str,
    /// Settings row label for mouse wheel role.
    pub settings_scroll: &'static str,
    /// Mouse wheel mode label: selection modes.
    pub wheel_modes: &'static str,
    /// Mouse wheel mode label: capture actions.
    pub wheel_actions: &'static str,
    /// Settings row label for compositor shortcuts inhibition.
    pub settings_inhibit: &'static str,
    /// Settings row label for capsule button labels.
    pub settings_labels: &'static str,
    /// Settings save button label.
    pub settings_save: &'static str,
    /// Settings save confirmation label.
    pub settings_saved: &'static str,
    /// Toolbar position preset label: top-center.
    pub pos_top_center: &'static str,
    /// Toolbar position preset label: bottom-center.
    pub pos_bottom_center: &'static str,
    /// Toolbar position preset label: top-left.
    pub pos_top_left: &'static str,
    /// Toolbar position preset label: top-right.
    pub pos_top_right: &'static str,
    /// Toolbar position preset label: bottom-left.
    pub pos_bottom_left: &'static str,
    /// Toolbar position preset label: bottom-right.
    pub pos_bottom_right: &'static str,
    /// Toolbar position label for exact coordinates.
    pub pos_custom: &'static str,
    /// Log message when overlay closes due to inactivity watchdog.
    pub overlay_idle_timeout: &'static str,
    /// Settings tab: Toolbar.
    pub tab_toolbar: &'static str,
    /// Settings tab: Selection.
    pub tab_selection: &'static str,
    /// Settings tab: Theme.
    pub tab_theme: &'static str,
    /// Settings tab: System.
    pub tab_system: &'static str,
    /// Settings section label for visible actions.
    pub settings_actions: &'static str,
    /// Settings row label for default startup mode.
    pub settings_default_mode: &'static str,
    /// Settings row label for default startup action.
    pub settings_default_action: &'static str,
    /// Settings row label for toolbar edge margin.
    pub settings_margin: &'static str,
    /// Settings row label for toolbar visibility.
    pub settings_show_toolbar: &'static str,
    /// Settings row label for interface language.
    pub settings_language: &'static str,
    /// Language preference label: Auto.
    pub lang_auto: &'static str,
    /// Settings row label for border stroke width.
    pub settings_stroke_width: &'static str,
    /// Settings row label for rounded corner radius.
    pub settings_corner_radius: &'static str,
    /// Settings row label for lasso bounding box padding.
    pub settings_lasso_padding: &'static str,
    /// Settings row label for minimum selection pixels.
    pub settings_min_selection: &'static str,
    /// Settings section label for Material You palette grid.
    pub settings_palette: &'static str,
    /// Settings field label for accent / seed hex color.
    pub settings_accent_hex: &'static str,
    /// Settings field label for Termonet colors.toml file path.
    pub settings_colors_file: &'static str,
    /// Settings field label for font family.
    pub settings_font_family: &'static str,
    /// Status badge when Termonet palette file loaded successfully.
    pub settings_termonet_ok: &'static str,
    /// Status badge when Termonet palette file is missing or invalid.
    pub settings_termonet_missing: &'static str,
    /// Compact reload button label.
    pub settings_reload: &'static str,
    /// Compact reset path button label.
    pub settings_default_btn: &'static str,
    /// Settings field label for screenshot save directory.
    pub settings_save_dir: &'static str,
    /// Settings field label for filename template.
    pub settings_filename_fmt: &'static str,
    /// Settings row label for idle watchdog timeout.
    pub settings_idle_timeout: &'static str,
    /// Settings row label for max IPC payload size.
    pub settings_max_ipc: &'static str,
    /// Settings row label for offline-only security switch.
    pub settings_offline_only: &'static str,
    /// Settings row label for save notifications.
    pub settings_notify_save: &'static str,
    /// Settings row label for copy notifications.
    pub settings_notify_copy: &'static str,
    /// Settings row label for error notifications.
    pub settings_notify_error: &'static str,
    /// Settings footer reset-to-defaults button.
    pub settings_reset: &'static str,
    /// Inline text editor hint footer.
    pub settings_edit_hint: &'static str,
    /// Settings label for disabled/zero timeout.
    pub settings_disabled: &'static str,
    /// Settings row label for spring motion profile.
    pub settings_motion: &'static str,
    /// Motion profile label: Expressive.
    pub motion_expressive: &'static str,
    /// Motion profile label: Standard.
    pub motion_standard: &'static str,
    /// Settings slider label for base UI font size.
    pub settings_font_size: &'static str,
    /// Clipboard CLI root command description.
    pub cmd_clip: &'static str,
    /// Clipboard CLI `open` subcommand description.
    pub cmd_clip_open: &'static str,
    /// Clipboard CLI `list` subcommand description.
    pub cmd_clip_list: &'static str,
    /// Clipboard CLI `select` subcommand description.
    pub cmd_clip_select: &'static str,
    /// Clipboard CLI `delete` subcommand description.
    pub cmd_clip_delete: &'static str,
    /// Clipboard CLI `pin` subcommand description.
    pub cmd_clip_pin: &'static str,
    /// Clipboard CLI `unpin` subcommand description.
    pub cmd_clip_unpin: &'static str,
    /// Clipboard CLI `clear` subcommand description.
    pub cmd_clip_clear: &'static str,
    /// Description for `--limit` flag of `clip list`.
    pub arg_clip_limit: &'static str,
    /// Description for `--json` flag of `clip list`.
    pub arg_clip_json: &'static str,
    /// Description for `<id>` argument of clipboard commands.
    pub arg_clip_id: &'static str,
    /// Description for `--all` flag of `clip clear`.
    pub arg_clip_all: &'static str,
    /// Status message when clipboard picker starts.
    pub clip_picker_started: &'static str,
    /// Status message when clipboard picker closes.
    pub clip_picker_cancelled: &'static str,
    /// Error message when clipboard picker fails to spawn.
    pub clip_picker_spawn_failed: &'static str,
    /// Error message when a clipboard entry ID is not found.
    pub clip_not_found: &'static str,
    /// Status message when a history entry is restored to clipboard.
    pub clip_selected: &'static str,
    /// Status message when a history entry is deleted.
    pub clip_deleted: &'static str,
    /// Status message when a history entry is pinned.
    pub clip_pinned: &'static str,
    /// Status message when a history entry is unpinned.
    pub clip_unpinned: &'static str,
    /// Status message when clipboard history is cleared.
    pub clip_cleared: &'static str,
    /// Message when clipboard history is empty.
    pub clip_empty: &'static str,
    /// Status message when daemon configuration is reloaded.
    pub config_reloaded: &'static str,
    /// Settings tab: Clipboard.
    pub tab_clipboard: &'static str,
    /// Settings switch label for clipboard history collection.
    pub settings_clip_enabled: &'static str,
    /// Settings switch label for optional disk persistence.
    pub settings_clip_persist: &'static str,
    /// Settings switch label for ignoring password manager entries.
    pub settings_clip_ignore_pw: &'static str,
    /// Settings slider label for max history entries.
    pub settings_clip_max_entries: &'static str,
    /// Settings slider label for max total history memory.
    pub settings_clip_max_mem: &'static str,
    /// Settings slider label for max single entry size.
    pub settings_clip_max_entry: &'static str,
    /// Picker search input placeholder.
    pub clip_search_placeholder: &'static str,
    /// Picker filter chip: All.
    pub clip_filter_all: &'static str,
    /// Picker filter chip: Text.
    pub clip_filter_text: &'static str,
    /// Picker filter chip: Images.
    pub clip_filter_images: &'static str,
    /// Picker filter chip: Pinned.
    pub clip_filter_pinned: &'static str,
    /// Picker clear button label.
    pub clip_clear_btn: &'static str,
    /// Picker clear confirmation label.
    pub clip_clear_confirm: &'static str,
    /// Picker storage mode badge: RAM.
    pub clip_mode_ram: &'static str,
    /// Picker storage mode badge: Disk.
    pub clip_mode_disk: &'static str,
    /// Picker footer keyboard hints.
    pub clip_hints: &'static str,
    /// Picker empty history state label.
    pub clip_empty_state: &'static str,
    /// Picker empty search result state label.
    pub clip_no_matches: &'static str,
    /// Relative timestamp label: just now.
    pub clip_just_now: &'static str,
    /// Relative timestamp suffix: minutes ago.
    pub clip_min_ago: &'static str,
    /// Relative timestamp suffix: hours ago.
    pub clip_hr_ago: &'static str,
    /// Relative timestamp suffix: days ago.
    pub clip_day_ago: &'static str,
    /// Entry kind label: Text.
    pub clip_kind_text: &'static str,
    /// Entry kind label: Image.
    pub clip_kind_image: &'static str,
    /// Visual search engine label: Google.
    pub engine_google: &'static str,
    /// Visual search engine label: Google Lens v3.
    pub engine_google_lens_v3: &'static str,
    /// Visual search engine label: Bing.
    pub engine_bing: &'static str,
    /// Capsule tooltip for Bing Visual Search action.
    pub action_bing: &'static str,
    /// Settings row label for visual search engine selector.
    pub settings_search_engine: &'static str,
    /// HTML trampoline page title.
    pub trampoline_title: &'static str,
    /// HTML trampoline searching status message.
    pub trampoline_searching: &'static str,
    /// HTML trampoline `<noscript>` fallback guidance.
    pub trampoline_noscript: &'static str,
    /// HTML trampoline error message prefix.
    pub trampoline_error_prefix: &'static str,
    /// HTML trampoline manual submit fallback button label.
    pub trampoline_manual_submit: &'static str,
    /// Log message when visual search was handed off to the browser.
    pub lens_opened: &'static str,
    /// Error message when visual search is blocked by `security.offline_only`.
    pub lens_offline_blocked: &'static str,
    /// Error message prefix when target domain is not allowed.
    pub lens_disallowed_domain: &'static str,
    /// Diagnostic hint telling user to use bare hostnames in `allowed_domains`.
    pub lens_hint_bare_host: &'static str,
    /// Diagnostic hint telling user that `www.` prefix is required.
    pub lens_hint_missing_www: &'static str,
    /// Diagnostic hint telling user which exact host to add.
    pub lens_hint_add_host: &'static str,
    /// Localized label for offending config entry in allowlist hint.
    pub lens_hint_found: &'static str,
    /// Localized label for expected host in allowlist hint.
    pub lens_hint_expected: &'static str,
    /// Error message when launching the default browser fails.
    pub lens_browser_failed: &'static str,
    /// Localized label for launcher exit code.
    pub lens_exit_code: &'static str,
    /// Short localized unit suffix for seconds.
    pub lens_seconds_short: &'static str,
    /// Error message when waiting for browser image fetch times out.
    pub lens_timeout: &'static str,
    /// Error message when trampoline JS reports an error.
    pub lens_client_failed: &'static str,
    /// Error message when preprocessing the screenshot fails.
    pub lens_image_failed: &'static str,
    /// Capsule tooltip/label for Local OCR action.
    pub action_ocr: &'static str,
    /// OCR CLI command description.
    pub cmd_ocr: &'static str,
    /// OCR CLI `download` subcommand description.
    pub cmd_ocr_download: &'static str,
    /// OCR CLI `status` subcommand description.
    pub cmd_ocr_status: &'static str,
    /// OCR CLI `install` subcommand description.
    pub cmd_ocr_install: &'static str,
    /// OCR CLI `path` subcommand description.
    pub cmd_ocr_path: &'static str,
    /// OCR CLI `remove` subcommand description.
    pub cmd_ocr_remove: &'static str,
    /// Description for `--mirror` flag of `wayloop ocr download`.
    pub arg_ocr_mirror: &'static str,
    /// Description for `<from_dir>` argument of `wayloop ocr install`.
    pub arg_ocr_from_dir: &'static str,
    /// Description for `--skip-verify` flag of `wayloop ocr install`.
    pub arg_ocr_skip_verify: &'static str,
    /// Description for `--verify` flag of `wayloop ocr status`.
    pub arg_ocr_verify: &'static str,
    /// Description for image path argument of `wayloop ocr`.
    pub arg_ocr_image: &'static str,
    /// Description for `--json` flag of `wayloop ocr`.
    pub arg_ocr_json: &'static str,
    /// Description for `--no-copy` flag of `wayloop ocr`.
    pub arg_ocr_no_copy: &'static str,
    /// Description for `--force` flag of `wayloop ocr download`.
    pub arg_ocr_force: &'static str,
    /// Status message when local PP-OCRv5 models are installed and verified.
    pub ocr_models_ready: &'static str,
    /// Status message when all local PP-OCRv5 model files exist without SHA-256 verification.
    pub ocr_models_present: &'static str,
    /// Status message after downloading and verifying PP-OCRv5 models.
    pub ocr_models_downloaded: &'static str,
    /// CLI status message when no text is detected in the image.
    pub ocr_no_text: &'static str,
    /// Settings switch label for OCR homoglyph normalization.
    pub settings_ocr_fix_homoglyphs: &'static str,
    /// Settings row label for OCR completion notifications.
    pub settings_notify_ocr: &'static str,
    /// Desktop notification title when OCR recognized text and copied it to clipboard.
    pub notify_ocr_copied_title: &'static str,
    /// Desktop notification title when OCR found no text in the selected region.
    pub notify_ocr_empty_title: &'static str,
    /// Desktop notification body when OCR found no text in the selected region.
    pub notify_ocr_empty_body: &'static str,
    /// Error message when local PP-OCRv5 model files are missing or incomplete.
    pub ocr_models_missing: &'static str,
    /// Error message when local OCR execution exceeds configured timeout.
    pub ocr_timeout: &'static str,
    /// Error message when input bytes are invalid or unsupported for OCR.
    pub ocr_invalid_image: &'static str,
    /// Error message when local OCR recognition fails.
    pub ocr_failed: &'static str,
    /// Error message when OCR model download is blocked by `security.offline_only`.
    pub ocr_offline_blocked: &'static str,
    /// Error message when another OCR task is already running.
    pub ocr_busy: &'static str,
    /// Error message when binary was compiled without the `local-ocr` feature.
    pub ocr_feature_disabled: &'static str,
    /// Status message after installing local PP-OCRv5 models from a directory.
    pub ocr_models_installed: &'static str,
    /// Status message after removing local PP-OCRv5 model files.
    pub ocr_models_removed: &'static str,
    /// Error message when SHA-256 verification fails for installed OCR models.
    pub ocr_checksum_failed: &'static str,
}

/// Returns localized text messages for the specified language.
pub fn get_messages(lang: ResolvedLanguage) -> &'static Messages {
    match lang {
        ResolvedLanguage::En => &EN_MESSAGES,
        ResolvedLanguage::Ru => &RU_MESSAGES,
    }
}

/// Russian help template for the root clap command.
pub const RU_ROOT_HELP_TEMPLATE: &str = "\
{about}

Использование: {usage}

Команды:
{subcommands}

Опции:
{options}
";

/// Russian help template for clap subcommands.
pub const RU_SUBCOMMAND_HELP_TEMPLATE: &str = "\
{about}

Использование: {usage}

Опции:
{options}
";

#[cfg(test)]
#[path = "i18n_test.rs"]
mod tests;
