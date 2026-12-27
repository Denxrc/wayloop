//! Core library of the Wayloop monolith.
//!
//! Contains foundational data types, configuration, IPC protocol definitions,
//! geometry calculations, and atomic storage utilities.

#![forbid(unsafe_code)]

pub mod config;
pub mod error;
pub mod geometry;
pub mod i18n;
pub mod ipc;
pub mod storage;
pub mod theme;

pub use config::{
    CaptureAction, CaptureMode, ClipboardConfig, Config, ConfigInitOutcome, GeneralConfig,
    GoogleLensConfig, LanguagePreference, NotificationsConfig, ProvidersConfig, ResolvedLanguage,
    ResultWindowConfig, SecurityConfig, SelectionConfig, StorageConfig, ThemeConfig, ToolbarConfig,
    ToolbarPosition, ToolbarPreset, VisualSearchEngine, WheelMode, default_config_template,
    ensure_default_config_exists, write_default_config,
};
pub use error::{CoreError, CoreResult};
pub use geometry::{
    CropRect, Dimensions, Point, bounding_box_from_points, compute_toolbar_position,
};
pub use i18n::{Messages, RU_ROOT_HELP_TEMPLATE, RU_SUBCOMMAND_HELP_TEMPLATE, get_messages};
pub use ipc::{
    ClipEntryKind, ClipEntryMeta, DEFAULT_MAX_IPC_PAYLOAD_BYTES, DEFAULT_SYNC_BINARY_TIMEOUT,
    DEFAULT_SYNC_IPC_TIMEOUT, DaemonStatus, FRAME_HEADER_LEN, IpcMessage, IpcResponse, PNG_MAGIC,
    decode_ipc_frame, decode_ipc_payload, default_lock_path, default_socket_path, encode_ipc_frame,
    exchange_ipc_sync, fetch_clip_preview_sync, get_runtime_dir, is_valid_png_header,
    send_ipc_crop_sync, send_ipc_request_sync,
};
pub use storage::{
    SimpleDateTime, resolve_unique_target_path, sanitize_filename, save_image_atomically,
};
pub use theme::{
    MaterialPalette, MotionScheme, ResolvedTheme, Rgba, ThemePreset, derive_m3_palette_from_seed,
    format_hex_rgb, format_hex_rgba, load_termonet_palette, parse_hex_color,
    resolve_colors_file_path, resolve_theme,
};
