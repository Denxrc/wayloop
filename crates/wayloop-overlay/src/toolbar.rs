//! Material 3 Expressive (Android 16) floating toolbar, companion FAB pill,
//! interactive sliders, spring-animated switches, and 5-tab settings sheet.

mod draw_capsule;
mod draw_settings;
mod icons;
mod layout;
mod types;

pub use draw_capsule::{
    draw_toolbar_capsule, draw_toolbar_capsule_mut, draw_tooltip, draw_tooltip_mut,
};
pub use draw_settings::{draw_settings_panel, draw_settings_panel_mut};
pub use layout::compute_toolbar_layout;
pub use types::{
    ALL_CAPTURE_ACTIONS, ALL_CAPTURE_MODES, CardGroupShape, ControlVisual, DecorationKind,
    EditableField, FILENAME_PRESETS, FONT_PRESETS, SAVE_DIR_PRESETS, SettingsAction,
    SettingsControl, SettingsDecoration, SettingsSnapshot, SettingsTab, SliderKind, ToolbarButton,
    ToolbarButtonKind, ToolbarLayout, ToolbarTheme, UiRect, WheelTarget, action_label,
    action_label_for_engine, cycle_action, cycle_mode, ensure_engine_host_allowed, language_label,
    mode_label, motion_label, next_toolbar_position, position_label, resolve_wheel_target,
    search_engine_label, toggle_action_in_list, toggle_mode_in_list, wheel_mode_label,
};

#[cfg(test)]
#[path = "toolbar_test.rs"]
mod tests;
