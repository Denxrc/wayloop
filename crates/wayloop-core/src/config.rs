//! Модуль загрузки и валидации конфигурации Wayloop.

use crate::error::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Корневая конфигурация утилиты Wayloop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Config {
    /// Общие параметры поведения.
    #[serde(default)]
    pub general: GeneralConfig,

    /// Параметры безопасности и Watchdog.
    #[serde(default)]
    pub security: SecurityConfig,

    /// Настройки верхней капсулы инструментов.
    #[serde(default)]
    pub toolbar: ToolbarConfig,

    /// Параметры логики выделения области.
    #[serde(default)]
    pub selection: SelectionConfig,

    /// Цветовая палитра и стили оформления.
    #[serde(default)]
    pub theme: ThemeConfig,

    /// Настройки сохранения файлов на диск.
    #[serde(default)]
    pub storage: StorageConfig,

    /// Настройки внешних провайдеров.
    #[serde(default)]
    pub providers: ProvidersConfig,

    /// Настройки системных уведомлений.
    #[serde(default)]
    pub notifications: NotificationsConfig,

    /// Настройки будущего окна результатов (Этап 5).
    #[serde(default)]
    pub result_window: ResultWindowConfig,
}

impl Config {
    /// Загружает конфигурацию из строки формата TOML.
    pub fn from_toml(content: &str) -> CoreResult<Self> {
        toml::from_str(content).map_err(|err| CoreError::Config(err.to_string()))
    }

    /// Загружает конфигурацию из указанного файла.
    pub fn load_from_path(path: &Path) -> CoreResult<Self> {
        let content = std::fs::read_to_string(path).map_err(|err| CoreError::Io {
            context: format!("чтение файла конфигурации {:?}", path),
            source: err,
        })?;
        Self::from_toml(&content)
    }

    /// Загружает конфигурацию из стандартного пути (`~/.config/wayloop/config.toml`),
    /// либо возвращает значения по умолчанию при отсутствии файла.
    pub fn load_or_default() -> Self {
        Self::default_config_path()
            .filter(|p| p.exists())
            .and_then(|p| Self::load_from_path(&p).ok())
            .unwrap_or_default()
    }

    /// Возвращает стандартный путь к файлу конфигурации.
    pub fn default_config_path() -> Option<PathBuf> {
        if let Ok(xdg_config) = std::env::var("XDG_CONFIG_HOME") {
            let trimmed = xdg_config.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed).join("wayloop").join("config.toml"));
            }
        }
        std::env::var("HOME").ok().map(|home| {
            PathBuf::from(home)
                .join(".config")
                .join("wayloop")
                .join("config.toml")
        })
    }
}

/// Общие параметры поведения приложения.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneralConfig {
    /// Язык интерфейса приложения (en, ru, auto).
    #[serde(default)]
    pub language: LanguagePreference,

    /// Режим выделения по умолчанию.
    #[serde(default = "default_mode")]
    pub default_mode: CaptureMode,

    /// Целевое действие по умолчанию.
    #[serde(default = "default_action")]
    pub default_action: CaptureAction,

    /// Отображать ли верхнюю капсулу при стандартном запуске.
    #[serde(default = "default_true")]
    pub show_toolbar: bool,

    /// Переключение действий прокруткой колесика мыши до начала жеста.
    #[serde(default = "default_true")]
    pub scroll_switches_action: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            language: LanguagePreference::default(),
            default_mode: default_mode(),
            default_action: default_action(),
            show_toolbar: default_true(),
            scroll_switches_action: default_true(),
        }
    }
}

impl GeneralConfig {
    /// Разрешает актуальный язык интерфейса (с учетом системной локали при значении Auto).
    pub fn resolved_language(&self) -> ResolvedLanguage {
        match self.language {
            LanguagePreference::En => ResolvedLanguage::En,
            LanguagePreference::Ru => ResolvedLanguage::Ru,
            LanguagePreference::Auto => {
                let lang_env = std::env::var("LC_ALL")
                    .or_else(|_| std::env::var("LC_MESSAGES"))
                    .or_else(|_| std::env::var("LANG"))
                    .unwrap_or_default()
                    .to_lowercase();
                if lang_env.starts_with("ru") {
                    ResolvedLanguage::Ru
                } else {
                    ResolvedLanguage::En
                }
            }
        }
    }
}

/// Предпочитаемый язык интерфейса (CLI, GUI, уведомления).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LanguagePreference {
    /// Английский язык (по умолчанию).
    #[default]
    En,
    /// Русский язык.
    Ru,
    /// Автоопределение на основе системной переменной LANG / LC_ALL.
    Auto,
}

