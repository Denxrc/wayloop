//! Configuration loading and validation module for Wayloop.

use crate::error::{CoreError, CoreResult};
use crate::theme::{MotionScheme, ThemePreset, default_colors_file_string};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static CONFIG_TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Result of attempting to write the default configuration file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigInitOutcome {
    /// A new configuration file was created at the returned path.
    Created(PathBuf),
    /// An existing configuration file was preserved because `overwrite` was `false`.
    AlreadyExists(PathBuf),
    /// An existing configuration file was overwritten because `overwrite` was `true`.
    Overwritten(PathBuf),
}

/// Default English `config.toml` template containing all supported and reserved sections.
const DEFAULT_CONFIG_TEMPLATE_EN: &str = r##"# Wayloop configuration file
# Path: $XDG_CONFIG_HOME/wayloop/config.toml (fallback: ~/.config/wayloop/config.toml)
# Delete any key or section to fall back to built-in defaults.

[general]
# Interface language: "auto" | "en" | "ru"
language = "auto"
# Default selection mode (Stage 3+): "rect" | "lasso" | "smart" | "cutout" | "ellipse" | "rounded" | "full"
default_mode = "lasso"
# Default action after selection (Stage 3+): "copy" | "save" | "both" | "lens" | "ai"
default_action = "copy"
# Show top floating toolbar capsule (Stage 3+)
show_toolbar = true
# Mouse wheel role before selection ("modes" | "actions" | "off"). RMB+wheel, middle-click, or Shift+wheel switches the other group.
wheel_mode = "modes"

[security]
# Inactivity timeout in seconds before auto-closing the overlay (Stage 3+)
overlay_idle_timeout_secs = 90
# Grace period (ms) before escalating SIGTERM to SIGKILL on hotkey toggle
overlay_kill_grace_ms = 200
# Inhibit compositor global shortcuts while the overlay is open (zwp-keyboard-shortcuts-inhibit-v1).
# Note for Niri: to keep a hotkey toggle working while the overlay is active, add
# `allow-inhibiting=false` to that bind in ~/.config/niri/config.kdl.
inhibit_shortcuts = true
# Maximum IPC payload size in MB (enforced before allocating buffers; floor: 1 MB)
max_ipc_payload_mb = 50
# Block all external network providers (Stage 4+)
offline_only = false

[toolbar]
# Preset: "top-center" | "top-left" | "top-right" | "bottom-center" | "bottom-left" | "bottom-right"
# Or exact logical coordinates: { x = 640, y = 24 }
position = "top-center"
# Margin from screen edges in logical pixels
margin = 16
# Selection modes shown in the capsule (order preserved)
modes = ["smart", "rect", "lasso", "cutout", "ellipse", "rounded"]
# Quick actions shown in the capsule (order preserved)
actions = ["copy", "save", "both", "lens"]
# Show text labels next to icons in the capsule (false = compact icons with hover tooltip)
show_labels = false

[selection]
# Minimum selection size in pixels to ignore accidental clicks
min_selection_px = 8
# Padding added around lasso bounding box in pixels
lasso_padding = 4
# Dimming opacity for unselected screen area (0.0 .. 1.0)
dim_opacity = 0.42
# Selection border / lasso stroke width
stroke_width = 2.5

[theme]
# Palette preset: "material-blue" | "material-lavender" | "material-sage" | "material-rose" |
# "material-amber" | "material-mono" | "material-light" | "termonet" | "custom"
preset = "material-blue"
# Path to Termonet 19-role Material You palette file (used when preset = "termonet")
colors_file = "~/.config/wayloop/colors.toml"
# Colors in #RRGGBB or #RRGGBBAA hex format (used for "custom" seed derivation)
background = "#111318F0"
accent = "#A8C7FAFF"
foreground = "#E2E2E9FF"
corner_radius = 16
font_family = "Noto Sans"
# Base UI font size in logical pixels (11..=18)
font_size = 13
# Spring animation profile: "expressive" | "standard" | "off"
motion = "expressive"

[storage]
# Target directory for saved screenshots (supports leading ~)
save_dir = "~/Pictures/Screenshots"
# Filename template (UTC placeholders: %Y %m %d %H %M %S)
filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"

[clipboard]
# Enable background clipboard history collection
enabled = true
# Persist clipboard history on disk (0600, $XDG_STATE_HOME/wayloop/clipboard_history.bin).
# Default is false (RAM-only).
persist = false
# Maximum number of entries kept in history (10..=500)
max_entries = 100
# Maximum total memory budget for clipboard history in MB (8..=512)
max_memory_mb = 64
# Maximum size of a single clipboard entry in MB (1..=50)
max_entry_mb = 10
# Ignore entries flagged by password managers (e.g. x-kde-passwordManagerHint)
ignore_passwords = true
# Additional MIME types excluded from clipboard history
ignore_mime_types = ["x-kde-passwordManagerHint"]

