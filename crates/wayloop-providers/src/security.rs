//! URL validation, allowlist diagnostics, CSPRNG token generation, and constant-time comparison.

use crate::error::{AllowlistHint, ProviderError, ProviderResult};
use std::fs::File;
use std::io::Read;
use url::Url;

const TOKEN_BYTES: usize = 16;

/// Validates that `raw_url` is an HTTPS URL without embedded userinfo whose normalized
/// bare hostname matches an entry in `allowed_domains` exactly.
pub fn validate_target_url(raw_url: &str, allowed_domains: &[String]) -> ProviderResult<Url> {
    let parsed = Url::parse(raw_url).map_err(|err| ProviderError::DisallowedTargetUrl {
        url: raw_url.to_string(),
        reason: format!("invalid URL syntax: {err}"),
        hint: None,
    })?;

    if parsed.scheme() != "https" {
        return Err(ProviderError::DisallowedTargetUrl {
            url: raw_url.to_string(),
            reason: format!(
                "scheme '{}' is not allowed (HTTPS required)",
                parsed.scheme()
            ),
            hint: None,
        });
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ProviderError::DisallowedTargetUrl {
            url: raw_url.to_string(),
            reason: "embedded URL credentials are not allowed".to_string(),
            hint: None,
        });
    }

    let Some(raw_host) = parsed.host_str() else {
        return Err(ProviderError::DisallowedTargetUrl {
            url: raw_url.to_string(),
            reason: "URL is missing a host".to_string(),
            hint: None,
        });
    };

    let host = normalize_host(raw_host);
    let exact_match = allowed_domains
        .iter()
        .map(|entry| normalize_host(entry))
        .any(|normalized| !normalized.is_empty() && normalized == host);

    if exact_match {
        return Ok(parsed);
    }

    let hint = diagnose_allowlist_mismatch(&host, allowed_domains);
    Err(ProviderError::DisallowedTargetUrl {
        url: raw_url.to_string(),
        reason: format!("host '{host}' is not in allowed_domains"),
        hint: Some(hint),
    })
}

/// Generates a 128-bit cryptographically random lowercase hexadecimal session token.
pub fn generate_token_hex() -> ProviderResult<String> {
    let mut bytes = [0u8; TOKEN_BYTES];
    let mut urandom = File::open("/dev/urandom")
        .map_err(|err| ProviderError::TokenGeneration(format!("opening /dev/urandom: {err}")))?;
    urandom
        .read_exact(&mut bytes)
        .map_err(|err| ProviderError::TokenGeneration(format!("reading /dev/urandom: {err}")))?;

    let mut hex = String::with_capacity(TOKEN_BYTES * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Compares two byte slices in constant time with respect to their content.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff = a.len() ^ b.len();
    for idx in 0..max_len {
        let ab = a.get(idx).copied().unwrap_or(0);
        let bb = b.get(idx).copied().unwrap_or(0);
        diff |= usize::from(ab ^ bb);
    }
    diff == 0
}

fn normalize_host(raw: &str) -> String {
    raw.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn entry_references_host(trimmed: &str, expected_host: &str, without_www: Option<&str>) -> bool {
    let parsed = if trimmed.contains("://") {
        Url::parse(trimmed)
    } else {
        Url::parse(&format!("https://{trimmed}"))
    };
    let Ok(parsed) = parsed else {
        return false;
    };
    let Some(h) = parsed.host_str() else {
        return false;
    };
    let norm = normalize_host(h);
    norm == expected_host || without_www.is_some_and(|bare| norm == bare)
}

fn diagnose_allowlist_mismatch(expected_host: &str, allowed_domains: &[String]) -> AllowlistHint {
    let without_www = expected_host.strip_prefix("www.");

    for entry in allowed_domains {
        let trimmed = entry.trim();
        if (trimmed.contains("://") || trimmed.contains('/'))
            && entry_references_host(trimmed, expected_host, without_www)
        {
            return AllowlistHint::BareHostnameRequired {
                offending_entry: trimmed.to_string(),
                expected_host: expected_host.to_string(),
            };
        }
    }

    if let Some(bare) = without_www {
        let has_bare = allowed_domains
            .iter()
            .map(|entry| normalize_host(entry))
            .any(|normalized| normalized == bare);
        if has_bare {
            return AllowlistHint::MissingWwwPrefix {
                expected_host: expected_host.to_string(),
            };
        }
    }

    for entry in allowed_domains {
        let trimmed = entry.trim();
        if trimmed.contains("://") || trimmed.contains('/') {
            return AllowlistHint::BareHostnameRequired {
                offending_entry: trimmed.to_string(),
                expected_host: expected_host.to_string(),
            };
        }
    }

    AllowlistHint::AddExactHost {
        expected_host: expected_host.to_string(),
    }
}

#[cfg(test)]
#[path = "security_test.rs"]
mod tests;
