//! Visual search providers and ephemeral loopback browser trampoline for Wayloop.

#![forbid(unsafe_code)]

pub mod browser;
pub mod error;
pub mod preprocess;
pub mod security;
pub mod trampoline;

pub use browser::{BoxFuture, BrowserLauncher, LaunchedBrowser, XdgOpenLauncher};
pub use error::{AllowlistHint, ProviderError, ProviderResult};
pub use preprocess::{MAX_DECODED_PIXELS, PreparedImage, prepare_image_for_search};
pub use security::{constant_time_eq, generate_token_hex, validate_target_url};
pub use trampoline::{TrampolineConfig, TrampolineHandle, build_target_url, start_trampoline};
