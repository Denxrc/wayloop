//! Модуль интернационализации и локализованных сообщений Wayloop.

use crate::config::ResolvedLanguage;

/// Набор текстовых сообщений интерфейса для конкретного языка.
#[derive(Debug, Clone, Copy)]
pub struct Messages {
    /// Описание утилиты.
    pub cli_about: &'static str,
    /// Описание команды daemon.
    pub cmd_daemon: &'static str,
    /// Описание команды capture.
    pub cmd_capture: &'static str,
    /// Описание команды status.
    pub cmd_status: &'static str,
    /// Описание команды stop.
    pub cmd_stop: &'static str,
    /// Описание параметра --mode.
    pub arg_mode: &'static str,
    /// Описание параметра --action.
    pub arg_action: &'static str,
    /// Описание параметра --no-toolbar.
    pub arg_no_toolbar: &'static str,
    /// Описание встроенной команды help.
    pub cmd_help: &'static str,
    /// Описание опции -h, --help.
    pub opt_help: &'static str,
    /// Описание опции -V, --version.
    pub opt_version: &'static str,
    /// Сообщение об активном демоне.
    pub daemon_active: &'static str,
    /// Сообщение о неактивном демоне.
    pub daemon_not_running: &'static str,
    /// Сообщение об остановке демона.
    pub daemon_stopping: &'static str,
    /// Сообщение о повторном запуске демона.
    pub daemon_already_running: &'static str,
    /// Сообщение об успешном приеме запроса на захват.
    pub capture_accepted: &'static str,
    /// Сообщение об успешном сохранении скриншота.
    pub capture_saved: &'static str,
    /// Сообщение об отсутствии композитора.
    pub capture_no_compositor: &'static str,
    /// Сообщение о начале прямого полноэкранного захвата.
    pub direct_capture_in_progress: &'static str,
    /// Сообщение об ошибке остановки демона.
    pub daemon_stop_error: &'static str,
    /// Сообщение о недоступности демона для остановки.
    pub daemon_unreachable: &'static str,
    /// Сообщение о недоступности сокета демона.
    pub daemon_socket_unreachable: &'static str,
    /// Сообщение об ошибке обработки демоном.
    pub capture_error: &'static str,
    /// Неожиданный ответ демона.
    pub unexpected_response: &'static str,
}

const EN_MESSAGES: Messages = Messages {
    cli_about: "Monolithic visual search, screenshot and clipboard utility for Wayland",
    cmd_daemon: "Run background daemon",
    cmd_capture: "Trigger screen capture and overlay",
    cmd_status: "Check background daemon status",
    cmd_stop: "Stop background daemon",
    arg_mode: "Screen selection mode (rect, lasso, full)",
    arg_action: "Target action on cropped area (copy, save, lens, ai)",
    arg_no_toolbar: "Hide toolbar capsule (instant capture with one gesture)",
    cmd_help: "Print this message or the help of the given subcommand(s)",
    opt_help: "Print help",
    opt_version: "Print version",
    daemon_active: "Wayloop background daemon is active",
    daemon_not_running: "Wayloop background daemon is not running (socket is not responding)",
    daemon_stopping: "Stop command sent to daemon",
    daemon_already_running: "Wayloop daemon is already running in another process. Exiting.",
    capture_accepted: "Screen capture request accepted by daemon",
    capture_saved: "Screenshot saved to disk successfully",
    capture_no_compositor: "Failed to connect to Wayland display",
    direct_capture_in_progress: "Executing direct full-screen capture and atomic save...",
    daemon_stop_error: "Error while stopping daemon",
    daemon_unreachable: "Failed to connect to daemon for stopping (it may already be stopped)",
    daemon_socket_unreachable: "Daemon is unreachable via socket. Ensure 'wayloop daemon' is running",
    capture_error: "Daemon error processing capture request",
    unexpected_response: "Unexpected response from daemon",
};

const RU_MESSAGES: Messages = Messages {
    cli_about: "Монолитная утилита визуального поиска, скриншотов и буфера обмена для Wayland",
    cmd_daemon: "Запуск фонового демона",
    cmd_capture: "Вызов захвата экрана и оверлея",
    cmd_status: "Проверка статуса фонового демона",
    cmd_stop: "Остановка фонового демона",
    arg_mode: "Режим выделения области (rect, lasso, full)",
    arg_action: "Целевое действие над вырезкой (copy, save, lens, ai)",
    arg_no_toolbar: "Скрыть верхнюю капсулу (мгновенный жест без интерфейса)",
    cmd_help: "Вывод справочной информации о подкоманде",
    opt_help: "Вывод справочной информации",
    opt_version: "Вывод информации о версии",
    daemon_active: "Фоновый демон wayloop активен",
    daemon_not_running: "Фоновый демон wayloop не запущен (сокет не отвечает)",
    daemon_stopping: "Команда остановки передана демону",
    daemon_already_running: "Фоновый демон wayloop уже запущен другим процессом. Завершение работы.",
    capture_accepted: "Запрос на захват экрана принят демоном",
    capture_saved: "Снимок экрана успешно сохранен на диск",
    capture_no_compositor: "Не удалось подключиться к Wayland дисплею",
    direct_capture_in_progress: "Выполняется прямой полноэкранный захват и атомарное сохранение...",
    daemon_stop_error: "Ошибка при остановке демона",
    daemon_unreachable: "Не удалось подключиться к демону для остановки (возможно, он уже остановлен)",
    daemon_socket_unreachable: "Демон недоступен по сокету. Убедитесь, что запущен 'wayloop daemon'",
    capture_error: "Ошибка обработки захвата демоном",
    unexpected_response: "Неожиданный ответ от демона",
};

/// Возвращает набор текстовых строк для указанного языка.
pub fn get_messages(lang: ResolvedLanguage) -> &'static Messages {
    match lang {
        ResolvedLanguage::En => &EN_MESSAGES,
        ResolvedLanguage::Ru => &RU_MESSAGES,
    }
}

/// Шаблон справки на русском языке для корневой команды clap.
pub const RU_ROOT_HELP_TEMPLATE: &str = "\
{about}

Использование: {usage}

Команды:
{subcommands}

Опции:
{options}
";

/// Шаблон справки на русском языке для подкоманд clap.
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

        let ru = get_messages(ResolvedLanguage::Ru);
        assert_eq!(ru.cmd_daemon, "Запуск фонового демона");
    }
}