/// Разрешенный язык интерфейса (строго En или Ru).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResolvedLanguage {
    /// Английский язык.
    #[default]
    En,
    /// Русский язык.
    Ru,
}

/// Параметры безопасности и отказоустойчивости.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityConfig {
    /// Таймаут бездействия оверлея в секундах до автозакрытия.
    #[serde(default = "default_idle_timeout")]
    pub overlay_idle_timeout_secs: u64,

    /// Пауза перед отправкой SIGKILL оверлею при повторном хоткее (мс).
    #[serde(default = "default_kill_grace_ms")]
    pub overlay_kill_grace_ms: u64,

    /// Максимальный размер полезной нагрузки IPC в мегабайтах.
    #[serde(default = "default_max_ipc_mb")]
    pub max_ipc_payload_mb: u32,

    /// Блокировка любых сетевых запросов (офлайн-режим).
    #[serde(default)]
    pub offline_only: bool,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            overlay_idle_timeout_secs: default_idle_timeout(),
            overlay_kill_grace_ms: default_kill_grace_ms(),
            max_ipc_payload_mb: default_max_ipc_mb(),
            offline_only: false,
        }
    }
}

/// Настройки положения и отступов верхней капсулы инструментов.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolbarConfig {
    /// Положение панели (пресет или точные логические координаты).
    #[serde(default)]
    pub position: ToolbarPosition,

    /// Отступ от края экрана в логических пикселях.
    #[serde(default = "default_toolbar_margin")]
    pub margin: i32,
}

impl Default for ToolbarConfig {
    fn default() -> Self {
        Self {
            position: ToolbarPosition::default(),
            margin: default_toolbar_margin(),
        }
    }
}

/// Варианты позиционирования панели инструментов.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ToolbarPosition {
    /// Готовый пресет положения относительно границ экрана.
    Preset(ToolbarPreset),
    /// Точные логические координаты { x, y }.
    Exact {
        /// Координата X.
        x: i32,
        /// Координата Y.
        y: i32,
    },
}

impl Default for ToolbarPosition {
    fn default() -> Self {
        Self::Preset(ToolbarPreset::TopCenter)
    }
}

/// Пресеты положения верхней капсулы.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ToolbarPreset {
    /// По центру у верхнего края.
    #[default]
    TopCenter,
    /// В левом верхнем углу.
    TopLeft,
    /// В правом верхнем углу.
    TopRight,
    /// По центру у нижнего края.
    BottomCenter,
    /// В левом нижнем углу.
    BottomLeft,
    /// В правом нижнем углу.
    BottomRight,
}

/// Параметры выделения и геометрии.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectionConfig {
    /// Минимальный размер выделения (px) для фильтрации случайных кликов.
    #[serde(default = "default_min_selection_px")]
    pub min_selection_px: u32,

    /// Автоматический запас вокруг кривой лассо (px).
    #[serde(default = "default_lasso_padding")]
    pub lasso_padding: u32,

    /// Прозрачность затемнения экрана вне зоны выделения (0.0 .. 1.0).
    #[serde(default = "default_dim_opacity")]
    pub dim_opacity: f32,

    /// Толщина линии рамки / лассо.
    #[serde(default = "default_stroke_width")]
    pub stroke_width: f32,
}

impl Default for SelectionConfig {
    fn default() -> Self {
        Self {
            min_selection_px: default_min_selection_px(),
            lasso_padding: default_lasso_padding(),
            dim_opacity: default_dim_opacity(),
            stroke_width: default_stroke_width(),
        }
    }
}

/// Цветовая палитра оформления интерфейса.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeConfig {
    /// Цвет фона панелей (RGBA hex).
    #[serde(default = "default_background_color")]
    pub background: String,

    /// Акцентный цвет выделения и активных кнопок.
    #[serde(default = "default_accent_color")]
    pub accent: String,

    /// Цвет переднего плана (текст и иконки).
    #[serde(default = "default_foreground_color")]
    pub foreground: String,

    /// Радиус скругления углов.
    #[serde(default = "default_corner_radius")]
    pub corner_radius: u32,

    /// Семейство шрифтов.
    #[serde(default = "default_font_family")]
    pub font_family: String,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            background: default_background_color(),
            accent: default_accent_color(),
            foreground: default_foreground_color(),
            corner_radius: default_corner_radius(),
            font_family: default_font_family(),
        }
    }
}

