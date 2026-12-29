//! Shared types, constants, labels, and state helpers for the floating toolbar.

use crate::motion::SwitchId;
use wayloop_core::{
    CaptureAction, CaptureMode, Config, LanguagePreference, MaterialPalette, Messages,
    MotionScheme, ThemePreset, ToolbarPosition, ToolbarPreset, VisualSearchEngine, WheelMode,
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
pub const ALL_CAPTURE_ACTIONS: [CaptureAction; 6] = [
    CaptureAction::Copy,
    CaptureAction::Save,
    CaptureAction::Both,
    CaptureAction::Ocr,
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
pub(super) const BTN_HEIGHT: f32 = 36.0;
pub(super) const ICON_BTN_WIDTH: f32 = 36.0;
pub(super) const CAPSULE_PAD: f32 = 6.0;
pub(super) const CAPSULE_HEIGHT: f32 = BTN_HEIGHT + CAPSULE_PAD * 2.0;
pub(super) const COMPANION_GAP: f32 = 8.0;
pub(super) const BTN_GAP: f32 = 4.0;
pub(super) const SEP_SPACE: f32 = 12.0;

pub(super) const BASE_SETTINGS_WIDTH: f32 = 384.0;
pub(super) const SETTINGS_PAD: f32 = 12.0;
pub(super) const SETTINGS_GAP: f32 = 10.0;
pub(super) const CARD_GAP: f32 = 3.0;
pub(super) const GROUP_GAP: f32 = 8.0;
pub(super) const BASE_ROW_H: f32 = 32.0;
pub(super) const BASE_SLIDER_ROW_H: f32 = 44.0;
pub(super) const OUTER_CARD_R: f32 = 16.0;
pub(super) const INNER_CARD_R: f32 = 5.0;

/// Returns `(base_font_px, ui_scale)` derived from `cfg.theme.font_size` (`11..=18`).
pub(super) fn font_metrics_scale(font_size: u32) -> (f32, f32) {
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
    pub(super) fn radii(self) -> (f32, f32) {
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

/// Interactive actions dispatched from controls inside the 5-tab settings sheet.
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
    /// Toggles OCR Cyrillic/Latin homoglyph normalization.
    ToggleOcrFixHomoglyphs,
    /// Toggles desktop notification on save.
    ToggleNotifySave,
    /// Toggles desktop notification on copy.
    ToggleNotifyCopy,
    /// Toggles desktop notification on error.
    ToggleNotifyError,
    /// Toggles desktop notification on OCR completion.
    ToggleNotifyOcr,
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

/// Live settings snapshot used to lay out the 5-tab `⚙` settings sheet.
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
        CaptureAction::Ocr => messages.action_ocr,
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
