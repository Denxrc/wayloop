//! Unit tests for `wayloop_providers::security`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::error::{AllowlistHint, ProviderError};

#[test]
fn test_validate_target_url_allows_exact_normalized_host() {
    let allowed = vec!["WWW.GOOGLE.COM.".to_string()];
    let url = validate_target_url("https://www.google.com/searchbyimage/upload", &allowed)
        .expect("normalized exact host must pass");
    assert_eq!(url.host_str(), Some("www.google.com"));
}

#[test]
fn test_validate_target_url_rejects_non_https_and_userinfo() {
    let allowed = vec!["www.google.com".to_string()];
    for bad in [
        "http://www.google.com/searchbyimage/upload",
        "javascript:alert(1)",
        "https://user:pass@www.google.com/searchbyimage/upload",
        "https://user@www.google.com/searchbyimage/upload",
    ] {
        let err = validate_target_url(bad, &allowed).expect_err("must reject unsafe URL");
        assert!(matches!(err, ProviderError::DisallowedTargetUrl { .. }));
    }
}

#[test]
fn test_validate_target_url_rejects_suffix_and_prefix_spoofing() {
    let allowed = vec!["www.google.com".to_string()];
    for spoofed in [
        "https://evil-www.google.com/searchbyimage/upload",
        "https://www.google.com.evil.com/searchbyimage/upload",
    ] {
        let err = validate_target_url(spoofed, &allowed).expect_err("must reject spoofed host");
        assert!(matches!(err, ProviderError::DisallowedTargetUrl { .. }));
    }
}

#[test]
fn test_validate_target_url_hint_bare_hostname_required() {
    let allowed = vec!["https://www.google.com/searchbyimage/upload".to_string()];
    let err = validate_target_url("https://www.google.com/searchbyimage/upload", &allowed)
        .expect_err("URL in allowlist must be rejected with hint");
    assert_eq!(
        err_hint(&err),
        Some(&AllowlistHint::BareHostnameRequired {
            offending_entry: "https://www.google.com/searchbyimage/upload".to_string(),
            expected_host: "www.google.com".to_string(),
        })
    );
}

#[test]
fn test_validate_target_url_hint_missing_www_prefix() {
    let google_err = validate_target_url(
        "https://www.google.com/searchbyimage/upload",
        &["google.com".to_string()],
    )
    .expect_err("bare google.com must fail");
    assert_eq!(
        err_hint(&google_err),
        Some(&AllowlistHint::MissingWwwPrefix {
            expected_host: "www.google.com".to_string(),
        })
    );

    let bing_err = validate_target_url(
        "https://www.bing.com/images/search?view=detailv2&iss=sbiupload&FORM=SBIIDP",
        &["bing.com".to_string()],
    )
    .expect_err("bare bing.com must fail");
    assert_eq!(
        err_hint(&bing_err),
        Some(&AllowlistHint::MissingWwwPrefix {
            expected_host: "www.bing.com".to_string(),
        })
    );
}

#[test]
fn test_validate_target_url_hint_add_exact_host() {
    let err = validate_target_url(
        "https://www.bing.com/images/search",
        &["lens.google.com".to_string()],
    )
    .expect_err("missing host must fail");
    assert_eq!(
        err_hint(&err),
        Some(&AllowlistHint::AddExactHost {
            expected_host: "www.bing.com".to_string(),
        })
    );
}

#[test]
fn test_validate_target_url_prioritizes_matching_malformed_entry_over_unrelated() {
    let allowed = vec![
        "https://www.google.com/searchbyimage/upload".to_string(),
        "https://www.bing.com/images/search".to_string(),
    ];
    let err = validate_target_url("https://www.bing.com/images/search", &allowed)
        .expect_err("must reject URL in allowlist");
    assert_eq!(
        err_hint(&err),
        Some(&AllowlistHint::BareHostnameRequired {
            offending_entry: "https://www.bing.com/images/search".to_string(),
            expected_host: "www.bing.com".to_string(),
        })
    );
}

#[test]
fn test_validate_target_url_prioritizes_missing_www_over_unrelated_malformed_entry() {
    let allowed = vec![
        "https://www.google.com/searchbyimage/upload".to_string(),
        "bing.com".to_string(),
    ];
    let err = validate_target_url("https://www.bing.com/images/search", &allowed)
        .expect_err("must reject bare bing.com");
    assert_eq!(
        err_hint(&err),
        Some(&AllowlistHint::MissingWwwPrefix {
            expected_host: "www.bing.com".to_string(),
        })
    );
}

#[test]
fn test_validate_target_url_matches_bare_host_with_path_or_scheme() {
    let allowed = vec![
        "https://example.com/x".to_string(),
        "bing.com/images/search".to_string(),
    ];
    let err = validate_target_url("https://www.bing.com/images/search", &allowed)
        .expect_err("must reject path-bearing entry");
    assert_eq!(
        err_hint(&err),
        Some(&AllowlistHint::BareHostnameRequired {
            offending_entry: "bing.com/images/search".to_string(),
            expected_host: "www.bing.com".to_string(),
        })
    );
}

#[test]
fn test_generate_token_hex_length_uniqueness_and_charset() {
    let t1 = generate_token_hex().expect("token 1");
    let t2 = generate_token_hex().expect("token 2");
    assert_eq!(t1.len(), 32);
    assert_eq!(t2.len(), 32);
    assert_ne!(t1, t2);
    assert!(
        t1.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
}

#[test]
fn test_constant_time_eq() {
    assert!(constant_time_eq(b"abcdef0123", b"abcdef0123"));
    assert!(!constant_time_eq(b"abcdef0123", b"abcdef0124"));
    assert!(!constant_time_eq(b"short", b"longer"));
    assert!(constant_time_eq(b"", b""));
}

fn err_hint(err: &ProviderError) -> Option<&AllowlistHint> {
    match err {
        ProviderError::DisallowedTargetUrl { hint, .. } => hint.as_ref(),
        _ => None,
    }
}
