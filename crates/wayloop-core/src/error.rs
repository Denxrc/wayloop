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

    /// Размер полезной нагрузки IPC превышает допустимый лимит.
    #[error("Размер нагрузки IPC ({size} байт) превышает лимит ({limit} байт)")]
    PayloadTooLarge {
        /// Фактический размер.
        size: usize,
        /// Установленный лимит.
        limit: usize,
    },

    /// Ошибка безопасности файловых путей.
    #[error("Нарушение безопасности пути: {0}")]
    PathSecurity(String),

    /// Ошибка подсистемы сохранения файлов.
    #[error("Сбой сохранения файла: {0}")]
    Storage(String),
}

/// Псевдоним для Result в рамках wayloop-core.
pub type CoreResult<T> = Result<T, CoreError>;

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_error_display() {
        let err = CoreError::Config("Некорректный синтаксис".to_string());
        assert_eq!(
            err.to_string(),
            "Ошибка конфигурации: Некорректный синтаксис"
        );

        let payload_err = CoreError::PayloadTooLarge {
            size: 60_000_000,
            limit: 50_000_000,
        };
        assert_eq!(
            payload_err.to_string(),
            "Размер нагрузки IPC (60000000 байт) превышает лимит (50000000 байт)"
        );
    }
}