[providers.google_lens]
# Search engine for visual search:
#   "google"         -> https://www.google.com/searchbyimage/upload (requires "www.google.com")
#   "google-lens-v3" -> https://lens.google.com/v3/upload (requires "lens.google.com")
#   "bing"           -> https://www.bing.com/images/search (requires "www.bing.com")
engine = "google"
# Maximum dimension in pixels before uploading (64..=4096)
max_dimension = 1100
# Upload image format: "jpeg" | "png" (EXIF metadata is always stripped)
upload_format = "jpeg"
# JPEG compression quality (1..=100)
quality = 85
# Timeout in seconds waiting for the browser to fetch the image
timeout_secs = 10
# Bare hostnames ONLY (no https://, no path, no trailing slash).
# NOTE: "www." is mandatory for Google and Bing (bare "google.com" fails on searchbyimage/upload).
allowed_domains = ["www.google.com", "lens.google.com", "www.bing.com"]

[notifications]
on_error = true
on_save = true
on_copy = false

[result_window]
# Reserved for Stage 5: "toplevel" | "layer_shell"
backend = "toplevel"
width = 460
height = 540
"##;

/// Default Russian `config.toml` template containing all supported and reserved sections.
const DEFAULT_CONFIG_TEMPLATE_RU: &str = r##"# Файл конфигурации Wayloop
# Путь: $XDG_CONFIG_HOME/wayloop/config.toml (по умолчанию: ~/.config/wayloop/config.toml)
# Любой параметр или секцию можно удалить — подставится встроенное значение по умолчанию.

[general]
# Язык интерфейса: "auto" | "en" | "ru"
language = "auto"
# Режим выделения по умолчанию (Этап 3+): "rect" | "lasso" | "smart" | "cutout" | "ellipse" | "rounded" | "full"
default_mode = "lasso"
# Действие после выделения (Этап 3+): "copy" | "save" | "both" | "lens" | "ai"
default_action = "copy"
# Показывать верхнюю капсулу тулбара (Этап 3+)
show_toolbar = true
# Роль колеса мыши до выделения ("modes" | "actions" | "off"). ПКМ+колесо, клик СКМ или Shift+колесо переключают вторую группу.
wheel_mode = "modes"

[security]
# Таймаут бездействия (в секундах) до автозакрытия оверлея (Этап 3+)
overlay_idle_timeout_secs = 90
# Пауза (мс) перед SIGKILL при повторном вызове хоткея (toggle)
overlay_kill_grace_ms = 200
# Блокировать глобальные хоткеи композитора, пока открыт оверлей (zwp-keyboard-shortcuts-inhibit-v1).
# Примечание для Niri: чтобы повторный хоткей wayloop capture всё равно закрывал оверлей,
# добавьте `allow-inhibiting=false` к этому бинду в ~/.config/niri/config.kdl.
inhibit_shortcuts = true
# Максимальный размер IPC-пейлоада в МБ (проверяется до аллокации; минимум 1 МБ)
max_ipc_payload_mb = 50
# Запретить все внешние сетевые запросы провайдеров (Этап 4+)
offline_only = false

[toolbar]
# Пресет: "top-center" | "top-left" | "top-right" | "bottom-center" | "bottom-left" | "bottom-right"
# Либо точные логические координаты: { x = 640, y = 24 }
position = "top-center"
# Отступ от края экрана в логических пикселях
margin = 16
# Режимы выделения, отображаемые в капсуле (в указанном порядке)
modes = ["smart", "rect", "lasso", "cutout", "ellipse", "rounded"]
# Быстрые действия, отображаемые в капсуле (в указанном порядке)
actions = ["copy", "save", "both", "lens"]
# Показывать текстовые подписи рядом с иконками (false = компактные иконки с подсказкой при наведении)
show_labels = false

[selection]
# Минимальный размер выделения в пикселях (отсекает случайные клики)
min_selection_px = 8
# Автоматический отступ вокруг bounding box лассо в пикселях
lasso_padding = 4
# Прозрачность затемнения экрана вне выделения (0.0 .. 1.0)
dim_opacity = 0.42
# Толщина рамки / линии лассо
stroke_width = 2.5

[theme]
# Пресет палитры: "material-blue" | "material-lavender" | "material-sage" | "material-rose" |
# "material-amber" | "material-mono" | "material-light" | "termonet" | "custom"
preset = "material-blue"
# Путь к файлу 19-ролевой палитры Material You от Termonet (при preset = "termonet")
colors_file = "~/.config/wayloop/colors.toml"
# Цвета в формате #RRGGBB или #RRGGBBAA (для "custom" seed-генерации)
background = "#111318F0"
accent = "#A8C7FAFF"
foreground = "#E2E2E9FF"
corner_radius = 16
font_family = "Noto Sans"
# Базовый размер шрифта интерфейса в логических пикселях (11..=18)
font_size = 13
# Профиль пружинных анимаций: "expressive" | "standard" | "off"
motion = "expressive"

