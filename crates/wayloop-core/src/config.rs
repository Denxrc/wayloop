//! Configuration loading and validation module for Wayloop.

use crate::error::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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

/// General application behavior configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

    /// Allow switching actions via mouse wheel before gesture starts.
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
}

impl Default for ToolbarConfig {
    fn default() -> Self {
        Self {
            position: ToolbarPosition::default(),
            margin: default_toolbar_margin(),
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
    /// Capsule and panel background color (RGBA hex).
    #[serde(default = "default_background_color")]
    pub background: String,

    /// Accent color for active tools and selection border.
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

/// Action providers configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProvidersConfig {
    /// Google Lens integration configuration.
    #[serde(default)]
    pub google_lens: GoogleLensConfig,
}

/// Google Lens provider configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoogleLensConfig {
    /// Maximum dimension in pixels before uploading to network.
    #[serde(default = "default_lens_dimension")]
    pub max_dimension: u32,

    /// Upload image format (`jpeg` or `webp`).
    #[serde(default = "default_lens_format")]
    pub upload_format: String,

    /// Compression quality (0..100).
    #[serde(default = "default_lens_quality")]
    pub quality: u8,

    /// Network request timeout in seconds.
    #[serde(default = "default_lens_timeout")]
    pub timeout_secs: u64,

    /// Allowed redirect domains allowlist.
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
    /// Freeform lasso selection.
    #[default]
    Lasso,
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

        let config = Config::from_toml(toml_str).expect("Spec config must parse successfully");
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

        let config =
            Config::from_toml(toml_str).expect("Exact coordinates must parse successfully");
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
        let config_ru = Config::from_toml(toml_ru).expect("Parsing ru language");
        assert_eq!(config_ru.general.language, LanguagePreference::Ru);
        assert_eq!(config_ru.general.resolved_language(), ResolvedLanguage::Ru);

        let toml_en = r#"
            [general]
            language = "en"
        "#;
        let config_en = Config::from_toml(toml_en).expect("Parsing en language");
        assert_eq!(config_en.general.language, LanguagePreference::En);
        assert_eq!(config_en.general.resolved_language(), ResolvedLanguage::En);
    }

    #[test]
    fn test_load_from_path_failure_handling() {
        let dir = std::env::temp_dir().join(format!("wayloop_cfg_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);

        let missing = dir.join("missing.toml");
        assert!(matches!(
            Config::load_from_path(&missing),
            Err(CoreError::Io { .. })
        ));

        let invalid = dir.join("invalid.toml");
        std::fs::write(&invalid, "[security\nmax_ipc_payload_mb = \"bad\"").expect("write invalid");
        assert!(matches!(
            Config::load_from_path(&invalid),
            Err(CoreError::Config(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_effective_max_ipc_payload_bytes() {
        let mut sec = SecurityConfig::default();
        assert_eq!(sec.effective_max_ipc_payload_bytes(), 50 * 1024 * 1024);

        sec.max_ipc_payload_mb = 0;
        assert_eq!(sec.effective_max_ipc_payload_bytes(), 1024 * 1024);

        sec.max_ipc_payload_mb = u32::MAX;
        assert_eq!(sec.effective_max_ipc_payload_bytes(), u32::MAX);
    }
}
