//! Unit tests for `wayloop_providers::error`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn test_provider_error_display_contains_context() {
    let disallowed = ProviderError::DisallowedTargetUrl {
        url: "https://www.bing.com/images/search".to_string(),
        reason: "host not in allowlist".to_string(),
        hint: Some(AllowlistHint::MissingWwwPrefix {
            expected_host: "www.bing.com".to_string(),
        }),
    };
    let rendered = disallowed.to_string();
    assert!(rendered.contains("www.bing.com"));
    assert!(rendered.contains("host not in allowlist"));

    let launch = ProviderError::BrowserLaunchFailed {
        command: "xdg-open".to_string(),
        exit_code: Some(3),
        reason: "exit status 3".to_string(),
    };
    assert!(launch.to_string().contains("xdg-open"));
    assert!(launch.to_string().contains("exit status 3"));

    let timeout = ProviderError::Timeout { timeout_secs: 12 };
    assert!(timeout.to_string().contains("12"));
}