[storage]
# Директория для сохранения скриншотов (поддерживает ~)
save_dir = "~/Pictures/Screenshots"
# Шаблон имени файла (UTC: %Y %m %d %H %M %S)
filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"

[clipboard]
# Включить фоновый сбор истории буфера обмена
enabled = true
# Сохранять историю буфера на диск (права 0600, $XDG_STATE_HOME/wayloop/clipboard_history.bin).
# По умолчанию false (строго в ОЗУ).
persist = false
# Максимальное количество записей в истории (10..=500)
max_entries = 100
# Максимальный общий бюджет памяти для истории в МБ (8..=512)
max_memory_mb = 64
# Максимальный размер одной записи в МБ (1..=50)
max_entry_mb = 10
# Игнорировать записи от менеджеров паролей (например, x-kde-passwordManagerHint)
ignore_passwords = true
# Дополнительные MIME-типы, исключаемые из истории
ignore_mime_types = ["x-kde-passwordManagerHint"]

[providers.google_lens]
# Движок визуального поиска:
#   "google"         -> https://www.google.com/searchbyimage/upload (нужен хост "www.google.com")
#   "google-lens-v3" -> https://lens.google.com/v3/upload (нужен хост "lens.google.com")
#   "bing"           -> https://www.bing.com/images/search (нужен хост "www.bing.com")
engine = "google"
# Максимальный размер стороны изображения перед отправкой (64..=4096)
max_dimension = 1100
# Формат отправки изображения: "jpeg" | "png" (метаданные EXIF всегда удаляются)
upload_format = "jpeg"
# Качество сжатия JPEG (1..=100)
quality = 85
# Таймаут ожидания запроса картинки браузером (в секундах)
timeout_secs = 10
# ТОЛЬКО голые имена хостов (без https://, без пути и слеша на конце).
# ВАЖНО: префикс "www." обязателен для Google и Bing (голый "google.com" не работает на searchbyimage/upload).
allowed_domains = ["www.google.com", "lens.google.com", "www.bing.com"]

[notifications]
on_error = true
on_save = true
on_copy = false

[result_window]
# Резерв (Этап 5): "toplevel" | "layer_shell"
backend = "toplevel"
width = 460
height = 540
"##;

/// Returns the commented default `config.toml` template for the resolved language.
pub fn default_config_template(lang: ResolvedLanguage) -> &'static str {
    match lang {
        ResolvedLanguage::En => DEFAULT_CONFIG_TEMPLATE_EN,
        ResolvedLanguage::Ru => DEFAULT_CONFIG_TEMPLATE_RU,
    }
}

/// Atomically writes the default configuration template to `path` with mode `0600`.
pub fn write_default_config(
    path: &Path,
    lang: ResolvedLanguage,
    overwrite: bool,
) -> CoreResult<ConfigInitOutcome> {
    if !overwrite && path.exists() {
        return Ok(ConfigInitOutcome::AlreadyExists(path.to_path_buf()));
    }

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        fs::create_dir_all(parent).map_err(|err| CoreError::Io {
            context: format!("creating configuration directory {:?}", parent),
            source: err,
        })?;
    }

    let counter = CONFIG_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_path = parent.join(format!(
        ".wayloop_cfg_tmp_{}_{}.tmp",
        std::process::id(),
        counter
    ));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp_path)
        .map_err(|err| CoreError::Io {
            context: format!("creating temporary config file {:?}", temp_path),
            source: err,
        })?;

    file.write_all(default_config_template(lang).as_bytes())
        .map_err(|err| {
            let _ = fs::remove_file(&temp_path);
            CoreError::Io {
                context: format!("writing temporary config file {:?}", temp_path),
                source: err,
            }
        })?;

    file.sync_all().map_err(|err| {
        let _ = fs::remove_file(&temp_path);
        CoreError::Io {
            context: format!("flushing temporary config file {:?}", temp_path),
            source: err,
        }
    })?;

    if overwrite {
        let existed = path.exists();
        fs::rename(&temp_path, path).map_err(|err| {
            let _ = fs::remove_file(&temp_path);
            CoreError::Io {
                context: format!("replacing config file {:?} from {:?}", path, temp_path),
                source: err,
            }
        })?;
        return if existed {
            Ok(ConfigInitOutcome::Overwritten(path.to_path_buf()))
        } else {
            Ok(ConfigInitOutcome::Created(path.to_path_buf()))
        };
    }

    match rustix::fs::renameat_with(
        rustix::fs::CWD,
        &temp_path,
        rustix::fs::CWD,
        path,
        rustix::fs::RenameFlags::NOREPLACE,
    ) {
        Ok(()) => Ok(ConfigInitOutcome::Created(path.to_path_buf())),
        Err(rustix::io::Errno::EXIST) => {
            let _ = fs::remove_file(&temp_path);
            Ok(ConfigInitOutcome::AlreadyExists(path.to_path_buf()))
        }
        Err(rustix::io::Errno::NOSYS | rustix::io::Errno::INVAL | rustix::io::Errno::OPNOTSUPP) => {
            match fs::hard_link(&temp_path, path) {
                Ok(()) => {
                    let _ = fs::remove_file(&temp_path);
                    Ok(ConfigInitOutcome::Created(path.to_path_buf()))
                }
                Err(link_err) if link_err.kind() == std::io::ErrorKind::AlreadyExists => {
                    let _ = fs::remove_file(&temp_path);
                    Ok(ConfigInitOutcome::AlreadyExists(path.to_path_buf()))
                }
                Err(link_err) => {
                    let _ = fs::remove_file(&temp_path);
                    Err(CoreError::Io {
                        context: format!("linking default config {:?} -> {:?}", temp_path, path),
                        source: link_err,
                    })
                }
            }
        }
        Err(err) => {
            let _ = fs::remove_file(&temp_path);
            Err(CoreError::Io {
                context: format!("publishing default config {:?} -> {:?}", temp_path, path),
                source: err.into(),
            })
        }
    }
}

