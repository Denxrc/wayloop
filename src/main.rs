//! Точка входа монолитного бинарника Wayloop.

#![forbid(unsafe_code)]

mod daemon;

use anyhow::Result;
use clap::{Args, Parser, Subcommand, ValueEnum};
use tracing::info;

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
    pub mode: Option<CaptureMode>,

    /// Целевое действие над вырезанной областью.
    #[arg(short, long, value_enum)]
    pub action: Option<CaptureAction>,

    /// Скрыть верхнюю капсулу инструментов (мгновенное выделение).
    #[arg(long, default_value_t = false)]
    pub no_toolbar: bool,
}

/// Режимы выделения области.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CaptureMode {
    /// Прямоугольная область.
    Rect,
    /// Свободная обводка (лассо).
    Lasso,
    /// Снимок всего экрана.
    Full,
}

/// Целевые действия после захвата.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CaptureAction {
    /// Копирование в буфер обмена Wayland.
    Copy,
    /// Атомарное сохранение в файл на диск.
    Save,
    /// Поиск в Google Lens.
    Lens,
    /// Анализ через Vision LLM / перевод.
    Ai,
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
            info!(
                mode = ?args.mode,
                action = ?args.action,
                no_toolbar = args.no_toolbar,
                "Запрос на захват экрана"
            );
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
