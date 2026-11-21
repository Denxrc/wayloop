//! Подсистема захвата экрана Wayloop.
//!
//! Предоставляет абстракцию `CaptureBackend` для различных протоколов Wayland
//! (zwlr-screencopy-v1, ext-image-copy-capture-v1, xdg-desktop-portal)
//! и выполняет нормализацию пиксельных буферов.

#![forbid(unsafe_code)]

pub mod error;

pub use error::{CaptureError, CaptureResult};

/// Интерфейс бэкенда захвата экрана.
pub trait CaptureBackend: Send + Sync {
    /// Возвращает идентификатор бэкенда захвата.
    fn name(&self) -> &'static str;
}