/// Ensures a default `config.toml` exists at the user's config path without overwriting existing files.
/// Returns `Ok(Some(path))` if a new file was created, or `Ok(None)` if it already existed or no config path is available.
pub fn ensure_default_config_exists(lang: ResolvedLanguage) -> CoreResult<Option<PathBuf>> {
    let Some(path) = Config::default_config_path() else {
        return Ok(None);
    };
    if path.exists() {
        return Ok(None);
    }
    match write_default_config(&path, lang, false)? {
        ConfigInitOutcome::Created(created) => Ok(Some(created)),
        ConfigInitOutcome::AlreadyExists(_) | ConfigInitOutcome::Overwritten(_) => Ok(None),
    }
}

/// Root configuration struct for the Wayloop utility.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Config {
    /// General application behavior.
    #[serde(default)]
    pub general: GeneralConfig,

    /// Security and Watchdog parameters.
    #[serde(default)]
    pub security: SecurityConfig,

    /// Top toolbar capsule configuration.
    #[serde(default)]
    pub toolbar: ToolbarConfig,

    /// Selection area and geometry settings.
    #[serde(default)]
    pub selection: SelectionConfig,

    /// Theme color palette and styling.
    #[serde(default)]
    pub theme: ThemeConfig,

    /// Screenshot storage settings.
    #[serde(default)]
    pub storage: StorageConfig,

    /// Clipboard history and persistence configuration.
    #[serde(default)]
    pub clipboard: ClipboardConfig,

    /// External action providers configuration.
    #[serde(default)]
    pub providers: ProvidersConfig,

    /// System notification settings.
    #[serde(default)]
    pub notifications: NotificationsConfig,

    /// Future floating result window configuration (Stage 5).
    #[serde(default)]
    pub result_window: ResultWindowConfig,
}

impl Config {
    /// Loads configuration from a TOML format string.
    pub fn from_toml(content: &str) -> CoreResult<Self> {
        toml::from_str(content).map_err(|err| CoreError::Config(err.to_string()))
    }

    /// Loads configuration from the specified file path.
    pub fn load_from_path(path: &Path) -> CoreResult<Self> {
        let content = std::fs::read_to_string(path).map_err(|err| CoreError::Io {
            context: format!("reading configuration file {:?}", path),
            source: err,
        })?;
        Self::from_toml(&content)
    }

    /// Loads configuration from the default path (`~/.config/wayloop/config.toml`),
    /// returning `Ok(Config::default())` if the file does not exist, and propagating
    /// parse or I/O errors if the file exists but cannot be loaded.
    pub fn load() -> CoreResult<Self> {
        if let Some(path) = Self::default_config_path()
            && path.exists()
        {
            return Self::load_from_path(&path);
        }
        Ok(Self::default())
    }

    /// Loads configuration from the default path (`~/.config/wayloop/config.toml`),
    /// falling back to defaults if the file does not exist or fails to load.
    pub fn load_or_default() -> Self {
        match Self::load() {
            Ok(config) => config,
            Err(err) => {
                let path = Self::default_config_path();
                tracing::error!(
                    path = ?path,
                    error = %err,
                    "Failed to load configuration file; falling back to defaults"
                );
                Self::default()
            }
        }
    }

    /// Atomically saves the current configuration to `path` with mode `0600`.
    pub fn save_to_path(&self, path: &Path) -> CoreResult<()> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if !parent.exists() {
            fs::create_dir_all(parent).map_err(|err| CoreError::Io {
                context: format!("creating configuration directory {:?}", parent),
                source: err,
            })?;
        }

