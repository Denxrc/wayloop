//! Точка входа монолитного бинарника Wayloop.

#![forbid(unsafe_code)]

mod daemon;

use anyhow::Result;
use clap::{Args, Parser, Subcommand, ValueEnum};
use tracing::info;
use wayloop_core::{CaptureAction as CoreAction, CaptureMode as CoreMode, IpcMessage};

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

    match cli.command {
        Commands::Daemon => {
            daemon::run_daemon().await?;
        }
        Commands::Capture(args) => {
            let msg = IpcMessage::TriggerCapture {
                mode: args.mode.map(Into::into),
                action: args.action.map(Into::into),
                show_toolbar: if args.no_toolbar { Some(false) } else { None },
            };
            info!(message = ?msg, "Запрос на захват экрана сформирован");
        }
        Commands::Status => {
            info!("Запрос статуса демона");
        }
        Commands::Stop => {
            info!("Запрос остановки демона");
        }
    }

    Ok(())
}
