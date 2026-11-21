//! Типизированные ошибки ядра Wayloop.

use thiserror::Error;

/// Ошибки подсистем wayloop-core.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Ошибка сериализации или десериализации данных.
    #[error("Ошибка сериализации данных: {0}")]
    Serialization(String),

    /// Ошибка операций ввода-вывода.
    #[error("Ошибка ввода-вывода ({context}): {source}")]
    Io {
        /// Контекст операции.
        context: String,
        /// Исходная системная ошибка.
        #[source]
        source: std::io::Error,
    },

    /// Ошибка конфигурации.
    #[error("Ошибка конфигурации: {0}")]
    Config(String),

    /// Ошибка протокола IPC.
    #[error("Ошибка протокола IPC: {0}")]
    Ipc(String),
}

/// Псевдоним для Result в рамках wayloop-core.
pub type CoreResult<T> = Result<T, CoreError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_error_display() {
        let err = CoreError::Config("Некорректный синтаксис".to_string());
        assert_eq!(
            err.to_string(),
            "Ошибка конфигурации: Некорректный синтаксис"
        );
    }
}