        let body = toml::to_string_pretty(self)
            .map_err(|err| CoreError::Serialization(format!("serializing config TOML: {}", err)))?;
        let content = format!(
            "# Wayloop configuration (saved from overlay settings)\n\n{}",
            body
        );

        let counter = CONFIG_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = parent.join(format!(
            ".wayloop_cfg_save_{}_{}.tmp",
            std::process::id(),
            counter
        ));

        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp_path)
            .map_err(|err| CoreError::Io {
                context: format!("creating temporary config file {:?}", temp_path),
                source: err,
            })?;

        file.write_all(content.as_bytes()).map_err(|err| {
            let _ = fs::remove_file(&temp_path);
            CoreError::Io {
                context: format!("writing temporary config file {:?}", temp_path),
                source: err,
            }
        })?;

        file.sync_all().map_err(|err| {
            let _ = fs::remove_file(&temp_path);
            CoreError::Io {
                context: format!("flushing temporary config file {:?}", temp_path),
                source: err,
            }
        })?;

        fs::rename(&temp_path, path).map_err(|err| {
            let _ = fs::remove_file(&temp_path);
            CoreError::Io {
                context: format!("replacing config file {:?} from {:?}", path, temp_path),
                source: err,
            }
        })?;

        Ok(())
    }

    /// Atomically saves the current configuration to the default user config path.
    pub fn save_to_default_path(&self) -> CoreResult<PathBuf> {
        let path = Self::default_config_path().ok_or_else(|| {
            CoreError::Config(
                "Could not determine configuration directory (HOME and XDG_CONFIG_HOME are unset)"
                    .to_string(),
            )
        })?;
        self.save_to_path(&path)?;
        Ok(path)
    }

    /// Returns the default path to the configuration file.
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

/// Primary group cycled by the mouse wheel before starting a selection gesture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum WheelMode {
    /// Mouse wheel cycles selection modes; RMB+wheel, middle-click, or Shift+wheel cycles actions.
    #[default]
    Modes,
    /// Mouse wheel cycles capture actions; RMB+wheel, middle-click, or Shift+wheel cycles modes.
    Actions,
    /// Disables mouse-wheel and middle-click capsule cycling.
    Off,
}

impl WheelMode {
    /// Cycles to the next mouse-wheel profile.
    pub const fn next(self) -> Self {
        match self {
            Self::Modes => Self::Actions,
            Self::Actions => Self::Off,
            Self::Off => Self::Modes,
        }
    }
}

#[derive(Debug, Deserialize)]
struct RawGeneralConfig {
    #[serde(default)]
    language: LanguagePreference,
    #[serde(default = "default_mode")]
    default_mode: CaptureMode,
    #[serde(default = "default_action")]
    default_action: CaptureAction,
    #[serde(default = "default_true")]
    show_toolbar: bool,
    #[serde(default)]
    wheel_mode: Option<WheelMode>,
    #[serde(default)]
    scroll_switches_action: Option<bool>,
}

impl From<RawGeneralConfig> for GeneralConfig {
    fn from(raw: RawGeneralConfig) -> Self {
        let wheel_mode = match (raw.wheel_mode, raw.scroll_switches_action) {
            (Some(explicit), _) => explicit,
            (None, Some(false)) => WheelMode::Off,
            (None, Some(true)) => WheelMode::Actions,
            (None, None) => WheelMode::Modes,
        };
        Self {
            language: raw.language,
            default_mode: raw.default_mode,
            default_action: raw.default_action,
            show_toolbar: raw.show_toolbar,
            wheel_mode,
        }
    }
}

/// General application behavior configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "RawGeneralConfig")]
pub struct GeneralConfig {
    /// Interface language preference (en, ru, auto).
    #[serde(default)]
    pub language: LanguagePreference,

    /// Default selection mode.
    #[serde(default = "default_mode")]
    pub default_mode: CaptureMode,

    /// Default target action.
    #[serde(default = "default_action")]
    pub default_action: CaptureAction,

    /// Whether to display top toolbar capsule on standard launch.
    #[serde(default = "default_true")]
    pub show_toolbar: bool,

    /// Primary group cycled by the mouse wheel before gesture starts.
    #[serde(default)]
    pub wheel_mode: WheelMode,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            language: LanguagePreference::default(),
            default_mode: default_mode(),
            default_action: default_action(),
            show_toolbar: default_true(),
            wheel_mode: WheelMode::default(),
        }
    }
}

impl GeneralConfig {
    /// Resolves the effective interface language (evaluating system locale when Auto).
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

/// Preferred interface language (CLI, GUI, notifications).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LanguagePreference {
    /// English.
    En,
    /// Russian localization.
    Ru,
    /// Auto-detect based on system LANG / LC_ALL variables (default).
    #[default]
    Auto,
}

