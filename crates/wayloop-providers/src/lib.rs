//! Visual search providers and ephemeral loopback browser trampoline for Wayloop.

#![forbid(unsafe_code)]

pub mod error;
pub mod security;

pub use error::{AllowlistHint, ProviderError, ProviderResult};
pub use security::{constant_time_eq, generate_token_hex, validate_target_url};
