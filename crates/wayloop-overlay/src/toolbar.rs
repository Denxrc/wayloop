//! Material 3 Expressive (Android 16) floating toolbar, companion FAB pill,
//! interactive sliders, spring-animated switches, and 4-tab settings sheet.

use crate::motion::{SwitchId, UiMotionState};
use crate::selection::{build_ellipse_path, build_rounded_rect_path};
use crate::text::TextRenderer;
use tiny_skia::{
    LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapMut, Rect, Stroke, Transform,
};
use wayloop_core::{
    CaptureAction, CaptureMode, Config, Dimensions, LanguagePreference, MaterialPalette, Messages,
    MotionScheme, ThemePreset, ToolbarConfig, ToolbarPosition, ToolbarPreset, VisualSearchEngine,
    WheelMode, compute_toolbar_position,
};

/// Canonical ordering of all selectable capture modes inside the settings sheet.
pub const ALL_CAPTURE_MODES: [CaptureMode; 7] = [
    CaptureMode::Smart,
    CaptureMode::Rect,
    CaptureMode::Lasso,
    CaptureMode::Cutout,
    CaptureMode::Ellipse,
    CaptureMode::Rounded,
    CaptureMode::Full,
];

/// Canonical ordering of all capture actions inside the settings sheet.
pub const ALL_CAPTURE_ACTIONS: [CaptureAction; 5] = [
    CaptureAction::Copy,
    CaptureAction::Save,
    CaptureAction::Both,
    CaptureAction::Lens,
    CaptureAction::Ai,
];

/// Built-in save directory quick presets shown on the System tab.
pub const SAVE_DIR_PRESETS: [&str; 3] = ["~/Pictures/Screenshots", "~/Pictures", "~/Desktop"];

/// Built-in filename format quick presets shown on the System tab.
pub const FILENAME_PRESETS: [&str; 2] = ["wayloop_%Y-%m-%d_%H-%M-%S.png", "shot_%Y%m%d_%H%M%S.png"];

/// Built-in font family quick cycle presets shown on the Theme tab.
pub const FONT_PRESETS: [&str; 4] = ["Noto Sans", "Inter", "Liberation Sans", "DejaVu Sans"];

/// Logical dimensions for the M3 Expressive Floating Toolbar + Companion Pill + Settings Sheet.
const BTN_HEIGHT: f32 = 36.0;
const ICON_BTN_WIDTH: f32 = 36.0;
const CAPSULE_PAD: f32 = 6.0;
const CAPSULE_HEIGHT: f32 = BTN_HEIGHT + CAPSULE_PAD * 2.0;
const COMPANION_GAP: f32 = 8.0;
const BTN_GAP: f32 = 4.0;
const SEP_SPACE: f32 = 12.0;

const BASE_SETTINGS_WIDTH: f32 = 384.0;
const SETTINGS_PAD: f32 = 12.0;
const SETTINGS_GAP: f32 = 10.0;
const CARD_GAP: f32 = 3.0;
const GROUP_GAP: f32 = 8.0;
const BASE_ROW_H: f32 = 32.0;
const BASE_SLIDER_ROW_H: f32 = 44.0;
const OUTER_CARD_R: f32 = 16.0;
const INNER_CARD_R: f32 = 5.0;

/// Returns `(base_font_px, ui_scale)` derived from `cfg.theme.font_size` (`11..=18`).
fn font_metrics_scale(font_size: u32) -> (f32, f32) {
    let base = font_size.clamp(11, 18) as f32;
    let ui_scale = (base / 13.0).clamp(0.92, 1.32);
    (base, ui_scale)
}

/// Active tab inside the inline `⚙` Material 3 Expressive settings sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    /// Capsule layout, visible modes/actions, startup defaults, margin, and language.
    #[default]
    Toolbar,
    /// Dimming opacity, border width, corner radius, lasso padding, and min size.
    Selection,
    /// Material You palette swatches, motion scheme, Termonet `colors.toml`, seed hex, and font.
    Theme,
    /// Clipboard history collection, persistence, privacy filter, and memory limits.
    Clipboard,
    /// Storage paths, filename template, watchdog, IPC limits, offline mode, and notifications.
    System,
}

impl SettingsTab {
    /// All tabs in segmented-bar display order.
    pub const ALL: [Self; 5] = [
        Self::Toolbar,
        Self::Selection,
        Self::Theme,
        Self::Clipboard,
        Self::System,
    ];

    /// Returns the localized tab title.
    pub fn label(self, messages: &Messages) -> &'static str {
        match self {
            Self::Toolbar => messages.tab_toolbar,
            Self::Selection => messages.tab_selection,
            Self::Theme => messages.tab_theme,
            Self::Clipboard => messages.tab_clipboard,
            Self::System => messages.tab_system,
        }
    }
}

/// Inline keyboard-editable text fields inside the settings sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditableField {
    /// Custom accent / seed HEX color (`#RRGGBB` or `#RRGGBBAA`).
    AccentHex,
    /// Path to Termonet 19-role `colors.toml` palette file.
    ColorsFile,
    /// Preferred UI font family name.
    FontFamily,
    /// Target directory for saved screenshots.
    SaveDir,
    /// UTC filename template.
    FilenameFormat,
}

/// Corner rounding role for Android 16 segmented card groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardGroupShape {
    /// Standalone single-row card (`OUTER_CARD_R` on all four corners).
    Single,
    /// First row in a multi-row group (large top, tight bottom).
    Top,
    /// Interior row in a multi-row group (tight corners all around).
    Middle,
    /// Last row in a multi-row group (tight top, large bottom).
    Bottom,
}

impl CardGroupShape {
    /// Returns `(top_radius, bottom_radius)` in logical pixels.
    fn radii(self) -> (f32, f32) {
        match self {
            Self::Single => (OUTER_CARD_R, OUTER_CARD_R),
            Self::Top => (OUTER_CARD_R, INNER_CARD_R),
            Self::Middle => (INNER_CARD_R, INNER_CARD_R),
            Self::Bottom => (INNER_CARD_R, OUTER_CARD_R),
        }
    }
}

/// Continuous interactive Material 3 Expressive sliders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliderKind {
    /// `toolbar.margin` (`0..=64` px, step `2`).
    EdgeMargin,
    /// `selection.dim_opacity` (`0..=85` %, step `1`).
    DimOpacity,
    /// `selection.stroke_width` (`0.5..=6.0` px, step `0.5`).
    StrokeWidth,
    /// `theme.corner_radius` (`0..=28` px, step `2`).
    CornerRadius,
    /// `selection.lasso_padding` (`0..=24` px, step `2`).
    LassoPadding,
    /// `selection.min_selection_px` (`2..=32` px, step `2`).
    MinSelection,
    /// `security.overlay_idle_timeout_secs` (`0..=300` s, step `15`).
    IdleTimeout,
    /// `security.max_ipc_payload_mb` (`10..=200` MB, step `10`).
    MaxIpcMb,
    /// `theme.font_size` (`11..=18` px, step `1`).
    FontSize,
    /// `clipboard.max_entries` (`10..=500`, step `10`).
    ClipMaxEntries,
    /// `clipboard.max_memory_mb` (`8..=512` MB, step `8`).
    ClipMaxMemoryMb,
    /// `clipboard.max_entry_mb` (`1..=50` MB, step `1`).
    ClipMaxEntryMb,
}

impl SliderKind {
    /// Returns the normalized `[0.0, 1.0]` fill ratio from `cfg`.
    pub fn normalized_value(self, cfg: &Config) -> f32 {
        let t = match self {
            Self::EdgeMargin => cfg.toolbar.margin as f32 / 64.0,
            Self::DimOpacity => cfg.selection.dim_opacity / 0.85,
            Self::StrokeWidth => (cfg.selection.stroke_width - 0.5) / 5.5,
            Self::CornerRadius => cfg.theme.corner_radius as f32 / 28.0,
            Self::LassoPadding => cfg.selection.lasso_padding as f32 / 24.0,
            Self::MinSelection => (cfg.selection.min_selection_px as f32 - 2.0) / 30.0,
            Self::IdleTimeout => cfg.security.overlay_idle_timeout_secs as f32 / 300.0,
            Self::MaxIpcMb => (cfg.security.max_ipc_payload_mb as f32 - 10.0) / 190.0,
            Self::FontSize => (cfg.theme.font_size.clamp(11, 18) as f32 - 11.0) / 7.0,
            Self::ClipMaxEntries => {
                (cfg.clipboard.max_entries.clamp(10, 500) as f32 - 10.0) / 490.0
            }
            Self::ClipMaxMemoryMb => {
                (cfg.clipboard.max_memory_mb.clamp(8, 512) as f32 - 8.0) / 504.0
            }
            Self::ClipMaxEntryMb => (cfg.clipboard.max_entry_mb.clamp(1, 50) as f32 - 1.0) / 49.0,
        };
        if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Maps normalized `t` (`0.0..=1.0`) back onto the snapped domain value inside `cfg`.
    pub fn apply_normalized(self, cfg: &mut Config, t: f32) {
        let tc = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        match self {
            Self::EdgeMargin => {
                let raw = (tc * 64.0 / 2.0).round() as i32 * 2;
                cfg.toolbar.margin = raw.clamp(0, 64);
            }
            Self::DimOpacity => {
                let pct = (tc * 85.0).round() as i32;
                cfg.selection.dim_opacity = (pct.clamp(0, 85) as f32) / 100.0;
            }
            Self::StrokeWidth => {
                let steps = ((0.5 + tc * 5.5) / 0.5).round() as i32;
                cfg.selection.stroke_width = (steps as f32 * 0.5).clamp(0.5, 6.0);
            }
            Self::CornerRadius => {
                let raw = (tc * 28.0 / 2.0).round() as i32 * 2;
                cfg.theme.corner_radius = raw.clamp(0, 28) as u32;
            }
            Self::LassoPadding => {
                let raw = (tc * 24.0 / 2.0).round() as i32 * 2;
                cfg.selection.lasso_padding = raw.clamp(0, 24) as u32;
            }
            Self::MinSelection => {
                let raw = 2 + (tc * 30.0 / 2.0).round() as i32 * 2;
                cfg.selection.min_selection_px = raw.clamp(2, 32) as u32;
            }
            Self::IdleTimeout => {
                let raw = (tc * 300.0 / 15.0).round() as i64 * 15;
                cfg.security.overlay_idle_timeout_secs = raw.clamp(0, 300) as u64;
            }
            Self::MaxIpcMb => {
                let raw = 10 + (tc * 190.0 / 10.0).round() as i32 * 10;
                cfg.security.max_ipc_payload_mb = raw.clamp(10, 200) as u32;
            }
            Self::FontSize => {
                let raw = 11 + (tc * 7.0).round() as i32;
                cfg.theme.font_size = raw.clamp(11, 18) as u32;
            }
            Self::ClipMaxEntries => {
                let raw = 10 + (tc * 490.0 / 10.0).round() as i32 * 10;
                cfg.clipboard.max_entries = raw.clamp(10, 500) as usize;
            }
            Self::ClipMaxMemoryMb => {
                let raw = 8 + (tc * 504.0 / 8.0).round() as i32 * 8;
                cfg.clipboard.max_memory_mb = raw.clamp(8, 512) as u32;
            }
            Self::ClipMaxEntryMb => {
                let raw = 1 + (tc * 49.0).round() as i32;
                cfg.clipboard.max_entry_mb = raw.clamp(1, 50) as u32;
            }
        }
    }

    /// Formats the current slider value for the right-aligned badge.
    pub fn format_value(self, cfg: &Config, messages: &Messages) -> String {
        match self {
            Self::EdgeMargin => format!("{} px", cfg.toolbar.margin),
            Self::DimOpacity => {
                let pct = (cfg.selection.dim_opacity.clamp(0.0, 1.0) * 100.0).round() as u8;
                format!("{pct}%")
            }
            Self::StrokeWidth => format!("{:.1} px", cfg.selection.stroke_width),
            Self::CornerRadius => format!("{} px", cfg.theme.corner_radius),
            Self::LassoPadding => format!("{} px", cfg.selection.lasso_padding),
            Self::MinSelection => format!("{} px", cfg.selection.min_selection_px),
            Self::IdleTimeout => {
                if cfg.security.overlay_idle_timeout_secs == 0 {
                    messages.settings_disabled.to_string()
                } else {
                    format!("{} s", cfg.security.overlay_idle_timeout_secs)
                }
            }
            Self::MaxIpcMb => format!("{} MB", cfg.security.max_ipc_payload_mb),
            Self::FontSize => format!("{} px", cfg.theme.font_size.clamp(11, 18)),
            Self::ClipMaxEntries => format!("{}", cfg.clipboard.max_entries.clamp(10, 500)),
            Self::ClipMaxMemoryMb => format!("{} MB", cfg.clipboard.max_memory_mb.clamp(8, 512)),
            Self::ClipMaxEntryMb => format!("{} MB", cfg.clipboard.max_entry_mb.clamp(1, 50)),
        }
    }
}

/// Visual theme wrapper carrying the complete 19-role Material 3 palette.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolbarTheme {
    /// Full Material You palette (built-in presets, Termonet, or custom seed).
    pub palette: MaterialPalette,
    /// Corner radius in logical pixels.
    pub corner_radius: f32,
}

impl ToolbarTheme {
    /// Constructs a `ToolbarTheme` from a resolved Material 3 palette and corner radius.
    pub fn from_palette(palette: MaterialPalette, corner_radius: u32) -> Self {
        Self {
            palette,
            corner_radius: corner_radius as f32,
        }
    }
}