/// Resolved interface language (strictly En or Ru).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResolvedLanguage {
    /// English.
    #[default]
    En,
    /// Russian.
    Ru,
}

/// Security, Watchdog, and robustness configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityConfig {
    /// Inactivity timeout in seconds before auto-closing overlay (Watchdog).
    #[serde(default = "default_idle_timeout")]
    pub overlay_idle_timeout_secs: u64,

    /// Grace period before sending SIGKILL to overlay on hotkey toggle (ms).
    #[serde(default = "default_kill_grace_ms")]
    pub overlay_kill_grace_ms: u64,

    /// Inhibit compositor global keyboard shortcuts while the overlay is open.
    #[serde(default = "default_true")]
    pub inhibit_shortcuts: bool,

    /// Maximum IPC payload size in megabytes.
    #[serde(default = "default_max_ipc_mb")]
    pub max_ipc_payload_mb: u32,

    /// Offline mode: blocks all external network requests.
    #[serde(default)]
    pub offline_only: bool,
}

impl SecurityConfig {
    /// Returns the effective IPC payload limit in bytes, enforcing a 1 MB minimum floor
    /// so `max_ipc_payload_mb = 0` cannot lock out control messages (`StatusRequest`, `StopRequest`).
    pub fn effective_max_ipc_payload_bytes(&self) -> u32 {
        self.max_ipc_payload_mb.max(1).saturating_mul(1024 * 1024)
    }
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            overlay_idle_timeout_secs: default_idle_timeout(),
            overlay_kill_grace_ms: default_kill_grace_ms(),
            inhibit_shortcuts: default_true(),
            max_ipc_payload_mb: default_max_ipc_mb(),
            offline_only: false,
        }
    }
}

/// Top toolbar position and margin settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolbarConfig {
    /// Toolbar position (preset or exact logical coordinates).
    #[serde(default)]
    pub position: ToolbarPosition,

    /// Margin from screen edge in logical pixels.
    #[serde(default = "default_toolbar_margin")]
    pub margin: i32,

    /// Ordered list of selection modes visible in the capsule.
    #[serde(default = "default_toolbar_modes")]
    pub modes: Vec<CaptureMode>,

    /// Ordered list of capture actions visible in the capsule.
    #[serde(default = "default_toolbar_actions")]
    pub actions: Vec<CaptureAction>,

    /// Display text labels alongside icons in the capsule (default: false for compact icons).
    #[serde(default)]
    pub show_labels: bool,
}

impl Default for ToolbarConfig {
    fn default() -> Self {
        Self {
            position: ToolbarPosition::default(),
            margin: default_toolbar_margin(),
            modes: default_toolbar_modes(),
            actions: default_toolbar_actions(),
            show_labels: false,
        }
    }
}

/// Toolbar positioning variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ToolbarPosition {
    /// Named preset relative to screen edges.
    Preset(ToolbarPreset),
    /// Exact logical coordinates { x, y }.
    Exact {
        /// X coordinate.
        x: i32,
        /// Y coordinate.
        y: i32,
    },
}

impl Default for ToolbarPosition {
    fn default() -> Self {
        Self::Preset(ToolbarPreset::TopCenter)
    }
}

/// Named toolbar position presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ToolbarPreset {
    /// Centered at top edge.
    #[default]
    TopCenter,
    /// Top-left corner.
    TopLeft,
    /// Top-right corner.
    TopRight,
    /// Centered at bottom edge.
    BottomCenter,
    /// Bottom-left corner.
    BottomLeft,
    /// Bottom-right corner.
    BottomRight,
}

/// Selection area and geometry settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectionConfig {
    /// Minimum selection dimensions in pixels to ignore accidental clicks.
    #[serde(default = "default_min_selection_px")]
    pub min_selection_px: u32,

    /// Automatic padding around lasso bounding box in pixels.
    #[serde(default = "default_lasso_padding")]
    pub lasso_padding: u32,

    /// Dimming opacity for unselected screen area (0.0 .. 1.0).
    #[serde(default = "default_dim_opacity")]
    pub dim_opacity: f32,

    /// Selection border / lasso stroke width.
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

