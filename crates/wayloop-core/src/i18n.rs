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
        ];

        for (en_str, ru_str) in pairs {
            assert!(!en_str.is_empty());
            assert!(!ru_str.is_empty());
            assert_ne!(en_str, ru_str);
        }
    }
}
