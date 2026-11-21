//! Ошибки подсистемы захвата экрана.

use thiserror::Error;

/// Ошибки при взаимодействии с протоколами захвата Wayland.
#[derive(Debug, Error)]
pub enum CaptureError {
    /// Протокол захвата не поддерживается текущим композитором.
    #[error("Протокол захвата экрана не поддерживается композитором")]
    UnsupportedProtocol,

    /// Ошибка подключения к Wayland дисплею.
    #[error("Не удалось подключиться к Wayland дисплею: {0}")]
    Connection(String),

    /// В сессии Wayland не обнаружено активных дисплеев (wl_output).
    #[error("Не найдено активных мониторов (wl_output) для захвата экрана")]
    NoOutputsFound,

    /// Ошибка протокола Wayland при согласовании буферов.
    #[error("Ошибка протокола Wayland: {0}")]
    WaylandProtocol(String),

    /// Неподдерживаемый формат цвета пикселей.
    #[error("Неподдерживаемый формат пикселей: {0}")]
    UnsupportedFormat(String),

    /// Размер предоставленного буфера меньше ожидаемого для кадра.
    #[error("Недостаточный размер буфера: ожидалось {expected} байт, получено {actual} байт")]
    BufferTooSmall {
        /// Ожидаемый размер.
        expected: usize,
        /// Фактический размер.
        actual: usize,
    },

    /// Ошибка кодирования изображения (PNG).
    #[error("Ошибка кодирования изображения: {0}")]
    Encoding(String),

    /// Ошибка при захвате кадра вывода.
    #[error("Сбой захвата кадра для вывода '{output}': {reason}")]
    CaptureFailed {
        /// Название или идентификатор монитора.
        output: String,
        /// Причина сбоя.
        reason: String,
    },

    /// Системная ошибка ввода-вывода.
    #[error("Ошибка ввода-вывода ({context}): {source}")]
    Io {
        /// Контекст операции.
        context: String,
        /// Исходная системная ошибка.
        #[source]
        source: std::io::Error,
    },
}

/// Псевдоним для Result в рамках wayloop-capture.
pub type CaptureResult<T> = Result<T, CaptureError>;

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_capture_error_display() {
        let err = CaptureError::UnsupportedProtocol;
        assert_eq!(
            err.to_string(),
            "Протокол захвата экрана не поддерживается композитором"
        );

        let buf_err = CaptureError::BufferTooSmall {
            expected: 1000,
            actual: 500,
        };
        assert_eq!(
            buf_err.to_string(),
            "Недостаточный размер буфера: ожидалось 1000 байт, получено 500 байт"
        );
    }
}
