//! Подсистема захвата экрана Wayloop.
//!
//! Предоставляет абстракцию `CaptureBackend` для различных протоколов Wayland
//! (zwlr-screencopy-v1, ext-image-copy-capture-v1, xdg-desktop-portal)
//! и выполняет нормализацию пиксельных буферов.

#![forbid(unsafe_code)]

pub mod error;
pub mod pixel;
pub mod wlr_screencopy;

pub use error::{CaptureError, CaptureResult};
pub use pixel::{ShmPixelFormat, encode_to_png, normalize_to_rgba8};
pub use wlr_screencopy::WlrScreencopyBackend;

/// Захваченный кадр экрана с нормализованными пикселями RGBA8.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedFrame {
    /// Нормализованные байты в формате RGBA8.
    pub rgba: Vec<u8>,
    /// Физическая ширина кадра.
    pub width: u32,
    /// Физическая высота кадра.
    pub height: u32,
}

impl CapturedFrame {
    /// Создает новый объект кадра.
    pub fn new(rgba: Vec<u8>, width: u32, height: u32) -> Self {
        Self {
            rgba,
            width,
            height,
        }
    }

    /// Кодирует захваченный кадр в PNG байты без потерь.
    pub fn to_png(&self) -> CaptureResult<Vec<u8>> {
        pixel::encode_to_png(&self.rgba, self.width, self.height)
    }
}

/// Интерфейс бэкенда захвата экрана.
pub trait CaptureBackend: Send + Sync {
    /// Возвращает идентификатор бэкенда захвата.
    fn name(&self) -> &'static str;

    /// Захватывает полный кадр экрана с активного монитора.
    fn capture_screen(&self) -> CaptureResult<CapturedFrame>;
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_captured_frame_to_png() {
        // Создаем тестовый кадр 2x2
        let rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let frame = CapturedFrame::new(rgba, 2, 2);
        let png = frame.to_png().expect("Успешное кодирование в PNG");
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
    }
}
