//! Модуль управления жизненным циклом демона Wayloop.

use anyhow::Result;
use tracing::info;

/// Запуск фонового процесса демона.
pub async fn run_daemon() -> Result<()> {
    info!(
        version = env!("CARGO_PKG_VERSION"),
        "Инициализация фонового демона wayloop"
    );
    Ok(())
}