impl Default for ToolbarTheme {
    fn default() -> Self {
        Self::from_palette(MaterialPalette::material_blue(), 16)
    }
}

/// Logical rectangle helper for layout and pointer hit-testing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiRect {
    /// Left X coordinate in logical pixels.
    pub x: f32,
    /// Top Y coordinate in logical pixels.
    pub y: f32,
    /// Width in logical pixels.
    pub w: f32,
    /// Height in logical pixels.
    pub h: f32,
}

impl UiRect {
    /// Returns whether logical point `(px, py)` falls within this rectangle.
    pub fn contains(self, px: f64, py: f64) -> bool {
        let fx = px as f32;
        let fy = py as f32;
        fx >= self.x && fx <= self.x + self.w && fy >= self.y && fy <= self.y + self.h
    }
}

/// Button categories rendered inside the floating toolbar and companion pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarButtonKind {
    /// Switches active selection mode.
    Mode(CaptureMode),
    /// Switches target post-capture action.
    Action(CaptureAction),
    /// Toggles the inline settings sheet.
    Settings,
    /// Cancels and closes the overlay.
    Close,
}

/// Positioned toolbar button descriptor.
#[derive(Debug, Clone)]
pub struct ToolbarButton {
    /// Functional identity of the button.
    pub kind: ToolbarButtonKind,
    /// Logical hit-test and render rectangle.
    pub rect: UiRect,
    /// Localized hover tooltip text.
    pub tooltip: &'static str,
    /// Localized compact label (drawn only when `show_labels = true`).
    pub short_label: &'static str,
}

/// Interactive actions dispatched from controls inside the 4-tab settings sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsAction {
    /// Switches the active tab.
    SelectTab(SettingsTab),
    // Toolbar tab
    /// Shows or hides a capture mode in the capsule (always keeping at least 1).
    ToggleMode(CaptureMode),
    /// Shows or hides a quick action in the capsule (always keeping at least 1).
    ToggleAction(CaptureAction),
    /// Cycles startup default capture mode.
    CycleDefaultMode,
    /// Cycles startup default post-capture action.
    CycleDefaultAction,
    /// Cycles capsule position preset.
    CyclePosition,
    /// Toggles whether capsule is visible on normal launch.
    ToggleShowToolbar,
    /// Toggles text labels next to capsule icons.
    ToggleShowLabels,
    /// Cycles mouse-wheel role (`Modes -> Actions -> Off`).
    CycleWheelMode,
    /// Cycles interface language (`Auto -> En -> Ru`).
    CycleLanguage,
    // Sliders
    /// Interactively drags or clicks an M3 Expressive slider.
    DragSlider(SliderKind),
    /// Sets screen dim opacity directly to a preset percentage (`25`, `42`, `65`).
    SetDimOpacity(u8),
    // Theme tab
    /// Selects one of the 9 Material You / Termonet / Custom palette presets.
    SelectThemePreset(ThemePreset),
    /// Selects the Material 3 Expressive spring motion profile.
    SetMotionScheme(MotionScheme),
    /// Reloads the Termonet `colors.toml` file from disk.
    ReloadTermonet,
    /// Resets `theme.colors_file` back to `~/.config/wayloop/colors.toml`.
    ResetColorsFile,
    /// Cycles through curated system font family presets.
    CycleFontPreset,
    /// Focuses an inline keyboard-editable text field.
    FocusField(EditableField),
    // System tab
    /// Applies one of `SAVE_DIR_PRESETS` by index.
    SetSaveDirPreset(u8),
    /// Applies one of `FILENAME_PRESETS` by index.
    SetFilenamePreset(u8),
    /// Toggles live compositor global shortcuts inhibition.
    ToggleInhibitShortcuts,
    /// Cycles visual search engine (`google` -> `google-lens-v3` -> `bing`).
    CycleSearchEngine,
    /// Toggles strict offline-only mode.
    ToggleOfflineOnly,
    /// Toggles desktop notification on save.
    ToggleNotifySave,
    /// Toggles desktop notification on copy.
    ToggleNotifyCopy,
    /// Toggles desktop notification on error.
    ToggleNotifyError,
    // Clipboard tab
    /// Toggles background clipboard history collection.
    ToggleClipEnabled,
    /// Toggles optional disk persistence for clipboard history.
    ToggleClipPersist,
    /// Toggles password manager MIME filtering.
    ToggleClipIgnorePasswords,
    // Footer
    /// Restores all config options to built-in defaults in live preview.
    ResetDefaults,
    /// Persists live configuration atomically to `config.toml` (`0600`).
    SaveConfig,
}

/// Visual rendering style for a settings sheet element.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ControlVisual {
    /// Segmented tab strip button (active pill drawn via gliding spring).
    Tab,
    /// Icon chip representing a capture mode.
    ModeChip(CaptureMode),
    /// Icon chip representing a capture action.
    ActionChip(CaptureAction),
    /// Small quick-preset pill button.
    PresetChip,
    /// Material You palette swatch chip (3-tone circle + short name).
    SwatchChip(ThemePreset),
    /// Motion scheme chip (`Expressive` / `Standard` / `Off`).
    MotionChip,
    /// Android 16 grouped row with label and spring-animated M3E switch (`✓`).
    SwitchRow {
        /// Switch animation slot inside `UiMotionState`.
        id: SwitchId,
        /// Corner rounding role inside its card group.
        card: CardGroupShape,
    },
    /// Android 16 grouped row with label and tonal cycle badge.
    CycleRow {
        /// Corner rounding role inside its card group.
        card: CardGroupShape,
    },
    /// Interactive M3 Expressive slider with thick track and morphing pill handle.
    Slider {
        /// Backing config field controlled by this slider.
        kind: SliderKind,
        /// Current normalized fill ratio `[0.0, 1.0]`.
        ratio: f32,
        /// Corner rounding role inside its card group.
        card: CardGroupShape,
    },
    /// Outlined editable text box showing value or live `edit_buffer` + caret.
    TextInput(EditableField),
    /// Compact tonal secondary button (Reload / Default / Reset).
    TonalButton,
    /// Primary filled Material 3 button (`Save`).
    PrimaryButton,
}

/// Positioned interactive control inside the settings sheet.
#[derive(Debug, Clone)]
pub struct SettingsControl {
    /// Action dispatched on click/drag.
    pub action: SettingsAction,
    /// Logical hit-test and render rectangle.
    pub rect: UiRect,
    /// Logical track rectangle for slider dragging.
    pub slider_track: Option<UiRect>,
    /// Visual style variant.
    pub visual: ControlVisual,
    /// Localized label or short caption.
    pub label: &'static str,
    /// Current formatted value text (for badges / inputs / chips).
    pub value_text: String,
    /// Whether the control is currently active/on/selected.
    pub active: bool,
    /// Whether this text field currently has keyboard focus.
    pub focused: bool,
}

/// Non-interactive text label, section heading, or status badge positioned in the sheet.
#[derive(Debug, Clone)]
pub struct SettingsDecoration {
    /// Left X anchor in logical pixels.
    pub x: f32,
    /// Top Y anchor in logical pixels.
    pub y: f32,
    /// Text string to draw.
    pub text: String,
    /// Font size in logical pixels.
    pub font_px: f32,
    /// Styling role.
    pub kind: DecorationKind,
}

/// Styling role for non-interactive sheet labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecorationKind {
    /// Primary-colored section heading.
    SectionHeading,
    /// Positive tertiary status badge (Termonet loaded).
    StatusOk,
    /// Warning/error status badge (Termonet missing).
    StatusWarn,
    /// Subtle footer hint while editing text.
    EditHint,
}

/// Complete logical layout for the floating toolbar, companion FAB pill, and settings sheet.
#[derive(Debug, Clone)]
pub struct ToolbarLayout {
    /// Main floating toolbar pill containing modes and actions.
    pub capsule_rect: UiRect,
    /// Detached companion pill containing `⚙` and `✕`.
    pub companion_rect: UiRect,
    /// Combined bounding X/Y/W/H spanning both pills (useful for tooltip/sheet anchoring).
    pub combined_rect: UiRect,
    /// Logical dimensions `(width, height)` of the host output.
    pub screen_logical: (u32, u32),
    /// Whether the toolbar sits near the bottom half of the screen.
    pub is_bottom_anchored: bool,
    /// Ordered toolbar buttons across both pills.
    pub buttons: Vec<ToolbarButton>,
    /// Logical X position for the subtle divider between modes and actions.
    pub separators_x: Vec<f32>,
    /// Base logical font size (`11..=18` px) captured for consistent draw scaling.
    pub base_font_px: f32,
    /// Optional settings sheet outer rectangle.
    pub settings_panel_rect: Option<UiRect>,
    /// Background shapes drawn before interactive controls (segmented tab strip well).
    pub settings_backdrops: Vec<(UiRect, f32)>,
    /// Non-interactive labels, headings, and status badges.
    pub settings_decorations: Vec<SettingsDecoration>,
    /// Clickable/draggable controls inside the settings sheet.
    pub settings_controls: Vec<SettingsControl>,
}

impl ToolbarLayout {
    /// Hit-tests buttons in both the main toolbar and companion pill.
    pub fn hit_test_capsule(&self, lx: f64, ly: f64) -> Option<ToolbarButtonKind> {
        self.buttons
            .iter()
            .find(|b| b.rect.contains(lx, ly))
            .map(|b| b.kind)
    }

    /// Hit-tests interactive M3E sliders and returns `(SliderKind, track_rect)` for dragging.
    pub fn hit_test_slider(&self, lx: f64, ly: f64) -> Option<(SliderKind, UiRect)> {
        self.settings_controls.iter().find_map(|c| match c.visual {
            ControlVisual::Slider { kind, .. } => {
                let track = c.slider_track?;
                let hit_zone = UiRect {
                    x: c.rect.x,
                    y: track.y - 8.0,
                    w: c.rect.w,
                    h: track.h + 16.0,
                };
                hit_zone.contains(lx, ly).then_some((kind, track))
            }
            _ => None,
        })
    }

    /// Hit-tests settings sheet controls at logical pointer coordinates `(lx, ly)`.
    pub fn hit_test_settings(&self, lx: f64, ly: f64) -> Option<SettingsAction> {
        self.settings_controls
            .iter()
            .find(|c| c.rect.contains(lx, ly))
            .map(|c| c.action)
    }

    /// Returns whether `(lx, ly)` lies over the main pill, companion pill, or open settings sheet.
    pub fn contains_point(&self, lx: f64, ly: f64) -> bool {
        self.capsule_rect.contains(lx, ly)
            || self.companion_rect.contains(lx, ly)
            || self.settings_panel_rect.is_some_and(|r| r.contains(lx, ly))
    }

    /// Finds the button descriptor matching `kind`.
    pub fn find_button(&self, kind: ToolbarButtonKind) -> Option<&ToolbarButton> {
        self.buttons.iter().find(|b| b.kind == kind)
    }

    /// Finds the active segmented tab button rectangle `(x, w)`.
    pub fn active_tab_span(&self) -> Option<(f32, f32)> {
        self.settings_controls
            .iter()
            .find(|c| c.visual == ControlVisual::Tab && c.active)
            .map(|c| (c.rect.x, c.rect.w))
    }

    /// Logical pixel distance needed to slide the toolbar completely beyond its anchored screen edge.
    pub fn offscreen_slide_distance(&self) -> f32 {
        const OFFSCREEN_PADDING: f32 = 16.0;
        if self.is_bottom_anchored {
            let screen_h = self.screen_logical.1.max(1) as f32;
            (screen_h - self.combined_rect.y).max(0.0) + OFFSCREEN_PADDING
        } else {
            self.combined_rect.y.max(0.0) + self.combined_rect.h + OFFSCREEN_PADDING
        }
    }

    /// Computes the vertical pixel offset (`dy`) for a given `capsule_enter` spring value.
    ///
    /// Positive overshoot (`enter > 1.0`) is capped at 6 logical pixels so `Exact` positions
    /// far from the screen edge never bounce excessively.
    pub fn capsule_slide_offset_px(&self, enter: f32, scale: f32) -> f32 {
        let slide_dir = if self.is_bottom_anchored { 1.0 } else { -1.0 };
        let dist = self.offscreen_slide_distance();
        let logical_dy = if enter <= 1.0 {
            (1.0 - enter.max(0.0)) * dist * slide_dir
        } else {
            let overshoot = ((enter - 1.0) * dist).min(6.0);
            -overshoot * slide_dir
        };
        logical_dy * scale
    }

    /// Logical bounding box covering floating toolbar, companion pill, settings sheet,
    /// and the full slide corridor to the anchored screen edge (for fast partial SHM blits).
    pub fn hud_bounds(&self) -> UiRect {
        let mut x0 = self.combined_rect.x - 84.0;
        let mut y0 = self.combined_rect.y - 58.0;
        let mut x1 = self.combined_rect.x + self.combined_rect.w + 84.0;
        let mut y1 = self.combined_rect.y + self.combined_rect.h + 58.0;
        if self.is_bottom_anchored {
            y1 = y1.max(self.screen_logical.1.max(1) as f32);
        } else {
            y0 = 0.0;
        }
        if let Some(p) = self.settings_panel_rect {
            x0 = x0.min(p.x - 20.0);
            y0 = y0.min(p.y - 24.0);
            x1 = x1.max(p.x + p.w + 20.0);
            y1 = y1.max(p.y + p.h + 28.0);
        }
        UiRect {
            x: x0,
            y: y0,
            w: (x1 - x0).max(1.0),
            h: (y1 - y0).max(1.0),
        }
    }
}