/// Настройки каталога и шаблонов файлов.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageConfig {
    /// Каталог сохранения скриншотов (поддерживает `~`).
    #[serde(default = "default_save_dir")]
    pub save_dir: String,

    /// Шаблон имени файла с переменными даты и времени (`%Y`, `%m`, `%d`, `%H`, `%M`, `%S`).
    #[serde(default = "default_filename_format")]
    pub filename_format: String,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            save_dir: default_save_dir(),
            filename_format: default_filename_format(),
        }
    }
}

impl StorageConfig {
    /// Раскрывает путь каталога сохранения с учетом тильды `~` домашней директории.
    pub fn resolved_save_dir(&self) -> PathBuf {
        if let Ok(home) = std::env::var("HOME") {
            if self.save_dir == "~" {
                return PathBuf::from(home);
            }
            if let Some(relative) = self.save_dir.strip_prefix("~/") {
                return PathBuf::from(home).join(relative);
            }
        }
        PathBuf::from(&self.save_dir)
    }
}

/// Настройки поддерживаемых провайдеров действий.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProvidersConfig {
    /// Конфигурация Google Lens.
    #[serde(default)]
    pub google_lens: GoogleLensConfig,
}

/// Настройки для интеграции с Google Lens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoogleLensConfig {
    /// Максимальный размер по длинной стороне перед отправкой в сеть.
    #[serde(default = "default_lens_dimension")]
    pub max_dimension: u32,

    /// Формат сжатия для отправки (`jpeg` или `webp`).
    #[serde(default = "default_lens_format")]
    pub upload_format: String,

    /// Качество сжатия (0..100).
    #[serde(default = "default_lens_quality")]
    pub quality: u8,

    /// Таймаут сетевого запроса в секундах.
    #[serde(default = "default_lens_timeout")]
    pub timeout_secs: u64,

    /// Разрешенные домены перенаправления.
    #[serde(default = "default_allowed_domains")]
    pub allowed_domains: Vec<String>,
}

impl Default for GoogleLensConfig {
    fn default() -> Self {
        Self {
            max_dimension: default_lens_dimension(),
            upload_format: default_lens_format(),
            quality: default_lens_quality(),
            timeout_secs: default_lens_timeout(),
            allowed_domains: default_allowed_domains(),
        }
    }
}

/// Настройки системных D-Bus уведомлений.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationsConfig {
    /// Показывать уведомления при сетевых ошибках и сбоях.
    #[serde(default = "default_true")]
    pub on_error: bool,

    /// Показывать уведомление при успешном сохранении на диск.
    #[serde(default = "default_true")]
    pub on_save: bool,

    /// Показывать уведомление при копировании в буфер обмена.
    #[serde(default)]
    pub on_copy: bool,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            on_error: default_true(),
            on_save: default_true(),
            on_copy: false,
        }
    }
}

/// Настройки будущего плавающего окна вывода (Этап 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultWindowConfig {
    /// Протокольный бэкенд окна (`toplevel` или `layer_shell`).
    #[serde(default = "default_window_backend")]
    pub backend: String,

    /// Ширина окна по умолчанию.
    #[serde(default = "default_window_width")]
    pub width: u32,

    /// Высота окна по умолчанию.
    #[serde(default = "default_window_height")]
    pub height: u32,
}

impl Default for ResultWindowConfig {
    fn default() -> Self {
        Self {
            backend: default_window_backend(),
            width: default_window_width(),
            height: default_window_height(),
        }
    }
}

/// Режимы выделения области экрана.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureMode {
    /// Прямоугольная область.
    Rect,
    /// Свободная обводка (лассо).
    #[default]
    Lasso,
    /// Весь активный экран.
    Full,
}

/// Целевые действия над захваченным фрагментом.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureAction {
    /// Копирование в буфер обмена Wayland.
    #[default]
    Copy,
    /// Атомарное сохранение файла на диск.
    Save,
    /// Поиск в Google Lens.
    Lens,
    /// Перевод / анализ нейросетью.
    Ai,
}

// Функции значений по умолчанию для serde
fn default_true() -> bool {
    true
}

fn default_mode() -> CaptureMode {
    CaptureMode::Lasso
}

fn default_action() -> CaptureAction {
    CaptureAction::Copy
}

fn default_idle_timeout() -> u64 {
    90
}

fn default_kill_grace_ms() -> u64 {
    200
}

fn default_max_ipc_mb() -> u32 {
    50
}

fn default_toolbar_margin() -> i32 {
    16
}

fn default_min_selection_px() -> u32 {
    8
}

fn default_lasso_padding() -> u32 {
    4
}

fn default_dim_opacity() -> f32 {
    0.42
}

fn default_stroke_width() -> f32 {
    2.5
}

fn default_background_color() -> String {
    "#181825E6".to_string()
}

fn default_accent_color() -> String {
    "#38BDF8FF".to_string()
}

