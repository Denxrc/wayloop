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

    /// Ошибка при захвате кадра вывода.
    #[error("Сбой захвата кадра для вывода '{output}': {reason}")]
    CaptureFailed {
        /// Название или идентификатор монитора.
        output: String,
        /// Причина сбоя.
        reason: String,
    },
}

/// Псевдоним для Result в рамках wayloop-capture.
pub type CaptureResult<T> = Result<T, CaptureError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_capture_error_display() {
        let err = CaptureError::UnsupportedProtocol;
        assert_eq!(
            err.to_string(),
            "Протокол захвата экрана не поддерживается композитором"
        );
    }
}