/// Live settings snapshot used to lay out the 4-tab `⚙` settings sheet.
#[derive(Debug, Clone, Copy)]
pub struct SettingsSnapshot<'a> {
    /// Full editable configuration state.
    pub config: &'a Config,
    /// Currently selected settings tab.
    pub active_tab: SettingsTab,
    /// True if Termonet `colors.toml` was successfully parsed from disk.
    pub termonet_loaded: bool,
    /// Currently focused inline text input, if any.
    pub focused_field: Option<EditableField>,
    /// Live keyboard text buffer for the focused field.
    pub edit_buffer: &'a str,
    /// Brief confirmation flash after saving to `config.toml`.
    pub saved_flash: bool,
}

/// Returns the localized tooltip/label for a capture mode.
pub fn mode_label(mode: CaptureMode, messages: &Messages) -> &'static str {
    match mode {
        CaptureMode::Smart => messages.mode_smart,
        CaptureMode::Rect => messages.mode_rect,
        CaptureMode::Lasso => messages.mode_lasso,
        CaptureMode::Cutout => messages.mode_cutout,
        CaptureMode::Ellipse => messages.mode_ellipse,
        CaptureMode::Rounded => messages.mode_rounded,
        CaptureMode::Full => messages.mode_full,
    }
}

/// Returns the localized tooltip/label for a capture action.
pub fn action_label(action: CaptureAction, messages: &Messages) -> &'static str {
    match action {
        CaptureAction::Copy => messages.action_copy,
        CaptureAction::Save => messages.action_save,
        CaptureAction::Both => messages.action_both,
        CaptureAction::Lens => messages.action_lens,
        CaptureAction::Ai => messages.action_ai,
    }
}

/// Returns the localized label for a configured visual search engine.
pub fn search_engine_label(engine: VisualSearchEngine, messages: &Messages) -> &'static str {
    match engine {
        VisualSearchEngine::Google => messages.engine_google,
        VisualSearchEngine::GoogleLensV3 => messages.engine_google_lens_v3,
        VisualSearchEngine::Bing => messages.engine_bing,
    }
}

/// Returns the localized tooltip/label for a capture action, adapting `Lens` to the active engine.
pub fn action_label_for_engine(
    action: CaptureAction,
    engine: VisualSearchEngine,
    messages: &Messages,
) -> &'static str {
    match (action, engine) {
        (CaptureAction::Lens, VisualSearchEngine::Bing) => messages.action_bing,
        _ => action_label(action, messages),
    }
}

/// Ensures `engine.host()` is present in `allowed_domains` without adding duplicates.
pub fn ensure_engine_host_allowed(allowed_domains: &mut Vec<String>, engine: VisualSearchEngine) {
    let required = engine.host();
    let exists = allowed_domains.iter().any(|entry| {
        entry
            .trim()
            .trim_end_matches('.')
            .eq_ignore_ascii_case(required)
    });
    if !exists {
        allowed_domains.push(required.to_string());
    }
}

/// Returns the localized label for a toolbar position preset.
pub fn position_label(pos: &ToolbarPosition, messages: &Messages) -> &'static str {
    match pos {
        ToolbarPosition::Preset(ToolbarPreset::TopCenter) => messages.pos_top_center,
        ToolbarPosition::Preset(ToolbarPreset::BottomCenter) => messages.pos_bottom_center,
        ToolbarPosition::Preset(ToolbarPreset::TopLeft) => messages.pos_top_left,
        ToolbarPosition::Preset(ToolbarPreset::TopRight) => messages.pos_top_right,
        ToolbarPosition::Preset(ToolbarPreset::BottomLeft) => messages.pos_bottom_left,
        ToolbarPosition::Preset(ToolbarPreset::BottomRight) => messages.pos_bottom_right,
        ToolbarPosition::Exact { .. } => messages.pos_custom,
    }
}

/// Returns the short localized label for language preference.
pub fn language_label(lang: LanguagePreference, messages: &Messages) -> &'static str {
    match lang {
        LanguagePreference::Auto => messages.lang_auto,
        LanguagePreference::En => "EN",
        LanguagePreference::Ru => "RU",
    }
}

/// Returns the compact localized label for a mouse-wheel role.
pub fn wheel_mode_label(mode: WheelMode, messages: &Messages) -> &'static str {
    match mode {
        WheelMode::Modes => messages.wheel_modes,
        WheelMode::Actions => messages.wheel_actions,
        WheelMode::Off => messages.settings_disabled,
    }
}

/// Capsule group targeted by a wheel scroll or middle-click step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelTarget {
    /// Selection modes group.
    Mode,
    /// Post-capture actions group.
    Action,
}

/// Resolves which capsule group should cycle for `wheel_mode` and `secondary` modifier (RMB / middle-click / Shift).
pub const fn resolve_wheel_target(wheel_mode: WheelMode, secondary: bool) -> Option<WheelTarget> {
    match (wheel_mode, secondary) {
        (WheelMode::Off, _) => None,
        (WheelMode::Modes, false) | (WheelMode::Actions, true) => Some(WheelTarget::Mode),
        (WheelMode::Actions, false) | (WheelMode::Modes, true) => Some(WheelTarget::Action),
    }
}

/// Returns the compact localized label for a motion profile.
pub fn motion_label(scheme: MotionScheme, messages: &Messages) -> &'static str {
    match scheme {
        MotionScheme::Expressive => messages.motion_expressive,
        MotionScheme::Standard => messages.motion_standard,
        MotionScheme::Off => messages.settings_disabled,
    }
}

/// Computes the detached floating toolbar, companion FAB pill, and optional 4-tab sheet layout.
pub fn compute_toolbar_layout(
    toolbar: &ToolbarConfig,
    screen_logical: (u32, u32),
    messages: &Messages,
    settings_open: bool,
    settings: SettingsSnapshot<'_>,
    text_renderer: &TextRenderer,
) -> ToolbarLayout {
    let modes = if toolbar.modes.is_empty() {
        vec![CaptureMode::Smart, CaptureMode::Rect, CaptureMode::Lasso]
    } else {
        toolbar.modes.clone()
    };
    let actions = if toolbar.actions.is_empty() {
        vec![
            CaptureAction::Copy,
            CaptureAction::Save,
            CaptureAction::Both,
        ]
    } else {
        toolbar.actions.clone()
    };

    let (base_font_px, ui_scale) = font_metrics_scale(settings.config.theme.font_size);
    let settings_width = (BASE_SETTINGS_WIDTH * ui_scale).round();
    let row_h = (BASE_ROW_H * ui_scale).round();
    let slider_row_h = (BASE_SLIDER_ROW_H * ui_scale).round();

    let button_width = |label: &'static str| -> f32 {
        if toolbar.show_labels && !label.is_empty() {
            let (tw, _) = text_renderer.measure_text(label, base_font_px);
            (ICON_BTN_WIDTH + tw + 12.0).max(ICON_BTN_WIDTH)
        } else {
            ICON_BTN_WIDTH
        }
    };

    let mut main_w = CAPSULE_PAD * 2.0;
    let mut main_items: Vec<(ToolbarButtonKind, &'static str, &'static str, f32)> = Vec::new();
    for (idx, mode) in modes.iter().enumerate() {
        if idx > 0 {
            main_w += BTN_GAP;
        }
        let lbl = mode_label(*mode, messages);
        let w = button_width(lbl);
        main_w += w;
        main_items.push((ToolbarButtonKind::Mode(*mode), lbl, lbl, w));
    }

    main_w += SEP_SPACE;

    for (idx, action) in actions.iter().enumerate() {
        if idx > 0 {
            main_w += BTN_GAP;
        }
        let lbl = action_label_for_engine(
            *action,
            settings.config.providers.google_lens.engine,
            messages,
        );
        let w = button_width(lbl);
        main_w += w;
        main_items.push((ToolbarButtonKind::Action(*action), lbl, lbl, w));
    }

    let companion_w = CAPSULE_PAD * 2.0 + ICON_BTN_WIDTH * 2.0 + BTN_GAP;
    let combined_w = main_w + COMPANION_GAP + companion_w;

    let screen_dims = Dimensions {
        width: screen_logical.0.max(1),
        height: screen_logical.1.max(1),
    };
    let bar_dims = Dimensions {
        width: combined_w.ceil().max(1.0) as u32,
        height: CAPSULE_HEIGHT.ceil().max(1.0) as u32,
    };
    let (cap_x_i, cap_y_i) =
        compute_toolbar_position(&toolbar.position, toolbar.margin, bar_dims, screen_dims);
    let cap_x = cap_x_i as f32;
    let cap_y = cap_y_i as f32;

    let capsule_rect = UiRect {
        x: cap_x,
        y: cap_y,
        w: main_w,
        h: CAPSULE_HEIGHT,
    };
    let companion_rect = UiRect {
        x: cap_x + main_w + COMPANION_GAP,
        y: cap_y,
        w: companion_w,
        h: CAPSULE_HEIGHT,
    };
    let combined_rect = UiRect {
        x: cap_x,
        y: cap_y,
        w: combined_w,
        h: CAPSULE_HEIGHT,
    };
    let is_bottom_anchored = cap_y + CAPSULE_HEIGHT * 0.5 > screen_logical.1 as f32 * 0.5;

    let mut buttons = Vec::with_capacity(main_items.len() + 2);
    let mut separators_x = Vec::with_capacity(1);
    let mut cursor_x = cap_x + CAPSULE_PAD;
    let btn_y = cap_y + CAPSULE_PAD;
    let mut in_actions = false;

    for (kind, tooltip, short_label, w) in main_items {
        let is_action = matches!(kind, ToolbarButtonKind::Action(_));
        if is_action && !in_actions {
            separators_x.push(cursor_x + SEP_SPACE * 0.5);
            cursor_x += SEP_SPACE;
            in_actions = true;
        } else if !buttons.is_empty() {
            cursor_x += BTN_GAP;
        }
        buttons.push(ToolbarButton {
            kind,
            rect: UiRect {
                x: cursor_x,
                y: btn_y,
                w,
                h: BTN_HEIGHT,
            },
            tooltip,
            short_label,
        });
        cursor_x += w;
    }

    // Companion FAB pill buttons: Settings & Close.
    let comp_x = companion_rect.x + CAPSULE_PAD;
    buttons.push(ToolbarButton {
        kind: ToolbarButtonKind::Settings,
        rect: UiRect {
            x: comp_x,
            y: btn_y,
            w: ICON_BTN_WIDTH,
            h: BTN_HEIGHT,
        },
        tooltip: messages.tooltip_settings,
        short_label: "",
    });
    buttons.push(ToolbarButton {
        kind: ToolbarButtonKind::Close,
        rect: UiRect {
            x: comp_x + ICON_BTN_WIDTH + BTN_GAP,
            y: btn_y,
            w: ICON_BTN_WIDTH,
            h: BTN_HEIGHT,
        },
        tooltip: messages.tooltip_close,
        short_label: "",
    });

    let mut settings_panel_rect = None;
    let mut settings_backdrops = Vec::new();
    let mut settings_decorations = Vec::new();
    let mut settings_controls = Vec::new();

    if settings_open {
        let max_x = (screen_logical.0 as f32 - settings_width - 8.0).max(8.0);
        let px = (combined_rect.x + combined_rect.w - settings_width).clamp(8.0, max_x);
        let inner_x = px + SETTINGS_PAD;
        let inner_w = settings_width - SETTINGS_PAD * 2.0;

        // Build in panel-local Y coordinates first so exact panel_h has zero overlap.
        let mut cy = SETTINGS_PAD;

        let tab_bar_h = (32.0 * ui_scale).round();
        settings_backdrops.push((
            UiRect {
                x: inner_x,
                y: cy,
                w: inner_w,
                h: tab_bar_h,
            },
            tab_bar_h * 0.5,
        ));
        let tab_w = (inner_w - 6.0) / SettingsTab::ALL.len() as f32;
        for (idx, tab) in SettingsTab::ALL.iter().enumerate() {
            settings_controls.push(SettingsControl {
                action: SettingsAction::SelectTab(*tab),
                rect: UiRect {
                    x: inner_x + 3.0 + idx as f32 * tab_w,
                    y: cy + 3.0,
                    w: tab_w,
                    h: tab_bar_h - 6.0,
                },
                slider_track: None,
                visual: ControlVisual::Tab,
                label: tab.label(messages),
                value_text: String::new(),
                active: settings.active_tab == *tab,
                focused: false,
            });
        }
        cy += tab_bar_h + 10.0;

        let mut builder = TabBuilder {
            inner_x,
            inner_w,
            cy,
            base_font_px,
            row_h,
            slider_row_h,
            messages,
            settings,
            decorations: &mut settings_decorations,
            controls: &mut settings_controls,
        };
        match settings.active_tab {
            SettingsTab::Toolbar => builder.build_toolbar_tab(),
            SettingsTab::Selection => builder.build_selection_tab(),
            SettingsTab::Theme => builder.build_theme_tab(),
            SettingsTab::Clipboard => builder.build_clipboard_tab(),
            SettingsTab::System => builder.build_system_tab(),
        }

        let mut cy = builder.cy;
        if settings.focused_field.is_some() {
            settings_decorations.push(SettingsDecoration {
                x: inner_x + 2.0,
                y: cy + 2.0,
                text: messages.settings_edit_hint.to_string(),
                font_px: (base_font_px - 2.0).max(10.5),
                kind: DecorationKind::EditHint,
            });
            cy += 17.0;
        } else {
            cy += 6.0;
        }

        let footer_y = cy;
        let footer_h = (34.0 * ui_scale).round();
        let reset_w = (112.0 * ui_scale).round();
        let save_w = inner_w - reset_w - 8.0;
        settings_controls.push(SettingsControl {
            action: SettingsAction::ResetDefaults,
            rect: UiRect {
                x: inner_x,
                y: footer_y,
                w: reset_w,
                h: footer_h,
            },
            slider_track: None,
            visual: ControlVisual::TonalButton,
            label: messages.settings_reset,
            value_text: String::new(),
            active: false,
            focused: false,
        });
        settings_controls.push(SettingsControl {
            action: SettingsAction::SaveConfig,
            rect: UiRect {
                x: inner_x + reset_w + 8.0,
                y: footer_y,
                w: save_w,
                h: footer_h,
            },
            slider_track: None,
            visual: ControlVisual::PrimaryButton,
            label: if settings.saved_flash {
                messages.settings_saved
            } else {
                messages.settings_save
            },
            value_text: String::new(),
            active: settings.saved_flash,
            focused: false,
        });

        let panel_h = footer_y + footer_h + SETTINGS_PAD;
        let below_y = combined_rect.y + combined_rect.h + SETTINGS_GAP;
        let max_y = (screen_logical.1 as f32 - panel_h - 8.0).max(8.0);
        let py = if below_y + panel_h + 8.0 <= screen_logical.1 as f32 {
            below_y
        } else {
            (combined_rect.y - SETTINGS_GAP - panel_h).clamp(8.0, max_y)
        };

        for (rect, _) in &mut settings_backdrops {
            rect.y += py;
        }
        for deco in &mut settings_decorations {
            deco.y += py;
        }
        for ctrl in &mut settings_controls {
            ctrl.rect.y += py;
            if let Some(ref mut tr) = ctrl.slider_track {
                tr.y += py;
            }
        }

        settings_panel_rect = Some(UiRect {
            x: px,
            y: py,
            w: settings_width,
            h: panel_h,
        });
    }

    ToolbarLayout {
        capsule_rect,
        companion_rect,
        combined_rect,
        screen_logical: (screen_logical.0.max(1), screen_logical.1.max(1)),
        is_bottom_anchored,
        buttons,
        separators_x,
        base_font_px,
        settings_panel_rect,
        settings_backdrops,
        settings_decorations,
        settings_controls,
    }
}

