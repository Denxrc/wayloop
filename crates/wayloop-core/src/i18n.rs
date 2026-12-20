//! Internationalization and localized messages module for Wayloop.

use crate::config::ResolvedLanguage;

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
    /// Description for built-in `help` command.
    pub cmd_help: &'static str,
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
    /// Message when interactive overlay is requested before Stage 3 implementation.
    pub overlay_not_implemented: &'static str,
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
    /// Settings row label for mouse wheel action switching.
    pub settings_scroll: &'static str,
    /// Settings row label for compositor shortcuts inhibition.
    pub settings_inhibit: &'static str,
    /// Settings row label for capsule button labels.
    pub settings_labels: &'static str,
    /// Settings save button label.
    pub settings_save: &'static str,
    /// Settings save confirmation label.
    pub settings_saved: &'static str,
    /// Settings toggle ON label.
    pub settings_on: &'static str,
    /// Settings toggle OFF label.
    pub settings_off: &'static str,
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
}

const EN_MESSAGES: Messages = Messages {
    cli_about: "Monolithic visual search, screenshot and clipboard utility for Wayland",
    cmd_daemon: "Run background daemon",
    cmd_capture: "Trigger screen capture and overlay",
    cmd_status: "Check background daemon status",
    cmd_stop: "Stop background daemon",
    arg_mode: "Screen selection mode (rect, lasso, smart, cutout, ellipse, rounded, full)",
    arg_action: "Target action on cropped area (copy, save, lens, ai)",
    arg_no_toolbar: "Hide toolbar capsule (instant capture with one gesture)",
    cmd_help: "Print this message or the help of the given subcommand(s)",
    opt_help: "Print help",
    opt_version: "Print version",
    daemon_active: "Wayloop background daemon is active",
    daemon_not_running: "Wayloop background daemon is not running (socket is not responding)",
    daemon_stopping: "Stop command sent to daemon",
    daemon_already_running: "Wayloop daemon is already running in another process. Exiting.",
    daemon_initializing: "Initializing wayloop background daemon",
    daemon_listening: "Wayloop daemon started and listening on IPC socket",
    daemon_signal_shutdown: "Received termination signal. Stopping daemon...",
    daemon_ipc_shutdown: "Received stop command via IPC. Stopping daemon...",
    daemon_stopped: "Wayloop background daemon stopped gracefully",
    capture_accepted: "Screen capture request accepted by daemon",
    capture_saved: "Screenshot saved to disk successfully",
    capture_no_compositor: "Failed to connect to Wayland display",
    direct_capture_in_progress: "Executing direct full-screen capture and atomic save...",
    daemon_stop_error: "Error while stopping daemon",
    daemon_unreachable: "Failed to connect to daemon for stopping (it may already be stopped)",
    daemon_socket_unreachable: "Daemon is unreachable via socket. Ensure 'wayloop daemon' is running",
    capture_error: "Daemon error processing capture request",
    unexpected_response: "Unexpected response from daemon",
    notify_saved_title: "Screenshot saved",
    notify_saved_body_prefix: "Saved to:",
    notify_copied_title: "Screenshot copied",
    notify_copied_body: "Image copied to Wayland clipboard",
    notify_error_title: "Wayloop error",
    notify_action_unsupported: "This action is not implemented yet in the current stage",
    overlay_not_implemented: "Interactive selection overlay is not implemented yet (use --mode full)",
    crop_invalid_payload: "Invalid crop dimensions or corrupted PNG payload",
    ipc_payload_too_large_prefix: "Crop payload size exceeds IPC limit",
    ipc_frame_too_large: "Incoming IPC frame size exceeds maximum limit",
    crop_accepted_dispatch: "Accepted PNG crop payload; dispatching isolated action task",
    crop_copied_log: "Published PNG crop to Wayland clipboard",
    notify_clipboard_failed: "Failed to copy screenshot to Wayland clipboard",
    notify_save_failed: "Failed to save screenshot to disk",
    notify_internal_task_error: "Internal background task failure",
    cli_invalid_crop_dims: "Capture dimensions and PNG payload size must be non-zero",
    cli_payload_exceeds_limit: "PNG payload size exceeds configured IPC limit",
    daemon_busy: "Daemon is busy processing too many concurrent requests",
    config_load_error: "Failed to load configuration file",
    overlay_started: "Interactive capture overlay started",
    overlay_cancelled: "Interactive capture overlay cancelled",
    overlay_spawn_failed: "Failed to launch capture overlay process",
    overlay_no_outputs: "No Wayland outputs available for overlay",
    cmd_config: "Manage Wayloop configuration file",
    cmd_config_init: "Create default config.toml with comments",
    cmd_config_path: "Print configuration file path",
    arg_config_force: "Overwrite existing config.toml",
    config_created: "Created default configuration file",
    config_overwritten: "Overwrote configuration file with defaults",
    config_already_exists: "Configuration file already exists (use --force to overwrite)",
    config_path_unavailable: "Could not determine configuration directory (HOME and XDG_CONFIG_HOME are unset)",
    mode_smart: "Smart select",
    mode_rect: "Rectangle",
    mode_lasso: "Lasso",
    mode_cutout: "Cutout (transparent)",
    mode_ellipse: "Ellipse / Circle",
    mode_rounded: "Rounded rectangle",
    mode_full: "Full screen",
    action_copy: "Copy to clipboard",
    action_save: "Save to file",
    action_lens: "Google Lens",
    action_ai: "AI Vision",
    tooltip_settings: "Capsule settings",
    tooltip_close: "Close (Esc)",
    settings_title_modes: "Visible modes",
    settings_position: "Position",
    settings_dim: "Screen dim",
    settings_scroll: "Wheel action",
    settings_inhibit: "Lock hotkeys",
    settings_labels: "Button text",
    settings_save: "Save config",
    settings_saved: "Saved",
    settings_on: "ON",
    settings_off: "OFF",
    pos_top_center: "Top",
    pos_bottom_center: "Bottom",
    pos_top_left: "Top-Left",
    pos_top_right: "Top-Right",
    pos_bottom_left: "Bot-Left",
    pos_bottom_right: "Bot-Right",
    pos_custom: "Custom",
    overlay_idle_timeout: "Overlay closed due to inactivity watchdog",
    tab_toolbar: "Toolbar",
    tab_selection: "Select",
    tab_theme: "Theme",
    tab_system: "System",
    settings_actions: "Actions",
    settings_default_mode: "Start mode",
    settings_default_action: "Start action",
    settings_margin: "Edge margin",
    settings_show_toolbar: "Show capsule",
    settings_language: "Language",
    lang_auto: "Auto",
    settings_stroke_width: "Border width",
    settings_corner_radius: "Corner radius",
    settings_lasso_padding: "Lasso pad",
    settings_min_selection: "Min size",
    settings_palette: "Material You palette",
    settings_accent_hex: "Accent / Seed HEX",
    settings_colors_file: "Termonet colors file",
    settings_font_family: "Font family",
    settings_termonet_ok: "Termonet active",
    settings_termonet_missing: "Not found (fallback)",
    settings_reload: "Reload",
    settings_default_btn: "Default",
    settings_save_dir: "Save folder",
    settings_filename_fmt: "Filename format",
    settings_idle_timeout: "Idle timeout",
    settings_max_ipc: "Max IPC",
    settings_offline_only: "Offline only",
    settings_notify_save: "Notify save",
    settings_notify_copy: "Notify copy",
    settings_notify_error: "Notify error",
    settings_reset: "Reset",
    settings_edit_hint: "Enter: apply · Esc: cancel",
    settings_disabled: "Off",
    settings_motion: "Motion",
    motion_expressive: "Expressive",
    motion_standard: "Standard",
    settings_font_size: "Font size",
};

