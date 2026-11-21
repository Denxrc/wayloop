//! Точка входа монолитного бинарника Wayloop.

#![forbid(unsafe_code)]

pub mod client;
pub mod daemon;

use anyhow::Result;
use clap::{Args, Parser, Subcommand, ValueEnum};
use tracing::{error, info, warn};
use wayloop_capture::{CaptureBackend, WlrScreencopyBackend};
use wayloop_core::{
    CaptureAction as CoreAction, CaptureMode as CoreMode, Config, IpcMessage, IpcResponse,
    default_socket_path, save_image_atomically,
};

/// Монолитная утилита визуального поиска, скриншотов и буфера обмена для Wayland.
#[derive(Debug, Parser)]
#[command(name = "wayloop", version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

/// Подкоманды CLI Wayloop.
#[derive(Debug, Subcommand)]
enum Commands {
    /// Запуск фонового демона.
    Daemon,
    /// Вызов захвата экрана и оверлея.
    Capture(CaptureArgs),
    /// Проверка статуса фонового демона.
    Status,
    /// Остановка фонового демона.
    Stop,
}

/// Аргументы команды capture.
#[derive(Debug, Args)]
pub struct CaptureArgs {
    /// Режим выделения области экрана.
    #[arg(short, long, value_enum)]
    pub mode: Option<CliCaptureMode>,

    /// Целевое действие над вырезанной областью.
    #[arg(short, long, value_enum)]
    pub action: Option<CliCaptureAction>,

    /// Скрыть верхнюю капсулу инструментов (мгновенное выделение).
    #[arg(long, default_value_t = false)]
    pub no_toolbar: bool,
}

/// Режимы выделения области в интерфейсе CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliCaptureMode {
    /// Прямоугольная область.
    Rect,
    /// Свободная обводка (лассо).
    Lasso,
    /// Снимок всего экрана.
    Full,
}

impl From<CliCaptureMode> for CoreMode {
    fn from(mode: CliCaptureMode) -> Self {
        match mode {
            CliCaptureMode::Rect => CoreMode::Rect,
            CliCaptureMode::Lasso => CoreMode::Lasso,
            CliCaptureMode::Full => CoreMode::Full,
        }
    }
}

/// Целевые действия после захвата в интерфейсе CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliCaptureAction {
    /// Копирование в буфер обмена Wayland.
    Copy,
    /// Атомарное сохранение в файл на диск.
    Save,
    /// Поиск в Google Lens.
    Lens,
    /// Анализ через Vision LLM / перевод.
    Ai,
}

impl From<CliCaptureAction> for CoreAction {
    fn from(action: CliCaptureAction) -> Self {
        match action {
            CliCaptureAction::Copy => CoreAction::Copy,
            CliCaptureAction::Save => CoreAction::Save,
            CliCaptureAction::Lens => CoreAction::Lens,
            CliCaptureAction::Ai => CoreAction::Ai,
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let config = Config::load_or_default();
    let max_payload = config.security.max_ipc_payload_mb * 1024 * 1024;
    let sock_path = default_socket_path();

    match cli.command {
        Commands::Daemon => {
            daemon::run_daemon().await?;
        }
        Commands::Capture(args) => {
            // Если запрошен снимок всего экрана с прямым сохранением (без GUI оверлея):
            if args.mode == Some(CliCaptureMode::Full)
                && args.action == Some(CliCaptureAction::Save)
            {
                info!("Выполняется прямой полноэкранный захват и атомарное сохранение...");
                let backend = WlrScreencopyBackend::new();
                let frame = backend.capture_screen()?;
                let png_bytes = frame.to_png()?;

                let save_dir = config.storage.resolved_save_dir();
                let saved_path =
                    save_image_atomically(&save_dir, &config.storage.filename_format, &png_bytes)?;

                info!(path = ?saved_path, "Снимок экрана успешно сохранен на диск");
                return Ok(());
            }

            let msg = IpcMessage::TriggerCapture {
                mode: args.mode.map(Into::into),
                action: args.action.map(Into::into),
                show_toolbar: if args.no_toolbar { Some(false) } else { None },
            };

            match client::send_ipc_request(&sock_path, &msg, max_payload).await {
                Ok(IpcResponse::Ok { state }) => {
                    info!(state = %state, "Запрос на захват экрана принят демоном");
                }
                Ok(IpcResponse::Error { message }) => {
                    error!(error = %message, "Ошибка обработки захвата демоном");
                }
                Ok(other) => {
                    warn!(response = ?other, "Неожиданный ответ от демона");
                }
                Err(err) => {
                    warn!(
                        error = %err,
                        "Демон недоступен по сокету {:?}. Убедитесь, что запущен 'wayloop daemon'",
                        sock_path
                    );
                }
            }
        }
        Commands::Status => {
            match client::send_ipc_request(&sock_path, &IpcMessage::StatusRequest, max_payload)
                .await
            {
                Ok(IpcResponse::StatusInfo(status)) => {
                    info!(
                        pid = status.pid,
                        uptime_secs = status.uptime_secs,
                        overlay_active = status.overlay_active,
                        has_clipboard = status.has_clipboard_data,
                        "Фоновый демон wayloop активен"
                    );
                }
                Ok(other) => {
                    warn!(response = ?other, "Получен некорректный ответ на запрос статуса");
                }
                Err(_) => {
                    info!(
                        socket = ?sock_path,
                        "Фоновый демон wayloop не запущен (сокет не отвечает)"
                    );
                }
            }
        }
        Commands::Stop => {
            match client::send_ipc_request(&sock_path, &IpcMessage::StopRequest, max_payload).await
            {
                Ok(IpcResponse::Ok { state }) => {
                    info!(state = %state, "Команда остановки успешно передана демону");
                }
                Ok(IpcResponse::Error { message }) => {
                    error!(error = %message, "Ошибка при остановке демона");
                }
                Ok(other) => {
                    warn!(response = ?other, "Неожиданный ответ демона при остановке");
                }
                Err(err) => {
                    warn!(
                        error = %err,
                        "Не удалось подключиться к демону для остановки (возможно, он уже остановлен)"
                    );
                }
            }
        }
    }

    Ok(())
}