struct TabBuilder<'a, 'b> {
    inner_x: f32,
    inner_w: f32,
    cy: f32,
    base_font_px: f32,
    row_h: f32,
    slider_row_h: f32,
    messages: &'a Messages,
    settings: SettingsSnapshot<'a>,
    decorations: &'b mut Vec<SettingsDecoration>,
    controls: &'b mut Vec<SettingsControl>,
}

impl TabBuilder<'_, '_> {
    fn heading(&mut self, text: &str) {
        self.decorations.push(SettingsDecoration {
            x: self.inner_x + 4.0,
            y: self.cy,
            text: text.to_string(),
            font_px: (self.base_font_px - 1.5).max(10.5),
            kind: DecorationKind::SectionHeading,
        });
        self.cy += (self.base_font_px + 3.5).max(15.5);
    }

    fn cycle_row(
        &mut self,
        label: &'static str,
        value_text: String,
        action: SettingsAction,
        card: CardGroupShape,
    ) {
        self.controls.push(SettingsControl {
            action,
            rect: UiRect {
                x: self.inner_x,
                y: self.cy,
                w: self.inner_w,
                h: self.row_h,
            },
            slider_track: None,
            visual: ControlVisual::CycleRow { card },
            label,
            value_text,
            active: true,
            focused: false,
        });
        self.cy += self.row_h
            + if matches!(card, CardGroupShape::Bottom | CardGroupShape::Single) {
                GROUP_GAP
            } else {
                CARD_GAP
            };
    }

    fn switch_row(
        &mut self,
        label: &'static str,
        id: SwitchId,
        active: bool,
        action: SettingsAction,
        card: CardGroupShape,
    ) {
        self.controls.push(SettingsControl {
            action,
            rect: UiRect {
                x: self.inner_x,
                y: self.cy,
                w: self.inner_w,
                h: self.row_h,
            },
            slider_track: None,
            visual: ControlVisual::SwitchRow { id, card },
            label,
            value_text: String::new(),
            active,
            focused: false,
        });
        self.cy += self.row_h
            + if matches!(card, CardGroupShape::Bottom | CardGroupShape::Single) {
                GROUP_GAP
            } else {
                CARD_GAP
            };
    }

    fn slider_row(&mut self, label: &'static str, kind: SliderKind, card: CardGroupShape) {
        let cfg = self.settings.config;
        let ratio = kind.normalized_value(cfg);
        let value_text = kind.format_value(cfg, self.messages);
        let track = UiRect {
            x: self.inner_x + 12.0,
            y: self.cy + self.slider_row_h - 17.0,
            w: self.inner_w - 24.0,
            h: 11.0,
        };
        self.controls.push(SettingsControl {
            action: SettingsAction::DragSlider(kind),
            rect: UiRect {
                x: self.inner_x,
                y: self.cy,
                w: self.inner_w,
                h: self.slider_row_h,
            },
            slider_track: Some(track),
            visual: ControlVisual::Slider { kind, ratio, card },
            label,
            value_text,
            active: false,
            focused: false,
        });
        self.cy += self.slider_row_h
            + if matches!(card, CardGroupShape::Bottom | CardGroupShape::Single) {
                GROUP_GAP
            } else {
                CARD_GAP
            };
    }

    fn text_field(&mut self, field: EditableField, label: &str, stored_value: &str) {
        self.heading(label);
        let focused = self.settings.focused_field == Some(field);
        let value = if focused {
            self.settings.edit_buffer.to_string()
        } else {
            stored_value.to_string()
        };
        let field_h = (self.base_font_px + 15.0).max(27.0);
        self.controls.push(SettingsControl {
            action: SettingsAction::FocusField(field),
            rect: UiRect {
                x: self.inner_x,
                y: self.cy,
                w: self.inner_w,
                h: field_h,
            },
            slider_track: None,
            visual: ControlVisual::TextInput(field),
            label: "",
            value_text: value,
            active: false,
            focused,
        });
        self.cy += field_h + 6.0;
    }

    fn build_toolbar_tab(&mut self) {
        let cfg = self.settings.config;
        let msgs = self.messages;

        self.heading(msgs.settings_title_modes);
        let chip_gap = 5.0;
        let mode_chip_w = (self.inner_w - chip_gap * 6.0) / 7.0;
        for (idx, mode) in ALL_CAPTURE_MODES.iter().enumerate() {
            self.controls.push(SettingsControl {
                action: SettingsAction::ToggleMode(*mode),
                rect: UiRect {
                    x: self.inner_x + idx as f32 * (mode_chip_w + chip_gap),
                    y: self.cy,
                    w: mode_chip_w,
                    h: 30.0,
                },
                slider_track: None,
                visual: ControlVisual::ModeChip(*mode),
                label: "",
                value_text: String::new(),
                active: cfg.toolbar.modes.contains(mode),
                focused: false,
            });
        }
        self.cy += 36.0;

        self.heading(msgs.settings_actions);
        let act_count = ALL_CAPTURE_ACTIONS.len() as f32;
        let act_chip_w = (self.inner_w - chip_gap * (act_count - 1.0)) / act_count;
        for (idx, action) in ALL_CAPTURE_ACTIONS.iter().enumerate() {
            self.controls.push(SettingsControl {
                action: SettingsAction::ToggleAction(*action),
                rect: UiRect {
                    x: self.inner_x + idx as f32 * (act_chip_w + chip_gap),
                    y: self.cy,
                    w: act_chip_w,
                    h: 28.0,
                },
                slider_track: None,
                visual: ControlVisual::ActionChip(*action),
                label: "",
                value_text: String::new(),
                active: cfg.toolbar.actions.contains(action),
                focused: false,
            });
        }
        self.cy += 35.0;

        // Group 1: Startup & placement
        self.cycle_row(
            msgs.settings_default_mode,
            mode_label(cfg.general.default_mode, msgs).to_string(),
            SettingsAction::CycleDefaultMode,
            CardGroupShape::Top,
        );
        self.cycle_row(
            msgs.settings_default_action,
            action_label_for_engine(
                cfg.general.default_action,
                cfg.providers.google_lens.engine,
                msgs,
            )
            .to_string(),
            SettingsAction::CycleDefaultAction,
            CardGroupShape::Middle,
        );
        self.cycle_row(
            msgs.settings_position,
            position_label(&cfg.toolbar.position, msgs).to_string(),
            SettingsAction::CyclePosition,
            CardGroupShape::Middle,
        );
        self.slider_row(
            msgs.settings_margin,
            SliderKind::EdgeMargin,
            CardGroupShape::Bottom,
        );

        // Group 2: Switches + language
        self.switch_row(
            msgs.settings_show_toolbar,
            SwitchId::ShowToolbar,
            cfg.general.show_toolbar,
            SettingsAction::ToggleShowToolbar,
            CardGroupShape::Top,
        );
        self.switch_row(
            msgs.settings_labels,
            SwitchId::ShowLabels,
            cfg.toolbar.show_labels,
            SettingsAction::ToggleShowLabels,
            CardGroupShape::Middle,
        );
        self.cycle_row(
            msgs.settings_scroll,
            wheel_mode_label(cfg.general.wheel_mode, msgs).to_string(),
            SettingsAction::CycleWheelMode,
            CardGroupShape::Middle,
        );
        self.cycle_row(
            msgs.settings_language,
            language_label(cfg.general.language, msgs).to_string(),
            SettingsAction::CycleLanguage,
            CardGroupShape::Bottom,
        );
    }

    fn build_selection_tab(&mut self) {
        let cfg = self.settings.config;
        let msgs = self.messages;
        let dim_pct = (cfg.selection.dim_opacity.clamp(0.0, 1.0) * 100.0).round() as u8;

        self.heading(msgs.settings_dim);
        let presets = [25u8, 42, 65];
        let p_gap = 6.0;
        let p_w = (self.inner_w - p_gap * 2.0) / 3.0;
        for (idx, pct) in presets.iter().enumerate() {
            self.controls.push(SettingsControl {
                action: SettingsAction::SetDimOpacity(*pct),
                rect: UiRect {
                    x: self.inner_x + idx as f32 * (p_w + p_gap),
                    y: self.cy,
                    w: p_w,
                    h: 26.0,
                },
                slider_track: None,
                visual: ControlVisual::PresetChip,
                label: "",
                value_text: format!("{pct}%"),
                active: (dim_pct as i32 - *pct as i32).abs() <= 2,
                focused: false,
            });
        }
        self.cy += 34.0;

        self.slider_row(
            msgs.settings_dim,
            SliderKind::DimOpacity,
            CardGroupShape::Top,
        );
        self.slider_row(
            msgs.settings_stroke_width,
            SliderKind::StrokeWidth,
            CardGroupShape::Middle,
        );
        self.slider_row(
            msgs.settings_corner_radius,
            SliderKind::CornerRadius,
            CardGroupShape::Middle,
        );
        self.slider_row(
            msgs.settings_lasso_padding,
            SliderKind::LassoPadding,
            CardGroupShape::Middle,
        );
        self.slider_row(
            msgs.settings_min_selection,
            SliderKind::MinSelection,
            CardGroupShape::Bottom,
        );
    }