/// Color theme palette for user interface elements.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeConfig {
    /// Active Material You preset, external Termonet loader, or custom seed mode.
    #[serde(default)]
    pub preset: ThemePreset,

    /// Path to Termonet 19-role Material You palette TOML file.
    #[serde(default = "default_colors_file_string")]
    pub colors_file: String,

    /// Capsule and panel background color (RGBA hex).
    #[serde(default = "default_background_color")]
    pub background: String,

    /// Accent color for active tools and selection border (also seed for `custom` preset).
    #[serde(default = "default_accent_color")]
    pub accent: String,

    /// Foreground color for text and icons.
    #[serde(default = "default_foreground_color")]
    pub foreground: String,

    /// Corner radius in logical pixels.
    #[serde(default = "default_corner_radius")]
    pub corner_radius: u32,

    /// Font family name.
    #[serde(default = "default_font_family")]
    pub font_family: String,

    /// Base UI font size in logical pixels (`11..=18`).
    #[serde(default = "default_font_size")]
    pub font_size: u32,

    /// Material 3 Expressive spring motion profile (`expressive`, `standard`, `off`).
    #[serde(default)]
    pub motion: MotionScheme,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            preset: ThemePreset::default(),
            colors_file: default_colors_file_string(),
            background: default_background_color(),
            accent: default_accent_color(),
            foreground: default_foreground_color(),
            corner_radius: default_corner_radius(),
            font_family: default_font_family(),
            font_size: default_font_size(),
            motion: MotionScheme::default(),
        }
    }
}

/// Screenshot storage and naming configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageConfig {
    /// Directory for saving screenshots (supports `~` expansion).
    #[serde(default = "default_save_dir")]
    pub save_dir: String,

    /// Filename pattern with date and time placeholders (`%Y`, `%m`, `%d`, `%H`, `%M`, `%S`).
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
    /// Resolves save directory path expanding leading tilde `~` to user's home directory.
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

/// Clipboard history, limits, privacy filters, and optional disk persistence settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardConfig {
    /// Whether background clipboard history collection is enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,

    /// Persist clipboard history to disk (`0600`). Defaults to `false` (RAM-only).
    #[serde(default)]
    pub persist: bool,

    /// Maximum number of entries kept in history (`10..=500`).
    #[serde(default = "default_clip_max_entries")]
    pub max_entries: usize,

    /// Maximum total memory budget for clipboard history in MB (`8..=512`).
    #[serde(default = "default_clip_max_memory_mb")]
    pub max_memory_mb: u32,

    /// Maximum size of a single clipboard entry in MB (`1..=50`).
    #[serde(default = "default_clip_max_entry_mb")]
    pub max_entry_mb: u32,

    /// Ignore entries flagged by password managers (e.g. `x-kde-passwordManagerHint`).
    #[serde(default = "default_true")]
    pub ignore_passwords: bool,

    /// MIME types excluded from clipboard history.
    #[serde(default = "default_clip_ignore_mime_types")]
    pub ignore_mime_types: Vec<String>,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            enabled: default_true(),
            persist: false,
            max_entries: default_clip_max_entries(),
            max_memory_mb: default_clip_max_memory_mb(),
            max_entry_mb: default_clip_max_entry_mb(),
            ignore_passwords: default_true(),
            ignore_mime_types: default_clip_ignore_mime_types(),
        }
    }
}

impl ClipboardConfig {
    /// Returns the clamped entry limit (`10..=500`).
    pub fn effective_max_entries(&self) -> usize {
        self.max_entries.clamp(10, 500)
    }

    /// Returns the clamped total memory budget in bytes (`8..=512` MB).
    pub fn effective_max_memory_bytes(&self) -> usize {
        (self.max_memory_mb.clamp(8, 512) as usize).saturating_mul(1024 * 1024)
    }

    /// Returns the clamped per-entry size limit in bytes (`1..=50` MB).
    pub fn effective_max_entry_bytes(&self) -> usize {
        (self.max_entry_mb.clamp(1, 50) as usize).saturating_mul(1024 * 1024)
    }

    /// Returns the default path for optional persisted clipboard history.
    pub fn default_history_path() -> Option<PathBuf> {
        if let Ok(xdg_state) = std::env::var("XDG_STATE_HOME") {
            let trimmed = xdg_state.trim();
            if !trimmed.is_empty() {
                return Some(
                    PathBuf::from(trimmed)
                        .join("wayloop")
                        .join("clipboard_history.bin"),
                );
            }
        }
        std::env::var("HOME").ok().and_then(|home| {
            let trimmed = home.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(
                    PathBuf::from(trimmed)
                        .join(".local")
                        .join("state")
                        .join("wayloop")
                        .join("clipboard_history.bin"),
                )
            }
        })
    }
}

/// Action providers configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProvidersConfig {
    /// Google Lens integration configuration.
    #[serde(default)]
    pub google_lens: GoogleLensConfig,
}

/// Visual search engine used by `CaptureAction::Lens`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum VisualSearchEngine {
    /// Google Search by Image (`https://www.google.com/searchbyimage/upload`).
    #[default]
    Google,
    /// Google Lens v3 upload endpoint (`https://lens.google.com/v3/upload`).
    GoogleLensV3,
    /// Bing Visual Search (`https://www.bing.com/images/search`).
    Bing,
}