const RU_MESSAGES: Messages = Messages {
    cli_about: "Монолитная утилита визуального поиска, скриншотов и буфера обмена для Wayland",
    cmd_daemon: "Запуск фонового демона",
    cmd_capture: "Вызов захвата экрана и оверлея",
    cmd_status: "Проверка статуса фонового демона",
    cmd_stop: "Остановка фонового демона",
    arg_mode: "Режим выделения области (rect, lasso, smart, cutout, ellipse, rounded, full)",
    arg_action: "Целевое действие над вырезкой (copy, save, lens, ai)",
    arg_no_toolbar: "Скрыть верхнюю капсулу (мгновенный жест без интерфейса)",
    cmd_help: "Вывод справочной информации о подкоманде",
    opt_help: "Вывод справочной информации",
    opt_version: "Вывод информации о версии",
    daemon_active: "Фоновый демон wayloop активен",
    daemon_not_running: "Фоновый демон wayloop не запущен (сокет не отвечает)",
    daemon_stopping: "Команда остановки передана демону",
    daemon_already_running: "Фоновый демон wayloop уже запущен другим процессом. Завершение работы.",
    daemon_initializing: "Инициализация фонового демона wayloop",
    daemon_listening: "Фоновый демон wayloop успешно запущен и слушает IPC сокет",
    daemon_signal_shutdown: "Получен системный сигнал завершения. Остановка демона...",
    daemon_ipc_shutdown: "Получена команда остановки через IPC. Остановка демона...",
    daemon_stopped: "Фоновый демон wayloop корректно остановлен",
    capture_accepted: "Запрос на захват экрана принят демоном",
    capture_saved: "Снимок экрана успешно сохранен на диск",
    capture_no_compositor: "Не удалось подключиться к Wayland дисплею",
    direct_capture_in_progress: "Выполняется прямой полноэкранный захват и атомарное сохранение...",
    daemon_stop_error: "Ошибка при остановке демона",
    daemon_unreachable: "Не удалось подключиться к демону для остановки (возможно, он уже остановлен)",
    daemon_socket_unreachable: "Демон недоступен по сокету. Убедитесь, что запущен 'wayloop daemon'",
    capture_error: "Ошибка обработки захвата демоном",
    unexpected_response: "Неожиданный ответ от демона",
    notify_saved_title: "Снимок сохранён",
    notify_saved_body_prefix: "Файл сохранён:",
    notify_copied_title: "Снимок скопирован",
    notify_copied_body: "Изображение помещено в буфер обмена Wayland",
    notify_error_title: "Ошибка Wayloop",
    notify_action_unsupported: "Это действие пока не реализовано на текущем этапе",
    overlay_not_implemented: "Интерактивный оверлей выделения ещё не реализован (используйте --mode full)",
    crop_invalid_payload: "Некорректные размеры области или повреждённый PNG",
    ipc_payload_too_large_prefix: "Размер кропа превышает лимит IPC",
    ipc_frame_too_large: "Размер входящего IPC-кадра превышает максимальный лимит",
    crop_accepted_dispatch: "Получен PNG-кроп; запуск изолированного обработчика действия",
    crop_copied_log: "PNG-кроп передан в буфер обмена Wayland",
    notify_clipboard_failed: "Не удалось скопировать снимок в буфер обмена Wayland",
    notify_save_failed: "Не удалось сохранить снимок на диск",
    notify_internal_task_error: "Внутренняя ошибка фоновой задачи",
    cli_invalid_crop_dims: "Размеры области и размер PNG не могут быть нулевыми",
    cli_payload_exceeds_limit: "Размер PNG превышает заданный лимит IPC",
    daemon_busy: "Демон занят обработкой слишком большого числа параллельных запросов",
    config_load_error: "Не удалось загрузить файл конфигурации",
    overlay_started: "Интерактивный оверлей захвата запущен",
    overlay_cancelled: "Интерактивный оверлей захвата отменён",
    overlay_spawn_failed: "Не удалось запустить процесс оверлея захвата",
    overlay_no_outputs: "Не найдены мониторы Wayland для отображения оверлея",
    cmd_config: "Управление файлом конфигурации Wayloop",
    cmd_config_init: "Создать config.toml по умолчанию с комментариями",
    cmd_config_path: "Показать путь к файлу конфигурации",
    arg_config_force: "Перезаписать существующий config.toml",
    config_created: "Создан файл конфигурации по умолчанию",
    config_overwritten: "Файл конфигурации перезаписан значениями по умолчанию",
    config_already_exists: "Файл конфигурации уже существует (используйте --force для перезаписи)",
    config_path_unavailable: "Не удалось определить директорию конфигурации (не заданы HOME и XDG_CONFIG_HOME)",
    mode_smart: "Умное выделение",
    mode_rect: "Прямоугольник",
    mode_lasso: "Лассо",
    mode_cutout: "Вырез без фона",
    mode_ellipse: "Овал / Круг",
    mode_rounded: "Скруглённый",
    mode_full: "Весь экран",
    action_copy: "Копировать",
    action_save: "Сохранить",
    action_lens: "Google Объектив",
    action_ai: "ИИ-анализ",
    tooltip_settings: "Настройки капсулы",
    tooltip_close: "Закрыть (Esc)",
    settings_title_modes: "Режимы в капсуле",
    settings_position: "Позиция",
    settings_dim: "Затемнение",
    settings_scroll: "Колёсико",
    settings_inhibit: "Блок хоткеев",
    settings_labels: "Подписи",
    settings_save: "Сохранить",
    settings_saved: "Сохранено",
    settings_on: "ВКЛ",
    settings_off: "ВЫКЛ",
    pos_top_center: "Сверху",
    pos_bottom_center: "Снизу",
    pos_top_left: "Верх-лево",
    pos_top_right: "Верх-право",
    pos_bottom_left: "Низ-лево",
    pos_bottom_right: "Низ-право",
    pos_custom: "Своя",
    overlay_idle_timeout: "Оверлей закрыт по таймеру бездействия",
    tab_toolbar: "Панель",
    tab_selection: "Выбор",
    tab_theme: "Тема",
    tab_system: "Система",
    settings_actions: "Действия",
    settings_default_mode: "Режим старта",
    settings_default_action: "Действие старта",
    settings_margin: "Отступ края",
    settings_show_toolbar: "Показывать панель",
    settings_language: "Язык",
    lang_auto: "Авто",
    settings_stroke_width: "Толщина рамки",
    settings_corner_radius: "Скругление",
    settings_lasso_padding: "Отступ лассо",
    settings_min_selection: "Мин. размер",
    settings_palette: "Палитра Material You",
    settings_accent_hex: "Акцент / Seed HEX",
    settings_colors_file: "Файл цветов Termonet",
    settings_font_family: "Шрифт",
    settings_termonet_ok: "Termonet подключён",
    settings_termonet_missing: "Не найден (запасная)",
    settings_reload: "Обновить",
    settings_default_btn: "Сброс",
    settings_save_dir: "Папка сохранения",
    settings_filename_fmt: "Шаблон имени",
    settings_idle_timeout: "Таймаут",
    settings_max_ipc: "Лимит IPC",
    settings_offline_only: "Только офлайн",
    settings_notify_save: "Увед.: сохр.",
    settings_notify_copy: "Увед.: буфер",
    settings_notify_error: "Увед.: ошибки",
    settings_reset: "Сбросить",
    settings_edit_hint: "Enter: применить · Esc: отмена",
    settings_disabled: "Выкл",
    settings_motion: "Анимации",
    motion_expressive: "Выразительные",
    motion_standard: "Спокойные",
    settings_font_size: "Размер шрифта",
};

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
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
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
            (en.overlay_not_implemented, ru.overlay_not_implemented),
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
            (en.action_lens, ru.action_lens),
            (en.action_ai, ru.action_ai),
            (en.tooltip_settings, ru.tooltip_settings),
            (en.tooltip_close, ru.tooltip_close),
            (en.settings_title_modes, ru.settings_title_modes),
            (en.settings_position, ru.settings_position),
            (en.settings_dim, ru.settings_dim),
            (en.settings_scroll, ru.settings_scroll),
            (en.settings_inhibit, ru.settings_inhibit),
            (en.settings_labels, ru.settings_labels),
            (en.settings_save, ru.settings_save),
            (en.settings_saved, ru.settings_saved),
            (en.settings_on, ru.settings_on),
            (en.settings_off, ru.settings_off),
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
}
