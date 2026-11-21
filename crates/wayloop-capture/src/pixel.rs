//! Нормализация форматов пикселей Wayland в RGBA8 и кодирование в PNG.

use crate::error::{CaptureError, CaptureResult};
use wayland_client::protocol::wl_shm::Format as WlFormat;

/// Поддерживаемые форматы разделяемой памяти wl_shm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShmPixelFormat {
    /// ARGB8888 (Little-Endian: BGRA).
    Argb8888,
    /// XRGB8888 (Little-Endian: BGRX).
    Xrgb8888,
    /// ABGR8888 (Little-Endian: RGBA).
    Abgr8888,
    /// XBGR8888 (Little-Endian: RGBX).
    Xbgr8888,
    /// RGBA8888 (Little-Endian: ABGR).
    Rgba8888,
    /// BGRA8888 (Little-Endian: ARGB).
    Bgra8888,
}

impl TryFrom<WlFormat> for ShmPixelFormat {
    type Error = CaptureError;

    fn try_from(fmt: WlFormat) -> Result<Self, Self::Error> {
        match fmt {
            WlFormat::Argb8888 => Ok(Self::Argb8888),
            WlFormat::Xrgb8888 => Ok(Self::Xrgb8888),
            WlFormat::Abgr8888 => Ok(Self::Abgr8888),
            WlFormat::Xbgr8888 => Ok(Self::Xbgr8888),
            WlFormat::Rgba8888 => Ok(Self::Rgba8888),
            WlFormat::Bgra8888 => Ok(Self::Bgra8888),
            other => Err(CaptureError::UnsupportedFormat(format!("{:?}", other))),
        }
    }
}

/// Преобразует сырой буфер `wl_shm` в нормализованный RGBA8 с учетом шага строки (stride) и `y_invert`.
pub fn normalize_to_rgba8(
    src: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    format: ShmPixelFormat,
    y_invert: bool,
) -> CaptureResult<Vec<u8>> {
    let min_stride = width.checked_mul(4).ok_or_else(|| {
        CaptureError::WaylandProtocol(format!("Переполнение размера строки для ширины {}", width))
    })?;

    if stride < min_stride {
        return Err(CaptureError::WaylandProtocol(format!(
            "Шаг строки stride ({}) меньше минимального размера пикселей ({})",
            stride, min_stride
        )));
    }

    let required_len = (height as usize) * (stride as usize);
    if src.len() < required_len {
        return Err(CaptureError::BufferTooSmall {
            expected: required_len,
            actual: src.len(),
        });
    }

    let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];

    for y in 0..height {
        let src_y = if y_invert { height - 1 - y } else { y };
        let row_start = src_y as usize * stride as usize;
        let dst_row_start = y as usize * width as usize * 4;

        for x in 0..width {
            let px_src = row_start + (x as usize * 4);
            let px_dst = dst_row_start + (x as usize * 4);

            let (r, g, b, a) = match format {
                // Little-Endian ARGB8888: байты [B, G, R, A]
                ShmPixelFormat::Argb8888 => (
                    src[px_src + 2],
                    src[px_src + 1],
                    src[px_src],
                    src[px_src + 3],
                ),
                // Little-Endian XRGB8888: байты [B, G, R, X] (непрозрачный)
                ShmPixelFormat::Xrgb8888 => (src[px_src + 2], src[px_src + 1], src[px_src], 255),
                // Little-Endian ABGR8888: байты [R, G, B, A]
                ShmPixelFormat::Abgr8888 => (
                    src[px_src],
                    src[px_src + 1],
                    src[px_src + 2],
                    src[px_src + 3],
                ),
                // Little-Endian XBGR8888: байты [R, G, B, X] (непрозрачный)
                ShmPixelFormat::Xbgr8888 => (src[px_src], src[px_src + 1], src[px_src + 2], 255),
                // Little-Endian RGBA8888: байты [A, B, G, R]
                ShmPixelFormat::Rgba8888 => (
                    src[px_src + 3],
                    src[px_src + 2],
                    src[px_src + 1],
                    src[px_src],
                ),
                // Little-Endian BGRA8888: байты [A, R, G, B]
                ShmPixelFormat::Bgra8888 => (
                    src[px_src + 1],
                    src[px_src + 2],
                    src[px_src + 3],
                    src[px_src],
                ),
            };

            rgba[px_dst] = r;
            rgba[px_dst + 1] = g;
            rgba[px_dst + 2] = b;
            rgba[px_dst + 3] = a;
        }
    }

    Ok(rgba)
}

/// Кодирует несжатый буфер RGBA8 в поток байтов PNG без потерь.
pub fn encode_to_png(rgba: &[u8], width: u32, height: u32) -> CaptureResult<Vec<u8>> {
    let expected_len = (width as usize) * (height as usize) * 4;
    if rgba.len() < expected_len {
        return Err(CaptureError::BufferTooSmall {
            expected: expected_len,
            actual: rgba.len(),
        });
    }

    let mut png_bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
    image::ImageEncoder::write_image(
        encoder,
        rgba,
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|err| CaptureError::Encoding(err.to_string()))?;

    Ok(png_bytes)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_xrgb_to_rgba() {
        // 1 пиксель XRGB8888 (Little-Endian: B=10, G=20, R=30, X=0)
        let src = [10, 20, 30, 0];
        let normalized = normalize_to_rgba8(&src, 1, 1, 4, ShmPixelFormat::Xrgb8888, false)
            .expect("Нормализация XRGB");

        assert_eq!(normalized, [30, 20, 10, 255]);
    }

    #[test]
    fn test_normalize_abgr_to_rgba() {
        // 1 пиксель ABGR8888 (Little-Endian: R=100, G=150, B=200, A=128)
        let src = [100, 150, 200, 128];
        let normalized = normalize_to_rgba8(&src, 1, 1, 4, ShmPixelFormat::Abgr8888, false)
            .expect("Нормализация ABGR");

        assert_eq!(normalized, [100, 150, 200, 128]);
    }

    #[test]
    fn test_normalize_y_invert() {
        // Изображение 1x2 (верхний пиксель черный, нижний белый)
        // Строка 0: [0, 0, 0, 255]
        // Строка 1: [255, 255, 255, 255]
        let src = [0, 0, 0, 255, 255, 255, 255, 255];

        let normalized = normalize_to_rgba8(&src, 1, 2, 4, ShmPixelFormat::Abgr8888, true)
            .expect("Нормализация y_invert");

        // При y_invert верхняя строка в результате должна стать белой, нижняя черной
        assert_eq!(&normalized[0..4], &[255, 255, 255, 255]);
        assert_eq!(&normalized[4..8], &[0, 0, 0, 255]);
    }

    #[test]
    fn test_normalize_with_stride_padding() {
        // Изображение 1x1, но stride = 8 (4 байта пиксель + 4 байта паддинг)
        let src = [1, 2, 3, 4, 99, 99, 99, 99];
        let normalized = normalize_to_rgba8(&src, 1, 1, 8, ShmPixelFormat::Abgr8888, false)
            .expect("Нормализация со stride");

        assert_eq!(normalized, [1, 2, 3, 4]);
    }

    #[test]
    fn test_encode_to_png() {
        // Красный пиксель 1x1
        let rgba = [255, 0, 0, 255];
        let png = encode_to_png(&rgba, 1, 1).expect("PNG кодирование");

        // Проверяем PNG сигнатуру: 0x89 'P' 'N' 'G' '\r' '\n' 0x1A '\n'
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
    }
}
