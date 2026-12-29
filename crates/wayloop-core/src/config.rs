//! Configuration loading and validation module for Wayloop.

mod io;

pub use io::{
    ConfigInitOutcome, default_config_template, ensure_default_config_exists, write_default_config,
};

use crate::theme::{MotionScheme, ThemePreset, default_colors_file_string};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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

    /// Local ONNX OCR (PP-OCRv5) configuration.
    #[serde(default)]
    pub ocr: OcrConfig,

    /// Future floating result window configuration (Stage 5).
    #[serde(default)]
    pub result_window: ResultWindowConfig,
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
    // Legacy v1.1.x compatibility shim; remove in v2.0.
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

    /// Show notification upon completing local OCR text recognition.
    #[serde(default = "default_true")]
    pub on_ocr: bool,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            on_error: default_true(),
            on_save: default_true(),
            on_copy: false,
            on_ocr: default_true(),
        }
    }
}

/// Local ONNX OCR (PP-OCRv5) configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrConfig {
    /// Custom directory containing PP-OCRv5 ONNX models and dictionary (supports `~`).
    /// Empty falls back to `$XDG_DATA_HOME/wayloop/models/ppocrv5`, then `~/.local/share/wayloop/models/ppocrv5`.
    #[serde(default)]
    pub models_dir: String,

    /// Recognition timeout in seconds (`5..=120`).
    #[serde(default = "default_ocr_timeout_secs")]
    pub timeout_secs: u64,

    /// Maximum side length in pixels fed to the text detector (`320..=4096`).
    #[serde(default = "default_ocr_max_side_len")]
    pub max_side_len: u32,

    /// Minimum line confidence threshold (`0.0..=1.0`, non-finite falls back to `0.5`).
    #[serde(default = "default_ocr_min_confidence")]
    pub min_confidence: f32,

    /// Normalize mixed-script Cyrillic/Latin lookalike homoglyphs in recognized words.
    #[serde(default = "default_true")]
    pub fix_homoglyphs: bool,

    /// Use system TLS certificate store when downloading OCR models.
    #[serde(default = "default_true")]
    pub use_system_certs: bool,

    /// Optional HTTPS mirror base URL for downloading PP-OCRv5 model artifacts.
    #[serde(default)]
    pub mirror_base_url: String,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            models_dir: String::new(),
            timeout_secs: default_ocr_timeout_secs(),
            max_side_len: default_ocr_max_side_len(),
            min_confidence: default_ocr_min_confidence(),
            fix_homoglyphs: default_true(),
            use_system_certs: default_true(),
            mirror_base_url: String::new(),
        }
    }
}

impl OcrConfig {
    /// Resolves the PP-OCRv5 models directory from explicit `raw` (expanding leading `~`),
    /// falling back to `$XDG_DATA_HOME/wayloop/models/ppocrv5`, then `~/.local/share/wayloop/models/ppocrv5`.
    pub fn resolve_models_dir_from(
        raw: &str,
        xdg_data_home: Option<&str>,
        home: Option<&str>,
    ) -> PathBuf {
        let trimmed = raw.trim();
        let clean_home = home.map(str::trim).filter(|s| !s.is_empty());
        if !trimmed.is_empty() {
            if let Some(h) = clean_home {
                if trimmed == "~" {
                    return PathBuf::from(h);
                }
                if let Some(relative) = trimmed.strip_prefix("~/") {
                    return PathBuf::from(h).join(relative);
                }
            }
            return PathBuf::from(trimmed);
        }
        if let Some(xdg) = xdg_data_home.map(str::trim).filter(|s| !s.is_empty()) {
            return PathBuf::from(xdg)
                .join("wayloop")
                .join("models")
                .join("ppocrv5");
        }
        if let Some(h) = clean_home {
            return PathBuf::from(h)
                .join(".local")
                .join("share")
                .join("wayloop")
                .join("models")
                .join("ppocrv5");
        }
        PathBuf::from(".local")
            .join("share")
            .join("wayloop")
            .join("models")
            .join("ppocrv5")
    }

    /// Resolves the PP-OCRv5 models directory using configuration and process environment.
    pub fn resolved_models_dir(&self) -> PathBuf {
        let xdg_data_home = std::env::var("XDG_DATA_HOME").ok();
        let home = std::env::var("HOME").ok();
        Self::resolve_models_dir_from(&self.models_dir, xdg_data_home.as_deref(), home.as_deref())
    }

    /// Returns the clamped OCR recognition timeout in seconds (`5..=120`).
    pub fn effective_timeout_secs(&self) -> u64 {
        self.timeout_secs.clamp(5, 120)
    }

    /// Returns the clamped detector maximum side length (`320..=4096`).
    pub fn effective_max_side_len(&self) -> u32 {
        self.max_side_len.clamp(320, 4096)
    }

    /// Returns the clamped confidence threshold (`0.0..=1.0`, mapping non-finite values to `0.5`).
    pub fn effective_min_confidence(&self) -> f32 {
        if self.min_confidence.is_finite() {
            self.min_confidence.clamp(0.0, 1.0)
        } else {
            default_ocr_min_confidence()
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
    /// Recognize text locally via PP-OCRv5 and copy it to the Wayland clipboard.
    Ocr,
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
        CaptureAction::Ocr,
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

fn default_ocr_timeout_secs() -> u64 {
    15
}

fn default_ocr_max_side_len() -> u32 {
    1536
}

fn default_ocr_min_confidence() -> f32 {
    0.5
}

#[cfg(test)]
#[path = "config_test.rs"]
mod tests;
