//! Геометрические вычисления, обработка лассо и позиционирование интерфейса.

use crate::config::{ToolbarPosition, ToolbarPreset};
use serde::{Deserialize, Serialize};

/// Двумерная точка в логических пикселях.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    /// Координата X.
    pub x: f64,
    /// Координата Y.
    pub y: f64,
}

impl Point {
    /// Создает новую точку.
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// Размеры области или экрана в пикселях.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dimensions {
    /// Ширина в пикселях.
    pub width: u32,
    /// Высота в пикселях.
    pub height: u32,
}

impl Dimensions {
    /// Создает структуру размеров.
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

/// Прямоугольная область вырезки кадра.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CropRect {
    /// Начальная координата X.
    pub x: u32,
    /// Начальная координата Y.
    pub y: u32,
    /// Ширина вырезки.
    pub width: u32,
    /// Высота вырезки.
    pub height: u32,
}

impl CropRect {
    /// Создает новый прямоугольник вырезки.
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Проверяет, удовлетворяет ли размер минимальному порогу случайного клика.
    pub fn is_valid(&self, min_selection_px: u32) -> bool {
        self.width >= min_selection_px && self.height >= min_selection_px
    }

    /// Применяет отступ лассо (lasso_padding) с ограничением по границам экрана.
    pub fn apply_padding_and_clamp(&self, padding: u32, screen: Dimensions) -> Self {
        let x = self.x.saturating_sub(padding);
        let y = self.y.saturating_sub(padding);

        let max_x = (self.x + self.width + padding).min(screen.width);
        let max_y = (self.y + self.height + padding).min(screen.height);

        let width = max_x.saturating_sub(x);
        let height = max_y.saturating_sub(y);

        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Масштабирует логические координаты в физические с учетом HiDPI фактора.
    pub fn to_physical(&self, scale_factor: f64) -> Self {
        let factor = if scale_factor <= 0.0 {
            1.0
        } else {
            scale_factor
        };
        Self {
            x: (self.x as f64 * factor).round() as u32,
            y: (self.y as f64 * factor).round() as u32,
            width: (self.width as f64 * factor).round() as u32,
            height: (self.height as f64 * factor).round() as u32,
        }
    }
}

/// Вычисляет минимальный ограничивающий прямоугольник (bounding box) по набору точек кривой.
pub fn bounding_box_from_points(points: &[Point]) -> Option<CropRect> {
    if points.is_empty() {
        return None;
    }

    let mut min_x = f64::MAX;
    let mut min_y = f64::MAX;
    let mut max_x = f64::MIN;
    let mut max_y = f64::MIN;

    for pt in points {
        if pt.x < min_x {
            min_x = pt.x;
        }
        if pt.y < min_y {
            min_y = pt.y;
        }
        if pt.x > max_x {
            max_x = pt.x;
        }
        if pt.y > max_y {
            max_y = pt.y;
        }
    }

    let x = min_x.max(0.0).floor() as u32;
    let y = min_y.max(0.0).floor() as u32;
    let width = (max_x - min_x).max(0.0).ceil() as u32;
    let height = (max_y - min_y).max(0.0).ceil() as u32;

    Some(CropRect::new(x, y, width, height))
}

/// Вычисляет экранные координаты панели инструментов с автоматическим clamp по границам дисплея.
pub fn compute_toolbar_position(
    position: &ToolbarPosition,
    margin: i32,
    toolbar_size: Dimensions,
    screen: Dimensions,
) -> (i32, i32) {
    let margin = margin.max(0);
    let tb_width = toolbar_size.width as i32;
    let tb_height = toolbar_size.height as i32;
    let screen_w = screen.width as i32;
    let screen_h = screen.height as i32;

    let (raw_x, raw_y) = match position {
        ToolbarPosition::Preset(preset) => match preset {
            ToolbarPreset::TopCenter => ((screen_w - tb_width) / 2, margin),
            ToolbarPreset::TopLeft => (margin, margin),
            ToolbarPreset::TopRight => (screen_w - tb_width - margin, margin),
            ToolbarPreset::BottomCenter => {
                ((screen_w - tb_width) / 2, screen_h - tb_height - margin)
            }
            ToolbarPreset::BottomLeft => (margin, screen_h - tb_height - margin),
            ToolbarPreset::BottomRight => {
                (screen_w - tb_width - margin, screen_h - tb_height - margin)
            }
        },
        ToolbarPosition::Exact { x, y } => (*x, *y),
    };

    // Ограничение (clamp), чтобы капсула никогда не уходила за края экрана
    let max_x = (screen_w - tb_width).max(0);
    let max_y = (screen_h - tb_height).max(0);

    let clamped_x = raw_x.clamp(0, max_x);
    let clamped_y = raw_y.clamp(0, max_y);

    (clamped_x, clamped_y)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_bounding_box_empty() {
        assert_eq!(bounding_box_from_points(&[]), None);
    }

    #[test]
    fn test_bounding_box_calculation() {
        let points = [
            Point::new(10.2, 20.7),
            Point::new(100.5, 50.1),
            Point::new(50.0, 150.9),
        ];

        let rect = bounding_box_from_points(&points)
            .expect("Ограничивающий прямоугольник должен быть рассчитан");
        assert_eq!(rect.x, 10);
        assert_eq!(rect.y, 20);
        assert_eq!(rect.width, 91);
        assert_eq!(rect.height, 131);
    }

    #[test]
    fn test_min_selection_px() {
        let rect = CropRect::new(0, 0, 7, 100);
        assert!(!rect.is_valid(8));

        let rect_valid = CropRect::new(0, 0, 8, 8);
        assert!(rect_valid.is_valid(8));
    }

    #[test]
    fn test_apply_padding_and_clamp() {
        let screen = Dimensions::new(1920, 1080);
        let rect = CropRect::new(2, 2, 50, 50);
        let padded = rect.apply_padding_and_clamp(4, screen);

        // x и y насыщаются до 0
        assert_eq!(padded.x, 0);
        assert_eq!(padded.y, 0);
        assert_eq!(padded.width, 56);
        assert_eq!(padded.height, 56);

        // Правый нижний угол
        let corner_rect = CropRect::new(1900, 1060, 20, 20);
        let corner_padded = corner_rect.apply_padding_and_clamp(10, screen);
        assert_eq!(corner_padded.x, 1890);
        assert_eq!(corner_padded.y, 1050);
        assert_eq!(corner_padded.width, 30); // 1920 - 1890 = 30
        assert_eq!(corner_padded.height, 30); // 1080 - 1050 = 30
    }

    #[test]
    fn test_hidpi_scale() {
        let rect = CropRect::new(10, 20, 100, 200);
        let scaled = rect.to_physical(1.5);
        assert_eq!(scaled.x, 15);
        assert_eq!(scaled.y, 30);
        assert_eq!(scaled.width, 150);
        assert_eq!(scaled.height, 300);
    }

    #[test]
    fn test_toolbar_position_clamp() {
        let screen = Dimensions::new(1920, 1080);
        let toolbar = Dimensions::new(200, 40);

        // Пресет TopCenter
        let (x, y) = compute_toolbar_position(
            &ToolbarPosition::Preset(ToolbarPreset::TopCenter),
            16,
            toolbar,
            screen,
        );
        assert_eq!(x, (1920 - 200) / 2);
        assert_eq!(y, 16);

        // Точные координаты с выходом за экран (должен сработать clamp)
        let (cx, cy) = compute_toolbar_position(
            &ToolbarPosition::Exact { x: 2500, y: -50 },
            16,
            toolbar,
            screen,
        );
        assert_eq!(cx, 1920 - 200);
        assert_eq!(cy, 0);
    }
}