impl VisualSearchEngine {
    /// Cycles to the next visual search engine.
    pub const fn next(self) -> Self {
        match self {
            Self::Google => Self::GoogleLensV3,
            Self::GoogleLensV3 => Self::Bing,
            Self::Bing => Self::Google,
        }
    }

    /// Returns the exact bare hostname required in `allowed_domains`.
    pub const fn host(self) -> &'static str {
        match self {
            Self::Google => "www.google.com",
            Self::GoogleLensV3 => "lens.google.com",
            Self::Bing => "www.bing.com",
        }
    }
}

/// Google Lens provider configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoogleLensConfig {
    /// Selected visual search engine.
    #[serde(default)]
    pub engine: VisualSearchEngine,

    /// Maximum dimension in pixels before uploading to network.
    #[serde(default = "default_lens_dimension")]
    pub max_dimension: u32,

    /// Upload image format (`jpeg` or `png`).
    #[serde(default = "default_lens_format")]
    pub upload_format: String,

    /// Compression quality (1..=100).
    #[serde(default = "default_lens_quality")]
    pub quality: u8,

    /// Timeout in seconds waiting for the browser trampoline request.
    #[serde(default = "default_lens_timeout")]
    pub timeout_secs: u64,

    /// Allowed target bare hostnames allowlist.
    #[serde(default = "default_allowed_domains")]
    pub allowed_domains: Vec<String>,
}

impl Default for GoogleLensConfig {
    fn default() -> Self {
        Self {
            engine: VisualSearchEngine::default(),
            max_dimension: default_lens_dimension(),
            upload_format: default_lens_format(),
            quality: default_lens_quality(),
            timeout_secs: default_lens_timeout(),
            allowed_domains: default_allowed_domains(),
        }
    }
}

/// System D-Bus notifications configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationsConfig {
    /// Show notification on network errors and failures.
    #[serde(default = "default_true")]
    pub on_error: bool,

    /// Show notification upon successful save to disk.
    #[serde(default = "default_true")]
    pub on_save: bool,

    /// Show notification upon copying to clipboard.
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

/// Future floating result window configuration (Stage 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultWindowConfig {
    /// Window backend protocol (`toplevel` or `layer_shell`).
    #[serde(default = "default_window_backend")]
    pub backend: String,

    /// Default window width.
    #[serde(default = "default_window_width")]
    pub width: u32,

    /// Default window height.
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

/// Screen selection modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureMode {
    /// Rectangular region selection.
    Rect,
    /// Freeform lasso selection cropped to its bounding box.
    #[default]
    Lasso,
    /// Smart Circle-to-Search selection with dynamic content snapping.
    Smart,
    /// Freeform lasso cutout with transparent background outside the contour.
    Cutout,
    /// Elliptical (or circular with Shift) selection with transparent background.
    Ellipse,
    /// Rounded rectangle selection with transparent corners.
    Rounded,
    /// Full active screen capture.
    Full,
}

/// Target actions performed on captured area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureAction {
    /// Copy to Wayland clipboard.
    #[default]
    Copy,
    /// Save atomically to disk.
    Save,
    /// Copy to Wayland clipboard and save atomically to disk.
    Both,
    /// Search with Google Lens.
    Lens,
    /// Translate / analyze with AI Vision LLM.
    Ai,
}

// Serde default helper functions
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

fn default_toolbar_modes() -> Vec<CaptureMode> {
    vec![
        CaptureMode::Smart,
        CaptureMode::Rect,
        CaptureMode::Lasso,
        CaptureMode::Cutout,
        CaptureMode::Ellipse,
        CaptureMode::Rounded,
    ]
}

fn default_toolbar_actions() -> Vec<CaptureAction> {
    vec![
        CaptureAction::Copy,
        CaptureAction::Save,
        CaptureAction::Both,
        CaptureAction::Lens,
    ]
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
    "#111318F0".to_string()
}

fn default_accent_color() -> String {
    "#A8C7FAFF".to_string()
}

fn default_foreground_color() -> String {
    "#E2E2E9FF".to_string()
}

fn default_corner_radius() -> u32 {
    16
}

fn default_font_family() -> String {
    "Noto Sans".to_string()
}

fn default_font_size() -> u32 {
    13
}

fn default_save_dir() -> String {
    "~/Pictures/Screenshots".to_string()
}

fn default_filename_format() -> String {
    "wayloop_%Y-%m-%d_%H-%M-%S.png".to_string()
}

fn default_clip_max_entries() -> usize {
    100
}

fn default_clip_max_memory_mb() -> u32 {
    64
}

fn default_clip_max_entry_mb() -> u32 {
    10
}

fn default_clip_ignore_mime_types() -> Vec<String> {
    vec!["x-kde-passwordManagerHint".to_string()]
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
    vec![
        "www.google.com".to_string(),
        "lens.google.com".to_string(),
        "www.bing.com".to_string(),
    ]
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
#[path = "config_test.rs"]
mod tests;