    fn build_theme_tab(&mut self) {
        let cfg = self.settings.config;
        let msgs = self.messages;

        self.heading(msgs.settings_palette);
        let cols = 3usize;
        let gap = 6.0;
        let chip_w = (self.inner_w - gap * (cols as f32 - 1.0)) / cols as f32;
        let chip_h = 30.0;
        for (idx, preset) in ThemePreset::ALL.iter().enumerate() {
            let col = idx % cols;
            let row = idx / cols;
            self.controls.push(SettingsControl {
                action: SettingsAction::SelectThemePreset(*preset),
                rect: UiRect {
                    x: self.inner_x + col as f32 * (chip_w + gap),
                    y: self.cy + row as f32 * (chip_h + gap),
                    w: chip_w,
                    h: chip_h,
                },
                slider_track: None,
                visual: ControlVisual::SwatchChip(*preset),
                label: preset.short_label(),
                value_text: String::new(),
                active: cfg.theme.preset == *preset,
                focused: false,
            });
        }
        self.cy += 3.0 * (chip_h + gap) + 4.0;

        // Motion profile selector (Expressive / Standard / Off).
        self.heading(msgs.settings_motion);
        let m_w = (self.inner_w - gap * 2.0) / 3.0;
        for (idx, scheme) in MotionScheme::ALL.iter().enumerate() {
            self.controls.push(SettingsControl {
                action: SettingsAction::SetMotionScheme(*scheme),
                rect: UiRect {
                    x: self.inner_x + idx as f32 * (m_w + gap),
                    y: self.cy,
                    w: m_w,
                    h: 26.0,
                },
                slider_track: None,
                visual: ControlVisual::MotionChip,
                label: motion_label(*scheme, msgs),
                value_text: String::new(),
                active: cfg.theme.motion == *scheme,
                focused: false,
            });
        }
        self.cy += 34.0;

        // Termonet status + Reload / Default buttons.
        let status_text = if self.settings.termonet_loaded {
            msgs.settings_termonet_ok
        } else {
            msgs.settings_termonet_missing
        };
        let status_kind = if self.settings.termonet_loaded {
            DecorationKind::StatusOk
        } else {
            DecorationKind::StatusWarn
        };
        self.decorations.push(SettingsDecoration {
            x: self.inner_x + 4.0,
            y: self.cy + 4.0,
            text: status_text.to_string(),
            font_px: 10.5,
            kind: status_kind,
        });
        let btn_w = 72.0;
        self.controls.push(SettingsControl {
            action: SettingsAction::ReloadTermonet,
            rect: UiRect {
                x: self.inner_x + self.inner_w - btn_w * 2.0 - 6.0,
                y: self.cy,
                w: btn_w,
                h: 22.0,
            },
            slider_track: None,
            visual: ControlVisual::TonalButton,
            label: msgs.settings_reload,
            value_text: String::new(),
            active: false,
            focused: false,
        });
        self.controls.push(SettingsControl {
            action: SettingsAction::ResetColorsFile,
            rect: UiRect {
                x: self.inner_x + self.inner_w - btn_w,
                y: self.cy,
                w: btn_w,
                h: 22.0,
            },
            slider_track: None,
            visual: ControlVisual::TonalButton,
            label: msgs.settings_default_btn,
            value_text: String::new(),
            active: false,
            focused: false,
        });
        self.cy += 28.0;

        self.text_field(
            EditableField::AccentHex,
            msgs.settings_accent_hex,
            &cfg.theme.accent,
        );
        self.text_field(
            EditableField::ColorsFile,
            msgs.settings_colors_file,
            &cfg.theme.colors_file,
        );
        self.slider_row(
            msgs.settings_font_size,
            SliderKind::FontSize,
            CardGroupShape::Single,
        );
        // Font family heading with compact preset cycle pill on the right.
        self.decorations.push(SettingsDecoration {
            x: self.inner_x + 4.0,
            y: self.cy + 2.0,
            text: msgs.settings_font_family.to_string(),
            font_px: (self.base_font_px - 1.5).max(10.5),
            kind: DecorationKind::SectionHeading,
        });
        self.controls.push(SettingsControl {
            action: SettingsAction::CycleFontPreset,
            rect: UiRect {
                x: self.inner_x + self.inner_w - 86.0,
                y: self.cy - 2.0,
                w: 86.0,
                h: 20.0,
            },
            slider_track: None,
            visual: ControlVisual::TonalButton,
            label: "⇄ Preset",
            value_text: String::new(),
            active: false,
            focused: false,
        });
        self.cy += 21.0;
        let focused = self.settings.focused_field == Some(EditableField::FontFamily);
        let value = if focused {
            self.settings.edit_buffer.to_string()
        } else {
            cfg.theme.font_family.clone()
        };
        let field_h = (self.base_font_px + 15.0).max(27.0);
        self.controls.push(SettingsControl {
            action: SettingsAction::FocusField(EditableField::FontFamily),
            rect: UiRect {
                x: self.inner_x,
                y: self.cy,
                w: self.inner_w,
                h: field_h,
            },
            slider_track: None,
            visual: ControlVisual::TextInput(EditableField::FontFamily),
            label: "",
            value_text: value,
            active: false,
            focused,
        });
        self.cy += field_h + 4.0;
    }

    fn build_system_tab(&mut self) {
        let cfg = self.settings.config;
        let msgs = self.messages;

        self.text_field(
            EditableField::SaveDir,
            msgs.settings_save_dir,
            &cfg.storage.save_dir,
        );
        let p_gap = 5.0;
        let dir_labels = ["Screenshots", "Pictures", "Desktop"];
        let dir_w = (self.inner_w - p_gap * 2.0) / 3.0;
        for (idx, preset_path) in SAVE_DIR_PRESETS.iter().enumerate() {
            self.controls.push(SettingsControl {
                action: SettingsAction::SetSaveDirPreset(idx as u8),
                rect: UiRect {
                    x: self.inner_x + idx as f32 * (dir_w + p_gap),
                    y: self.cy,
                    w: dir_w,
                    h: 22.0,
                },
                slider_track: None,
                visual: ControlVisual::PresetChip,
                label: "",
                value_text: dir_labels[idx].to_string(),
                active: cfg.storage.save_dir == *preset_path,
                focused: false,
            });
        }
        self.cy += 28.0;

        self.text_field(
            EditableField::FilenameFormat,
            msgs.settings_filename_fmt,
            &cfg.storage.filename_format,
        );
        let fmt_labels = ["wayloop_Y-m-d_H-M-S", "shot_Ymd_HMS"];
        let fmt_w = (self.inner_w - p_gap) / 2.0;
        for (idx, preset_fmt) in FILENAME_PRESETS.iter().enumerate() {
            self.controls.push(SettingsControl {
                action: SettingsAction::SetFilenamePreset(idx as u8),
                rect: UiRect {
                    x: self.inner_x + idx as f32 * (fmt_w + p_gap),
                    y: self.cy,
                    w: fmt_w,
                    h: 22.0,
                },
                slider_track: None,
                visual: ControlVisual::PresetChip,
                label: "",
                value_text: fmt_labels[idx].to_string(),
                active: cfg.storage.filename_format == *preset_fmt,
                focused: false,
            });
        }
        self.cy += 30.0;

        // Sliders group
        self.slider_row(
            msgs.settings_idle_timeout,
            SliderKind::IdleTimeout,
            CardGroupShape::Top,
        );
        self.slider_row(
            msgs.settings_max_ipc,
            SliderKind::MaxIpcMb,
            CardGroupShape::Bottom,
        );

        // Security & notifications grouped card
        self.cycle_row(
            msgs.settings_search_engine,
            search_engine_label(cfg.providers.google_lens.engine, msgs).to_string(),
            SettingsAction::CycleSearchEngine,
            CardGroupShape::Top,
        );
        self.switch_row(
            msgs.settings_inhibit,
            SwitchId::InhibitShortcuts,
            cfg.security.inhibit_shortcuts,
            SettingsAction::ToggleInhibitShortcuts,
            CardGroupShape::Middle,
        );
        self.switch_row(
            msgs.settings_offline_only,
            SwitchId::OfflineOnly,
            cfg.security.offline_only,
            SettingsAction::ToggleOfflineOnly,
            CardGroupShape::Middle,
        );
        self.switch_row(
            msgs.settings_notify_save,
            SwitchId::NotifySave,
            cfg.notifications.on_save,
            SettingsAction::ToggleNotifySave,
            CardGroupShape::Middle,
        );
        self.switch_row(
            msgs.settings_notify_copy,
            SwitchId::NotifyCopy,
            cfg.notifications.on_copy,
            SettingsAction::ToggleNotifyCopy,
            CardGroupShape::Middle,
        );
        self.switch_row(
            msgs.settings_notify_error,
            SwitchId::NotifyError,
            cfg.notifications.on_error,
            SettingsAction::ToggleNotifyError,
            CardGroupShape::Bottom,
        );
    }

    fn build_clipboard_tab(&mut self) {
        let cfg = self.settings.config;
        let msgs = self.messages;

        self.switch_row(
            msgs.settings_clip_enabled,
            SwitchId::ClipEnabled,
            cfg.clipboard.enabled,
            SettingsAction::ToggleClipEnabled,
            CardGroupShape::Top,
        );
        self.switch_row(
            msgs.settings_clip_persist,
            SwitchId::ClipPersist,
            cfg.clipboard.persist,
            SettingsAction::ToggleClipPersist,
            CardGroupShape::Middle,
        );
        self.switch_row(
            msgs.settings_clip_ignore_pw,
            SwitchId::ClipIgnorePasswords,
            cfg.clipboard.ignore_passwords,
            SettingsAction::ToggleClipIgnorePasswords,
            CardGroupShape::Bottom,
        );

        self.slider_row(
            msgs.settings_clip_max_entries,
            SliderKind::ClipMaxEntries,
            CardGroupShape::Top,
        );
        self.slider_row(
            msgs.settings_clip_max_mem,
            SliderKind::ClipMaxMemoryMb,
            CardGroupShape::Middle,
        );
        self.slider_row(
            msgs.settings_clip_max_entry,
            SliderKind::ClipMaxEntryMb,
            CardGroupShape::Bottom,
        );
    }
}

/// Toggles `mode` in `list` while preserving at least one visible mode.
pub fn toggle_mode_in_list(list: &mut Vec<CaptureMode>, mode: CaptureMode) {
    if let Some(pos) = list.iter().position(|&m| m == mode) {
        if list.len() > 1 {
            list.remove(pos);
        }
    } else {
        list.push(mode);
        list.sort_by_key(|m| {
            ALL_CAPTURE_MODES
                .iter()
                .position(|c| c == m)
                .unwrap_or(usize::MAX)
        });
    }
}

/// Toggles `action` in `list` while preserving at least one visible quick action.
pub fn toggle_action_in_list(list: &mut Vec<CaptureAction>, action: CaptureAction) {
    if let Some(pos) = list.iter().position(|&a| a == action) {
        if list.len() > 1 {
            list.remove(pos);
        }
    } else {
        list.push(action);
        list.sort_by_key(|a| {
            ALL_CAPTURE_ACTIONS
                .iter()
                .position(|c| c == a)
                .unwrap_or(usize::MAX)
        });
    }
}

/// Cycles through toolbar position presets cleanly.
pub fn next_toolbar_position(current: &ToolbarPosition) -> ToolbarPosition {
    let next = match current {
        ToolbarPosition::Preset(ToolbarPreset::TopCenter) => ToolbarPreset::BottomCenter,
        ToolbarPosition::Preset(ToolbarPreset::BottomCenter) => ToolbarPreset::TopLeft,
        ToolbarPosition::Preset(ToolbarPreset::TopLeft) => ToolbarPreset::TopRight,
        ToolbarPosition::Preset(ToolbarPreset::TopRight) => ToolbarPreset::BottomLeft,
        ToolbarPosition::Preset(ToolbarPreset::BottomLeft) => ToolbarPreset::BottomRight,
        ToolbarPosition::Preset(ToolbarPreset::BottomRight) | ToolbarPosition::Exact { .. } => {
            ToolbarPreset::TopCenter
        }
    };
    ToolbarPosition::Preset(next)
}

/// Cycles `current` through `actions` by `delta` (`+1` or `-1`).
pub fn cycle_action(
    actions: &[CaptureAction],
    current: CaptureAction,
    delta: i32,
) -> CaptureAction {
    if actions.is_empty() {
        return current;
    }
    let idx = actions.iter().position(|&a| a == current).unwrap_or(0) as i32;
    let len = actions.len() as i32;
    let next = (idx + delta).rem_euclid(len) as usize;
    actions[next]
}

/// Cycles `current` through `modes` by `delta` (`+1` or `-1`).
pub fn cycle_mode(modes: &[CaptureMode], current: CaptureMode, delta: i32) -> CaptureMode {
    if modes.is_empty() {
        return current;
    }
    let idx = modes.iter().position(|&m| m == current).unwrap_or(0) as i32;
    let len = modes.len() as i32;
    let next = (idx + delta).rem_euclid(len) as usize;
    modes[next]
}

/// Scales color alpha by `factor` clamped to `[0.0, 1.0]`.
fn scale_alpha(c: (u8, u8, u8, u8), factor: f32) -> (u8, u8, u8, u8) {
    let f = factor.clamp(0.0, 1.0);
    (c.0, c.1, c.2, (c.3 as f32 * f).round() as u8)
}

/// Linearly blends two RGBA tuples.
fn blend_rgba(a: (u8, u8, u8, u8), b: (u8, u8, u8, u8), t: f32) -> (u8, u8, u8, u8) {
    let tc = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * tc).round() as u8 };
    (ch(a.0, b.0), ch(a.1, b.1), ch(a.2, b.2), ch(a.3, b.3))
}

/// Draws the Material 3 Expressive Floating Toolbar and detached Companion FAB Pill.
#[allow(clippy::too_many_arguments)]
pub fn draw_toolbar_capsule(
    pixmap: &mut Pixmap,
    layout: &ToolbarLayout,
    active_mode: CaptureMode,
    active_action: CaptureAction,
    hovered: Option<ToolbarButtonKind>,
    settings_open: bool,
    show_labels: bool,
    theme: ToolbarTheme,
    motion: &UiMotionState,
    scale: f32,
    text_renderer: &TextRenderer,
) {
    draw_toolbar_capsule_mut(
        &mut pixmap.as_mut(),
        layout,
        active_mode,
        active_action,
        hovered,
        settings_open,
        show_labels,
        theme,
        motion,
        scale,
        text_renderer,
    );
}