fn default_foreground_color() -> String {
    "#F8FAFCFF".to_string()
}

fn default_corner_radius() -> u32 {
    12
}

fn default_font_family() -> String {
    "Noto Sans".to_string()
}

fn default_save_dir() -> String {
    "~/Pictures/Screenshots".to_string()
}

fn default_filename_format() -> String {
    "wayloop_%Y-%m-%d_%H-%M-%S.png".to_string()
}

fn default_lens_dimension() -> u32 {
    1100
}

fn default_lens_format() -> String {
    "jpeg".to_string()
}

fn default_lens_quality() -> u8 {
    85
}

fn default_lens_timeout() -> u64 {
    10
}

fn default_allowed_domains() -> Vec<String> {
    vec!["lens.google.com".to_string(), "www.google.com".to_string()]
}

fn default_window_backend() -> String {
    "toplevel".to_string()
}

fn default_window_width() -> u32 {
    460
}

fn default_window_height() -> u32 {
    540
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let config = Config::default();
        assert_eq!(config.general.default_mode, CaptureMode::Lasso);
        assert_eq!(config.general.default_action, CaptureAction::Copy);
        assert_eq!(config.security.overlay_idle_timeout_secs, 90);
        assert_eq!(config.security.max_ipc_payload_mb, 50);
        assert_eq!(config.selection.min_selection_px, 8);
        assert_eq!(config.selection.lasso_padding, 4);
    }

    #[test]
    fn test_parse_spec_config() {
        let toml_str = r##"
            [general]
            default_mode = "lasso"
            default_action = "copy"
            show_toolbar = true
            scroll_switches_action = true

            [security]
            overlay_idle_timeout_secs = 90
            overlay_kill_grace_ms = 200
            max_ipc_payload_mb = 50
            offline_only = false

            [toolbar]
            position = "top-center"
            margin = 16

            [selection]
            min_selection_px = 8
            lasso_padding = 4
            dim_opacity = 0.42
            stroke_width = 2.5

            [theme]
            background = "#181825E6"
            accent = "#38BDF8FF"
            foreground = "#F8FAFCFF"
            corner_radius = 12
            font_family = "Noto Sans"

            [storage]
            save_dir = "~/Pictures/Screenshots"
            filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"

            [providers.google_lens]
            max_dimension = 1100
            upload_format = "jpeg"
            quality = 85
            timeout_secs = 10
            allowed_domains = ["lens.google.com", "www.google.com"]

            [notifications]
            on_error = true
            on_save = true
            on_copy = false

            [result_window]
            backend = "toplevel"
            width = 460
            height = 540
        "##;

        let config = Config::from_toml(toml_str).expect("Конфигурация из спеки должна парситься");
        assert_eq!(config.general.default_mode, CaptureMode::Lasso);
        assert_eq!(
            config.toolbar.position,
            ToolbarPosition::Preset(ToolbarPreset::TopCenter)
        );
        assert_eq!(config.providers.google_lens.quality, 85);
        assert_eq!(config.result_window.width, 460);
    }

    #[test]
    fn test_parse_exact_coordinates_toolbar() {
        let toml_str = r#"
            [toolbar]
            position = { x = 640, y = 24 }
            margin = 12
        "#;

        let config = Config::from_toml(toml_str).expect("Точные координаты должны парситься");
        assert_eq!(
            config.toolbar.position,
            ToolbarPosition::Exact { x: 640, y: 24 }
        );
        assert_eq!(config.toolbar.margin, 12);
    }

    #[test]
    fn test_resolved_save_dir_with_tilde() {
        let storage = StorageConfig {
            save_dir: "~/Pictures/Screenshots".to_string(),
            filename_format: "test.png".to_string(),
        };

        let resolved = storage.resolved_save_dir();
        if let Ok(home) = std::env::var("HOME") {
            assert_eq!(resolved, PathBuf::from(home).join("Pictures/Screenshots"));
        }
    }

    #[test]
    fn test_language_preference_parsing() {
        let toml_ru = r#"
            [general]
            language = "ru"
        "#;
        let config_ru = Config::from_toml(toml_ru).expect("Парсинг языка ru");
        assert_eq!(config_ru.general.language, LanguagePreference::Ru);
        assert_eq!(config_ru.general.resolved_language(), ResolvedLanguage::Ru);

        let toml_en = r#"
            [general]
            language = "en"
        "#;
        let config_en = Config::from_toml(toml_en).expect("Парсинг языка en");
        assert_eq!(config_en.general.language, LanguagePreference::En);
        assert_eq!(config_en.general.resolved_language(), ResolvedLanguage::En);
    }
}