/// Draws the Material 3 Expressive Floating Toolbar directly into a borrowed [`PixmapMut`].
#[allow(clippy::too_many_arguments)]
pub fn draw_toolbar_capsule_mut(
    pixmap: &mut PixmapMut<'_>,
    layout: &ToolbarLayout,
    active_mode: CaptureMode,
    active_action: CaptureAction,
    hovered: Option<ToolbarButtonKind>,
    settings_open: bool,
    show_labels: bool,
    theme: ToolbarTheme,
    motion: &UiMotionState,
    scale: f32,
    text_renderer: &TextRenderer,
) {
    let pal = theme.palette;
    let enter = motion.capsule_enter.value;
    if !motion.is_capsule_visible() || enter <= 0.005 {
        return;
    }
    let enter_alpha = 1.0f32;
    let dy = layout.capsule_slide_offset_px(enter, scale);

    // 1. Main Floating Toolbar Pill (tonal elevation, no hard wireframe border).
    let cap = layout.capsule_rect;
    let cr = cap.h * scale * 0.5;
    fill_round_rect(
        pixmap,
        cap.x * scale,
        cap.y * scale + dy + 3.0 * scale,
        cap.w * scale,
        cap.h * scale,
        cr,
        scale_alpha((0, 0, 0, if pal.is_light { 34 } else { 96 }), enter_alpha),
    );
    fill_round_rect(
        pixmap,
        cap.x * scale,
        cap.y * scale + dy,
        cap.w * scale,
        cap.h * scale,
        cr,
        scale_alpha(pal.surface_container(), enter_alpha),
    );

    // 2. Detached Companion FAB Pill (`⚙` + `✕`).
    let comp = layout.companion_rect;
    let comp_r = comp.h * scale * 0.5;
    fill_round_rect(
        pixmap,
        comp.x * scale,
        comp.y * scale + dy + 3.0 * scale,
        comp.w * scale,
        comp.h * scale,
        comp_r,
        scale_alpha((0, 0, 0, if pal.is_light { 34 } else { 96 }), enter_alpha),
    );
    fill_round_rect(
        pixmap,
        comp.x * scale,
        comp.y * scale + dy,
        comp.w * scale,
        comp.h * scale,
        comp_r,
        scale_alpha(pal.surface_container_high(), enter_alpha),
    );

    // Subtle M3 hairline divider between modes and actions.
    let mut sep_paint = Paint {
        anti_alias: false,
        ..Paint::default()
    };
    let sep_col = scale_alpha(pal.outline_variant(), enter_alpha * 0.65);
    sep_paint.set_color_rgba8(sep_col.0, sep_col.1, sep_col.2, sep_col.3);
    let sy0 = (cap.y + CAPSULE_PAD + 8.0) * scale + dy;
    let sy1 = (cap.y + cap.h - CAPSULE_PAD - 8.0) * scale + dy;
    for &sep_x in &layout.separators_x {
        if let Some(rect) =
            Rect::from_xywh(sep_x * scale, sy0, scale.max(1.0), (sy1 - sy0).max(1.0))
        {
            pixmap.fill_rect(rect, &sep_paint, Transform::identity(), None);
        }
    }

    // 3. Spring-gliding active Mode pill (vibrant M3 Expressive `primary`).
    let btn_y_px = (cap.y + CAPSULE_PAD) * scale + dy;
    let btn_h_px = BTN_HEIGHT * scale;
    if motion.mode_pill_w.value > 1.0 {
        fill_round_rect(
            pixmap,
            motion.mode_pill_x.value * scale,
            btn_y_px,
            motion.mode_pill_w.value * scale,
            btn_h_px,
            btn_h_px * 0.5,
            scale_alpha(pal.primary, enter_alpha),
        );
    }

    // 4. Spring-gliding active Action pill (`secondary_container`).
    if motion.action_pill_w.value > 1.0 {
        fill_round_rect(
            pixmap,
            motion.action_pill_x.value * scale,
            btn_y_px,
            motion.action_pill_w.value * scale,
            btn_h_px,
            btn_h_px * 0.5,
            scale_alpha(pal.secondary_container, enter_alpha),
        );
    }

    // 5. Button icons, hover pills, and morphing Settings squircle.
    for btn in &layout.buttons {
        let is_mode_active = matches!(btn.kind, ToolbarButtonKind::Mode(m) if m == active_mode);
        let is_action_active =
            matches!(btn.kind, ToolbarButtonKind::Action(a) if a == active_action);
        let is_hovered = hovered == Some(btn.kind);

        let bx = btn.rect.x * scale;
        let by = btn.rect.y * scale + dy;
        let bw = btn.rect.w * scale;
        let bh = btn.rect.h * scale;

        if btn.kind == ToolbarButtonKind::Settings {
            let morph = motion.settings_fab_morph.value.clamp(0.0, 1.0);
            if morph > 0.02 || settings_open {
                let rad = (bh * 0.5) + (10.0 * scale - bh * 0.5) * morph;
                fill_round_rect(
                    pixmap,
                    bx,
                    by,
                    bw,
                    bh,
                    rad.max(4.0 * scale),
                    scale_alpha(pal.primary_container, enter_alpha * morph.max(0.15)),
                );
            } else if is_hovered {
                fill_round_rect(
                    pixmap,
                    bx,
                    by,
                    bw,
                    bh,
                    bh * 0.5,
                    scale_alpha(pal.surface_container_highest(), enter_alpha),
                );
            }
        } else if !is_mode_active && !is_action_active && is_hovered {
            let hover_bg = if btn.kind == ToolbarButtonKind::Close {
                (pal.error.0, pal.error.1, pal.error.2, 62)
            } else {
                pal.surface_container_highest()
            };
            fill_round_rect(
                pixmap,
                bx,
                by,
                bw,
                bh,
                bh * 0.5,
                scale_alpha(hover_bg, enter_alpha),
            );
        }

        let icon_color = if is_mode_active {
            pal.on_primary
        } else if is_action_active {
            pal.on_secondary_container
        } else if btn.kind == ToolbarButtonKind::Settings && settings_open {
            pal.on_primary_container
        } else if is_hovered && btn.kind == ToolbarButtonKind::Close {
            pal.error
        } else if is_hovered {
            pal.on_surface
        } else {
            pal.on_surface_variant
        };
        let icon_color = scale_alpha(icon_color, enter_alpha);

        let icon_size = 16.0 * scale;
        if show_labels && !btn.short_label.is_empty() {
            draw_icon(
                pixmap,
                btn.kind,
                bx + 16.0 * scale,
                by + bh * 0.5,
                icon_size,
                icon_color,
                scale,
            );
            let font_px = 12.0 * scale;
            let (_, th) = text_renderer.measure_text(btn.short_label, font_px);
            text_renderer.draw_text_mut(
                pixmap,
                bx + 30.0 * scale,
                by + (bh - th) * 0.5,
                btn.short_label,
                font_px,
                icon_color,
            );
        } else {
            draw_icon(
                pixmap,
                btn.kind,
                bx + bw * 0.5,
                by + bh * 0.5,
                icon_size,
                icon_color,
                scale,
            );
        }
    }
}

/// Draws a spring-faded localized hover tooltip pill centered under (or above) the hovered button.
#[allow(clippy::too_many_arguments)]
pub fn draw_tooltip(
    pixmap: &mut Pixmap,
    button: &ToolbarButton,
    combined_rect: UiRect,
    screen_bounds: (u32, u32),
    theme: ToolbarTheme,
    alpha: f32,
    scale: f32,
    text_renderer: &TextRenderer,
) {
    draw_tooltip_mut(
        &mut pixmap.as_mut(),
        button,
        combined_rect,
        screen_bounds,
        theme,
        alpha,
        scale,
        text_renderer,
    );
}

/// Draws a spring-faded localized hover tooltip pill directly into a borrowed [`PixmapMut`].
#[allow(clippy::too_many_arguments)]
pub fn draw_tooltip_mut(
    pixmap: &mut PixmapMut<'_>,
    button: &ToolbarButton,
    combined_rect: UiRect,
    screen_bounds: (u32, u32),
    theme: ToolbarTheme,
    alpha: f32,
    scale: f32,
    text_renderer: &TextRenderer,
) {
    let a = alpha.clamp(0.0, 1.0);
    if !text_renderer.is_loaded() || button.tooltip.is_empty() || a < 0.02 {
        return;
    }
    let pal = theme.palette;
    let font_px = 13.5 * scale;
    let (tw, th) = text_renderer.measure_text_medium(button.tooltip, font_px);
    let pad_x = 13.0 * scale;
    let pad_y = 7.0 * scale;
    let pill_w = tw + pad_x * 2.0;
    let pill_h = th + pad_y * 2.0;

    let screen_w = screen_bounds.0.max(1) as f32 * scale;
    let screen_h = screen_bounds.1.max(1) as f32 * scale;
    let btn_cx = (button.rect.x + button.rect.w * 0.5) * scale;
    let pill_x =
        (btn_cx - pill_w * 0.5).clamp(6.0 * scale, (screen_w - pill_w - 6.0 * scale).max(0.0));

    let slide = (1.0 - a) * 4.0 * scale;
    let below_y = (combined_rect.y + combined_rect.h + 8.0) * scale;
    let pill_y = if below_y + pill_h + 6.0 * scale <= screen_h {
        below_y - slide
    } else {
        ((combined_rect.y - 8.0) * scale - pill_h + slide).max(6.0 * scale)
    };

    fill_round_rect(
        pixmap,
        pill_x,
        pill_y,
        pill_w,
        pill_h,
        pill_h * 0.5,
        scale_alpha(pal.surface_container_highest(), a),
    );
    text_renderer.draw_text_medium_mut(
        pixmap,
        pill_x + pad_x,
        pill_y + pad_y,
        button.tooltip,
        font_px,
        scale_alpha(pal.on_surface, a),
    );
}

/// Draws the Material 3 Expressive 5-tab settings sheet with grouped cards, sliders, and springs.
#[allow(clippy::too_many_arguments)]
pub fn draw_settings_panel(
    pixmap: &mut Pixmap,
    layout: &ToolbarLayout,
    theme: ToolbarTheme,
    motion: &UiMotionState,
    active_slider: Option<SliderKind>,
    scale: f32,
    text_renderer: &TextRenderer,
) {
    draw_settings_panel_mut(
        &mut pixmap.as_mut(),
        layout,
        theme,
        motion,
        active_slider,
        scale,
        text_renderer,
    );
}

/// Draws the Material 3 Expressive 5-tab settings sheet directly into a borrowed [`PixmapMut`].
#[allow(clippy::too_many_arguments)]
pub fn draw_settings_panel_mut(
    pixmap: &mut PixmapMut<'_>,
    layout: &ToolbarLayout,
    theme: ToolbarTheme,
    motion: &UiMotionState,
    active_slider: Option<SliderKind>,
    scale: f32,
    text_renderer: &TextRenderer,
) {
    let Some(panel) = layout.settings_panel_rect else {
        return;
    };
    let open_t = motion.popover_open.value;
    let alpha = open_t.clamp(0.0, 1.0);
    if alpha < 0.02 {
        return;
    }

    let pal = theme.palette;
    let dy = (1.0 - open_t)
        * if layout.is_bottom_anchored {
            12.0
        } else {
            -12.0
        }
        * scale;
    let draw_h = if motion.popover_height.value > 40.0 {
        motion.popover_height.value
    } else {
        panel.h
    };
    let pr = 24.0 * scale;

    // Soft elevation shadow + tonal container sheet (no wireframe border).
    fill_round_rect(
        pixmap,
        panel.x * scale,
        panel.y * scale + dy + 5.0 * scale,
        panel.w * scale,
        draw_h * scale,
        pr,
        scale_alpha((0, 0, 0, if pal.is_light { 42 } else { 118 }), alpha),
    );
    fill_round_rect(
        pixmap,
        panel.x * scale,
        panel.y * scale + dy,
        panel.w * scale,
        draw_h * scale,
        pr,
        scale_alpha(pal.surface_container(), alpha),
    );

    // Backdrops (segmented tab strip well).
    for (rect, rad) in &layout.settings_backdrops {
        fill_round_rect(
            pixmap,
            rect.x * scale,
            rect.y * scale + dy,
            rect.w * scale,
            rect.h * scale,
            rad * scale,
            scale_alpha(pal.surface_container_high(), alpha),
        );
    }

    // Gliding segmented tab indicator pill.
    if let Some(first_tab) = layout
        .settings_controls
        .iter()
        .find(|c| c.visual == ControlVisual::Tab)
        && motion.tab_pill_w.value > 1.0
    {
        fill_round_rect(
            pixmap,
            motion.tab_pill_x.value * scale,
            first_tab.rect.y * scale + dy,
            motion.tab_pill_w.value * scale,
            first_tab.rect.h * scale,
            first_tab.rect.h * scale * 0.5,
            scale_alpha(pal.secondary_container, alpha),
        );
    }

    // Section headings and status text.
    let base_font = layout.base_font_px;
    for deco in &layout.settings_decorations {
        let fpx = deco.font_px * scale;
        let col = match deco.kind {
            DecorationKind::SectionHeading => pal.primary,
            DecorationKind::StatusOk => pal.tertiary,
            DecorationKind::StatusWarn => pal.error,
            DecorationKind::EditHint => pal.on_surface_variant,
        };
        if deco.kind == DecorationKind::SectionHeading {
            text_renderer.draw_text_medium_mut(
                pixmap,
                deco.x * scale,
                deco.y * scale + dy,
                &deco.text,
                fpx,
                scale_alpha(col, alpha),
            );
        } else {
            text_renderer.draw_text_mut(
                pixmap,
                deco.x * scale,
                deco.y * scale + dy,
                &deco.text,
                fpx,
                scale_alpha(col, alpha),
            );
        }
    }

    // Interactive Material 3 Expressive controls.
    for ctrl in &layout.settings_controls {
        let rx = ctrl.rect.x * scale;
        let ry = ctrl.rect.y * scale + dy;
        let rw = ctrl.rect.w * scale;
        let rh = ctrl.rect.h * scale;

        match ctrl.visual {
            ControlVisual::Tab => {
                let fpx = (base_font - 0.5).max(11.0) * scale;
                let (tw, th) = if ctrl.active {
                    text_renderer.measure_text_medium(ctrl.label, fpx)
                } else {
                    text_renderer.measure_text(ctrl.label, fpx)
                };
                let fg = if ctrl.active {
                    pal.on_secondary_container
                } else {
                    pal.on_surface_variant
                };
                if ctrl.active {
                    text_renderer.draw_text_medium_mut(
                        pixmap,
                        rx + (rw - tw) * 0.5,
                        ry + (rh - th) * 0.5,
                        ctrl.label,
                        fpx,
                        scale_alpha(fg, alpha),
                    );
                } else {
                    text_renderer.draw_text_mut(
                        pixmap,
                        rx + (rw - tw) * 0.5,
                        ry + (rh - th) * 0.5,
                        ctrl.label,
                        fpx,
                        scale_alpha(fg, alpha),
                    );
                }
            }
            ControlVisual::ModeChip(mode) => {
                let bg = if ctrl.active {
                    pal.primary_container
                } else {
                    pal.surface_container_high()
                };
                let fg = if ctrl.active {
                    pal.on_primary_container
                } else {
                    pal.on_surface_variant
                };
                let rad = if ctrl.active { rh * 0.5 } else { 10.0 * scale };
                fill_round_rect(pixmap, rx, ry, rw, rh, rad, scale_alpha(bg, alpha));
                draw_icon(
                    pixmap,
                    ToolbarButtonKind::Mode(mode),
                    rx + rw * 0.5,
                    ry + rh * 0.5,
                    14.5 * scale,
                    scale_alpha(fg, alpha),
                    scale,
                );
            }
            ControlVisual::ActionChip(action) => {
                let bg = if ctrl.active {
                    pal.primary_container
                } else {
                    pal.surface_container_high()
                };
                let fg = if ctrl.active {
                    pal.on_primary_container
                } else {
                    pal.on_surface_variant
                };
                let rad = if ctrl.active { rh * 0.5 } else { 10.0 * scale };
                fill_round_rect(pixmap, rx, ry, rw, rh, rad, scale_alpha(bg, alpha));
                draw_icon(
                    pixmap,
                    ToolbarButtonKind::Action(action),
                    rx + rw * 0.5,
                    ry + rh * 0.5,
                    14.0 * scale,
                    scale_alpha(fg, alpha),
                    scale,
                );
            }
            ControlVisual::PresetChip | ControlVisual::MotionChip => {
                let bg = if ctrl.active {
                    pal.secondary_container
                } else {
                    pal.surface_container_high()
                };
                let fg = if ctrl.active {
                    pal.on_secondary_container
                } else {
                    pal.on_surface_variant
                };
                let text = if ctrl.visual == ControlVisual::MotionChip {
                    ctrl.label
                } else {
                    &ctrl.value_text
                };
                fill_round_rect(pixmap, rx, ry, rw, rh, rh * 0.5, scale_alpha(bg, alpha));
                let fpx = (base_font - 1.5).max(10.5) * scale;
                let (tw, th) = text_renderer.measure_text(text, fpx);
                text_renderer.draw_text_mut(
                    pixmap,
                    rx + (rw - tw) * 0.5,
                    ry + (rh - th) * 0.5,
                    text,
                    fpx,
                    scale_alpha(fg, alpha),
                );
            }
            ControlVisual::SwatchChip(preset) => {
                let bg = if ctrl.active {
                    pal.primary_container
                } else {
                    pal.surface_container_high()
                };
                let fg = if ctrl.active {
                    pal.on_primary_container
                } else {
                    pal.on_surface
                };
                let rad = if ctrl.active { rh * 0.5 } else { 12.0 * scale };
                fill_round_rect(pixmap, rx, ry, rw, rh, rad, scale_alpha(bg, alpha));

                // Classic Material You 3-tone color picker circle.
                let sample = MaterialPalette::for_preset(preset);
                let dot_d = 16.0 * scale;
                let cx = rx + 7.0 * scale + dot_d * 0.5;
                let cy = ry + rh * 0.5;
                let r = dot_d * 0.5;
                let (top_c, bl_c, br_c) = match preset {
                    ThemePreset::Termonet => (pal.primary, pal.secondary_container, pal.tertiary),
                    ThemePreset::Custom => (pal.secondary, pal.primary_container, pal.tertiary),
                    _ => (sample.primary, sample.secondary_container, sample.tertiary),
                };
                draw_three_tone_swatch(pixmap, cx, cy, r, top_c, bl_c, br_c, alpha);

                let fpx = (base_font - 1.5).max(10.5) * scale;
                let (_, th) = text_renderer.measure_text(ctrl.label, fpx);
                text_renderer.draw_text_mut(
                    pixmap,
                    cx + r + 7.0 * scale,
                    ry + (rh - th) * 0.5,
                    ctrl.label,
                    fpx,
                    scale_alpha(fg, alpha),
                );
            }
            ControlVisual::SwitchRow { id, card } => {
                let (tr, br) = card.radii();
                fill_asymmetric_round_rect(
                    pixmap,
                    rx,
                    ry,
                    rw,
                    rh,
                    tr * scale,
                    br * scale,
                    scale_alpha(pal.surface_container_high(), alpha),
                );
                let fpx = base_font * scale;
                let (_, lh) = text_renderer.measure_text(ctrl.label, fpx);
                text_renderer.draw_text_mut(
                    pixmap,
                    rx + 12.0 * scale,
                    ry + (rh - lh) * 0.5,
                    ctrl.label,
                    fpx,
                    scale_alpha(pal.on_surface, alpha),
                );

                // Spring-animated M3 Expressive switch with `✓` inside thumb.
                let t = motion.switches[id as usize].value.clamp(0.0, 1.0);
                let sw_w = 40.0 * scale;
                let sw_h = 22.0 * scale;
                let sx = rx + rw - sw_w - 10.0 * scale;
                let sy = ry + (rh - sw_h) * 0.5;
                let track_col = blend_rgba(pal.surface_container_highest(), pal.primary, t);
                fill_round_rect(
                    pixmap,
                    sx,
                    sy,
                    sw_w,
                    sw_h,
                    sw_h * 0.5,
                    scale_alpha(track_col, alpha),
                );
                if t < 0.92 {
                    stroke_round_rect(
                        pixmap,
                        sx,
                        sy,
                        sw_w,
                        sw_h,
                        sw_h * 0.5,
                        scale_alpha(pal.outline, alpha * (1.0 - t)),
                        1.2 * scale.max(1.0),
                    );
                }
                let thumb_d = (12.0 + 6.0 * t) * scale;
                let tx_off = sx + 5.0 * scale;
                let tx_on = sx + sw_w - thumb_d - 2.0 * scale;
                let tx = tx_off + (tx_on - tx_off) * t;
                let ty = sy + (sw_h - thumb_d) * 0.5;
                let thumb_col = blend_rgba(pal.outline, pal.on_primary, t);
                if let Some(p) = build_ellipse_path(tx, ty, thumb_d, thumb_d) {
                    let mut paint = Paint {
                        anti_alias: true,
                        ..Paint::default()
                    };
                    let tc = scale_alpha(thumb_col, alpha);
                    paint.set_color_rgba8(tc.0, tc.1, tc.2, tc.3);
                    pixmap.fill_path(
                        &p,
                        &paint,
                        tiny_skia::FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
                if t > 0.55 {
                    let check_alpha = ((t - 0.55) / 0.45).clamp(0.0, 1.0) * alpha;
                    draw_checkmark(
                        pixmap,
                        tx + thumb_d * 0.5,
                        ty + thumb_d * 0.5,
                        thumb_d * 0.30,
                        scale_alpha(pal.primary, check_alpha),
                        1.5 * scale.max(1.0),
                    );
                }
            }
            ControlVisual::CycleRow { card } => {
                let (tr, br) = card.radii();
                fill_asymmetric_round_rect(
                    pixmap,
                    rx,
                    ry,
                    rw,
                    rh,
                    tr * scale,
                    br * scale,
                    scale_alpha(pal.surface_container_high(), alpha),
                );
                let fpx = base_font * scale;
                let (_, lh) = text_renderer.measure_text(ctrl.label, fpx);
                text_renderer.draw_text_mut(
                    pixmap,
                    rx + 12.0 * scale,
                    ry + (rh - lh) * 0.5,
                    ctrl.label,
                    fpx,
                    scale_alpha(pal.on_surface, alpha),
                );

                let vfpx = (base_font - 0.5).max(11.0) * scale;
                let (vw, vh) = text_renderer.measure_text_medium(&ctrl.value_text, vfpx);
                let badge_w = vw + 16.0 * scale;
                let badge_h = 22.0 * scale;
                let bx = rx + rw - badge_w - 8.0 * scale;
                let by = ry + (rh - badge_h) * 0.5;
                fill_round_rect(
                    pixmap,
                    bx,
                    by,
                    badge_w,
                    badge_h,
                    badge_h * 0.5,
                    scale_alpha(pal.secondary_container, alpha),
                );
                text_renderer.draw_text_medium_mut(
                    pixmap,
                    bx + 8.0 * scale,
                    by + (badge_h - vh) * 0.5,
                    &ctrl.value_text,
                    vfpx,
                    scale_alpha(pal.on_secondary_container, alpha),
                );
            }
            ControlVisual::Slider { kind, ratio, card } => {
                let (tr, br) = card.radii();
                fill_asymmetric_round_rect(
                    pixmap,
                    rx,
                    ry,
                    rw,
                    rh,
                    tr * scale,
                    br * scale,
                    scale_alpha(pal.surface_container_high(), alpha),
                );

                let fpx = base_font * scale;
                text_renderer.draw_text_mut(
                    pixmap,
                    rx + 12.0 * scale,
                    ry + 5.5 * scale,
                    ctrl.label,
                    fpx,
                    scale_alpha(pal.on_surface, alpha),
                );
                let vfpx = (base_font - 0.5).max(11.0) * scale;
                let (vw, _) = text_renderer.measure_text_medium(&ctrl.value_text, vfpx);
                text_renderer.draw_text_medium_mut(
                    pixmap,
                    rx + rw - vw - 12.0 * scale,
                    ry + 5.5 * scale,
                    &ctrl.value_text,
                    vfpx,
                    scale_alpha(pal.primary, alpha),
                );

                // Authentic M3 Expressive thick slider track with gap + vertical handle pill.
                if let Some(tr_rect) = ctrl.slider_track {
                    let dragging = active_slider == Some(kind);
                    let tx = tr_rect.x * scale;
                    let ty = tr_rect.y * scale + dy;
                    let tw = tr_rect.w * scale;
                    let th = tr_rect.h * scale;
                    let handle_x = tx + tw * ratio.clamp(0.0, 1.0);
                    let handle_w = if dragging { 3.2 * scale } else { 4.2 * scale };
                    let handle_h = if dragging { 22.0 * scale } else { 19.0 * scale };
                    let gap = 4.0 * scale;

                    let left_w = (handle_x - gap - tx).max(0.0);
                    if left_w > 2.0 * scale {
                        fill_round_rect(
                            pixmap,
                            tx,
                            ty,
                            left_w,
                            th,
                            th * 0.5,
                            scale_alpha(pal.primary, alpha),
                        );
                    }
                    let right_x = handle_x + gap;
                    let right_w = (tx + tw - right_x).max(0.0);
                    if right_w > 2.0 * scale {
                        fill_round_rect(
                            pixmap,
                            right_x,
                            ty,
                            right_w,
                            th,
                            th * 0.5,
                            scale_alpha(pal.surface_container_highest(), alpha),
                        );
                        // M3E end stop dot.
                        if right_w > 10.0 * scale
                            && let Some(dot) = build_ellipse_path(
                                tx + tw - 7.0 * scale,
                                ty + (th - 3.6 * scale) * 0.5,
                                3.6 * scale,
                                3.6 * scale,
                            )
                        {
                            let mut paint = Paint {
                                anti_alias: true,
                                ..Paint::default()
                            };
                            let dc = scale_alpha(pal.primary, alpha);
                            paint.set_color_rgba8(dc.0, dc.1, dc.2, dc.3);
                            pixmap.fill_path(
                                &dot,
                                &paint,
                                tiny_skia::FillRule::Winding,
                                Transform::identity(),
                                None,
                            );
                        }
                    }

                    fill_round_rect(
                        pixmap,
                        handle_x - handle_w * 0.5,
                        ty + (th - handle_h) * 0.5,
                        handle_w,
                        handle_h,
                        handle_w * 0.5,
                        scale_alpha(pal.primary, alpha),
                    );
                }
            }
            ControlVisual::TextInput(_) => {
                fill_round_rect(
                    pixmap,
                    rx,
                    ry,
                    rw,
                    rh,
                    10.0 * scale,
                    scale_alpha(pal.surface_container_lowest(), alpha),
                );
                if ctrl.focused {
                    stroke_round_rect(
                        pixmap,
                        rx,
                        ry,
                        rw,
                        rh,
                        10.0 * scale,
                        scale_alpha(pal.primary, alpha),
                        1.8 * scale.max(1.0),
                    );
                }
                let fpx = base_font * scale;
                let max_text_w = (rw - 20.0 * scale).max(20.0);
                let display = tail_truncate(&ctrl.value_text, max_text_w, fpx, text_renderer);
                let draw_str = if ctrl.focused {
                    format!("{display}|")
                } else {
                    display
                };
                let (_, th) = text_renderer.measure_text(&draw_str, fpx);
                text_renderer.draw_text_mut(
                    pixmap,
                    rx + 10.0 * scale,
                    ry + (rh - th) * 0.5,
                    &draw_str,
                    fpx,
                    scale_alpha(pal.on_surface, alpha),
                );
            }
            ControlVisual::TonalButton => {
                fill_round_rect(
                    pixmap,
                    rx,
                    ry,
                    rw,
                    rh,
                    rh * 0.5,
                    scale_alpha(pal.secondary_container, alpha),
                );
                let fpx = (base_font - 1.5).max(10.5) * scale;
                let (tw, th) = text_renderer.measure_text_medium(ctrl.label, fpx);
                text_renderer.draw_text_medium_mut(
                    pixmap,
                    rx + (rw - tw) * 0.5,
                    ry + (rh - th) * 0.5,
                    ctrl.label,
                    fpx,
                    scale_alpha(pal.on_secondary_container, alpha),
                );
            }
            ControlVisual::PrimaryButton => {
                let (bg, fg) = if ctrl.active {
                    (pal.tertiary, pal.on_tertiary)
                } else {
                    (pal.primary, pal.on_primary)
                };
                fill_round_rect(pixmap, rx, ry, rw, rh, rh * 0.5, scale_alpha(bg, alpha));
                let fpx = (base_font + 0.5) * scale;
                let (tw, th) = text_renderer.measure_text_medium(ctrl.label, fpx);
                text_renderer.draw_text_medium_mut(
                    pixmap,
                    rx + (rw - tw) * 0.5,
                    ry + (rh - th) * 0.5,
                    ctrl.label,
                    fpx,
                    scale_alpha(fg, alpha),
                );
            }
        }
    }
}

/// Draws a classic Material You 3-segment circular swatch previewing primary/secondary/tertiary.
#[allow(clippy::too_many_arguments)]
fn draw_three_tone_swatch(
    pixmap: &mut PixmapMut<'_>,
    cx: f32,
    cy: f32,
    r: f32,
    top: (u8, u8, u8, u8),
    bottom_left: (u8, u8, u8, u8),
    bottom_right: (u8, u8, u8, u8),
    alpha: f32,
) {
    let mut fill_sector = |start_deg: f32, end_deg: f32, col: (u8, u8, u8, u8)| {
        let mut pb = PathBuilder::new();
        pb.move_to(cx, cy);
        let steps = 12;
        for i in 0..=steps {
            let deg = start_deg + (end_deg - start_deg) * (i as f32 / steps as f32);
            let (s, c) = deg.to_radians().sin_cos();
            pb.line_to(cx + c * r, cy + s * r);
        }
        pb.close();
        if let Some(path) = pb.finish() {
            let mut paint = Paint {
                anti_alias: true,
                ..Paint::default()
            };
            let sc = scale_alpha(col, alpha);
            paint.set_color_rgba8(sc.0, sc.1, sc.2, sc.3);
            pixmap.fill_path(
                &path,
                &paint,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    };
    fill_sector(180.0, 360.0, top);
    fill_sector(90.0, 180.0, bottom_left);
    fill_sector(0.0, 90.0, bottom_right);
}

fn draw_checkmark(
    pixmap: &mut PixmapMut<'_>,
    cx: f32,
    cy: f32,
    size: f32,
    rgba: (u8, u8, u8, u8),
    width: f32,
) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - size * 0.9, cy + size * 0.05);
    pb.line_to(cx - size * 0.2, cy + size * 0.75);
    pb.line_to(cx + size * 0.95, cy - size * 0.65);
    if let Some(path) = pb.finish() {
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color_rgba8(rgba.0, rgba.1, rgba.2, rgba.3);
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

/// Builds a rounded rectangle path with independent top and bottom corner radii (Android 16 cards).
#[allow(clippy::too_many_arguments)]
fn build_asymmetric_round_rect(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    top_r: f32,
    bottom_r: f32,
) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let max_r = (w.min(h)) * 0.5;
    let tr = top_r.clamp(0.0, max_r);
    let br = bottom_r.clamp(0.0, max_r);
    let mut pb = PathBuilder::new();
    pb.move_to(x + tr, y);
    pb.line_to(x + w - tr, y);
    pb.quad_to(x + w, y, x + w, y + tr);
    pb.line_to(x + w, y + h - br);
    pb.quad_to(x + w, y + h, x + w - br, y + h);
    pb.line_to(x + br, y + h);
    pb.quad_to(x, y + h, x, y + h - br);
    pb.line_to(x, y + tr);
    pb.quad_to(x, y, x + tr, y);
    pb.close();
    pb.finish()
}

#[allow(clippy::too_many_arguments)]
fn fill_asymmetric_round_rect(
    pixmap: &mut PixmapMut<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    top_r: f32,
    bottom_r: f32,
    rgba: (u8, u8, u8, u8),
) {
    let Some(path) = build_asymmetric_round_rect(x, y, w, h, top_r, bottom_r) else {
        return;
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(rgba.0, rgba.1, rgba.2, rgba.3);
    pixmap.fill_path(
        &path,
        &paint,
        tiny_skia::FillRule::Winding,
        Transform::identity(),
        None,
    );
}

/// Keeps the rightmost characters fitting `max_width` so typed suffixes remain visible.
fn tail_truncate(text: &str, max_width: f32, font_px: f32, renderer: &TextRenderer) -> String {
    renderer.tail_truncate_fit(text, font_px, max_width)
}

fn fill_round_rect(
    pixmap: &mut PixmapMut<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    rgba: (u8, u8, u8, u8),
) {
    let Some(path) = build_rounded_rect_path(x, y, w, h, radius) else {
        return;
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(rgba.0, rgba.1, rgba.2, rgba.3);
    pixmap.fill_path(
        &path,
        &paint,
        tiny_skia::FillRule::Winding,
        Transform::identity(),
        None,
    );
}

#[allow(clippy::too_many_arguments)]
fn stroke_round_rect(
    pixmap: &mut PixmapMut<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    rgba: (u8, u8, u8, u8),
    width: f32,
) {
    let Some(path) = build_rounded_rect_path(x, y, w, h, radius) else {
        return;
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(rgba.0, rgba.1, rgba.2, rgba.3);
    let stroke = Stroke {
        width: width.max(1.0),
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

fn draw_icon(
    pixmap: &mut PixmapMut<'_>,
    kind: ToolbarButtonKind,
    cx: f32,
    cy: f32,
    size: f32,
    rgba: (u8, u8, u8, u8),
    scale: f32,
) {
    let r = size * 0.42;
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(rgba.0, rgba.1, rgba.2, rgba.3);
    let stroke = Stroke {
        width: (1.6 * scale).max(1.2),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };

    match kind {
        ToolbarButtonKind::Mode(CaptureMode::Smart) => {
            let inner = r * 0.34;
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r);
            pb.quad_to(cx, cy, cx + r, cy);
            pb.quad_to(cx, cy, cx, cy + r);
            pb.quad_to(cx, cy, cx - r, cy);
            pb.quad_to(cx, cy, cx, cy - r);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.fill_path(
                    &p,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
            if let Some(dot) = build_ellipse_path(cx + r * 0.65, cy - r * 0.85, inner, inner) {
                pixmap.fill_path(
                    &dot,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        ToolbarButtonKind::Mode(CaptureMode::Rect) => {
            if let Some(rect) = Rect::from_xywh(cx - r, cy - r * 0.78, r * 2.0, r * 1.56) {
                let path = PathBuilder::from_rect(rect);
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Mode(CaptureMode::Lasso) => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r * 0.7, cy + r * 0.35);
            pb.cubic_to(
                cx - r * 1.1,
                cy - r * 0.9,
                cx + r * 0.9,
                cy - r * 1.0,
                cx + r * 0.85,
                cy + r * 0.1,
            );
            pb.cubic_to(
                cx + r * 0.8,
                cy + r * 0.95,
                cx - r * 0.25,
                cy + r * 0.8,
                cx - r * 0.5,
                cy + r * 0.2,
            );
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Mode(CaptureMode::Cutout) => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r * 0.9);
            pb.cubic_to(
                cx + r * 1.0,
                cy - r * 0.7,
                cx + r,
                cy + r * 0.7,
                cx,
                cy + r * 0.9,
            );
            pb.cubic_to(
                cx - r * 1.0,
                cy + r * 0.65,
                cx - r,
                cy - r * 0.7,
                cx,
                cy - r * 0.9,
            );
            pb.close();
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
            if let Some(dot) = build_ellipse_path(cx - r * 0.22, cy - r * 0.22, r * 0.44, r * 0.44)
            {
                pixmap.fill_path(
                    &dot,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        ToolbarButtonKind::Mode(CaptureMode::Ellipse) => {
            if let Some(path) = build_ellipse_path(cx - r, cy - r * 0.82, r * 2.0, r * 1.64) {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Mode(CaptureMode::Rounded) => {
            if let Some(path) =
                build_rounded_rect_path(cx - r, cy - r * 0.78, r * 2.0, r * 1.56, r * 0.48)
            {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Mode(CaptureMode::Full) => {
            let l = r * 0.55;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r, cy - r + l);
            pb.line_to(cx - r, cy - r);
            pb.line_to(cx - r + l, cy - r);
            pb.move_to(cx + r - l, cy - r);
            pb.line_to(cx + r, cy - r);
            pb.line_to(cx + r, cy - r + l);
            pb.move_to(cx + r, cy + r - l);
            pb.line_to(cx + r, cy + r);
            pb.line_to(cx + r - l, cy + r);
            pb.move_to(cx - r + l, cy + r);
            pb.line_to(cx - r, cy + r);
            pb.line_to(cx - r, cy + r - l);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Action(CaptureAction::Copy) => {
            if let Some(back) = build_rounded_rect_path(
                cx - r * 0.85,
                cy - r * 0.85,
                r * 1.2,
                r * 1.35,
                1.5 * scale,
            ) {
                pixmap.stroke_path(&back, &paint, &stroke, Transform::identity(), None);
            }
            if let Some(front) = build_rounded_rect_path(
                cx - r * 0.35,
                cy - r * 0.35,
                r * 1.2,
                r * 1.35,
                1.5 * scale,
            ) {
                pixmap.stroke_path(&front, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Action(CaptureAction::Save) => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r * 0.9);
            pb.line_to(cx, cy + r * 0.35);
            pb.move_to(cx - r * 0.45, cy - r * 0.1);
            pb.line_to(cx, cy + r * 0.35);
            pb.line_to(cx + r * 0.45, cy - r * 0.1);
            pb.move_to(cx - r * 0.85, cy + r * 0.55);
            pb.line_to(cx - r * 0.85, cy + r * 0.85);
            pb.line_to(cx + r * 0.85, cy + r * 0.85);
            pb.line_to(cx + r * 0.85, cy + r * 0.55);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Action(CaptureAction::Both) => {
            // Compact clipboard card (top-left) paired with a down-arrow tray (bottom-right).
            if let Some(card) = build_rounded_rect_path(
                cx - r * 0.9,
                cy - r * 0.85,
                r * 1.05,
                r * 1.25,
                1.5 * scale,
            ) {
                pixmap.stroke_path(&card, &paint, &stroke, Transform::identity(), None);
            }
            let ax = cx + r * 0.48;
            let mut pb = PathBuilder::new();
            pb.move_to(ax, cy - r * 0.2);
            pb.line_to(ax, cy + r * 0.55);
            pb.move_to(ax - r * 0.32, cy + r * 0.22);
            pb.line_to(ax, cy + r * 0.55);
            pb.line_to(ax + r * 0.32, cy + r * 0.22);
            pb.move_to(ax - r * 0.48, cy + r * 0.82);
            pb.line_to(ax + r * 0.48, cy + r * 0.82);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Action(CaptureAction::Lens) => {
            if let Some(path) = build_ellipse_path(cx - r * 0.45, cy - r * 0.45, r * 0.9, r * 0.9) {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
            let l = r * 0.45;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r, cy - r + l);
            pb.line_to(cx - r, cy - r);
            pb.line_to(cx - r + l, cy - r);
            pb.move_to(cx + r - l, cy + r);
            pb.line_to(cx + r, cy + r);
            pb.line_to(cx + r, cy + r - l);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Action(CaptureAction::Ai) => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r);
            pb.line_to(cx + r * 0.65, cy);
            pb.line_to(cx, cy + r);
            pb.line_to(cx - r * 0.65, cy);
            pb.close();
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Settings => {
            let ring_r = r * 0.6;
            if let Some(ring) =
                build_ellipse_path(cx - ring_r, cy - ring_r, ring_r * 2.0, ring_r * 2.0)
            {
                pixmap.stroke_path(&ring, &paint, &stroke, Transform::identity(), None);
            }
            let mut pb = PathBuilder::new();
            for i in 0..6 {
                let angle = (i as f32) * std::f32::consts::FRAC_PI_3;
                let (sin_a, cos_a) = angle.sin_cos();
                pb.move_to(cx + cos_a * ring_r, cy + sin_a * ring_r);
                pb.line_to(cx + cos_a * r, cy + sin_a * r);
            }
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ToolbarButtonKind::Close => {
            let d = r * 0.72;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - d, cy - d);
            pb.line_to(cx + d, cy + d);
            pb.move_to(cx + d, cy - d);
            pb.line_to(cx - d, cy + d);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
    }
}

#[cfg(test)]
#[path = "toolbar_test.rs"]
mod tests;
