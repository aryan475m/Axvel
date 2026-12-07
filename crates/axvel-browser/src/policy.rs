//! URL safety policy classification (`localhost` vs. external vs. blocked schemes).

use url::{Host, Url};

use crate::error::BrowserError;

/// Policy classification for a requested browser navigation URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlClassification {
    /// Loopback / local development origin (`localhost`, `127.0.0.1`, `[::1]`, or `about:blank`).
    Local {
        /// Normalized URL string.
        normalized_url: String,
        /// Target host or `"about:blank"`.
        host: String,
    },
    /// Non-localhost external network origin (`https://...`, `http://...`, or opted-in `file://`).
    External {
        /// Normalized URL string.
        normalized_url: String,
        /// Target host (or `"file"` when `allow_file_urls` is enabled).
        host: String,
    },
    /// Disallowed or malformed URL scheme (`javascript:`, `chrome://`, `file://` by default, etc.).
    Blocked {
        /// Human-readable reason the URL is blocked.
        reason: String,
    },
}

/// Normalize a user-typed URL or bare domain (e.g. `google.com` -> `https://google.com`,
/// `localhost:5173` -> `http://localhost:5173`) while leaving explicit schemes untouched.
#[must_use]
pub fn normalize_url(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.eq_ignore_ascii_case("about:blank") {
        return "about:blank".to_owned();
    }
    if trimmed.contains("://") {
        return trimmed.to_owned();
    }

    let lower = trimmed.to_ascii_lowercase();
    for scheme in [
        "javascript:",
        "data:",
        "about:",
        "vbscript:",
        "mailto:",
        "blob:",
        "view-source:",
    ] {
        if lower.starts_with(scheme) {
            return trimmed.to_owned();
        }
    }

    if trimmed.chars().any(char::is_whitespace) {
        return trimmed.to_owned();
    }

    let authority = trimmed.split(['/', '?', '#']).next().unwrap_or(trimmed);
    if authority.starts_with('[') {
        let lower_auth = authority.to_ascii_lowercase();
        let is_ipv6_loopback = lower_auth == "[::1]"
            || lower_auth
                .strip_prefix("[::1]:")
                .is_some_and(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()));
        if is_ipv6_loopback {
            return format!("http://{trimmed}");
        }
        return trimmed.to_owned();
    }

    let (host, maybe_port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(port) = maybe_port
        && (port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()))
    {
        return trimmed.to_owned();
    }

    let host_lower = host.to_ascii_lowercase();
    if host_lower == "localhost"
        || host_lower.ends_with(".localhost")
        || host_lower == "127.0.0.1"
        || host_lower == "0.0.0.0"
    {
        return format!("http://{trimmed}");
    }

    if !host.is_empty() && host.contains('.') && !host.starts_with('.') && !host.ends_with('.') {
        return format!("https://{trimmed}");
    }

    trimmed.to_owned()
}

/// Classify `raw_url` into [`UrlClassification::Local`], [`UrlClassification::External`],
/// or [`UrlClassification::Blocked`].
#[must_use]
pub fn classify_url(raw_url: &str, allow_file_urls: bool) -> UrlClassification {
    let normalized = normalize_url(raw_url);
    let trimmed = normalized.as_str();
    if trimmed.is_empty() {
        return UrlClassification::Blocked {
            reason: "URL cannot be empty".to_owned(),
        };
    }

    if trimmed.eq_ignore_ascii_case("about:blank") {
        return UrlClassification::Local {
            normalized_url: "about:blank".to_owned(),
            host: "about:blank".to_owned(),
        };
    }

    let parsed = match Url::parse(trimmed) {
        Ok(u) => u,
        Err(err) => {
            return UrlClassification::Blocked {
                reason: format!("invalid URL: {err}"),
            };
        }
    };

    let scheme = parsed.scheme().to_ascii_lowercase();
    match scheme.as_str() {
        "http" | "https" => {
            let Some(host) = parsed.host() else {
                return UrlClassification::Blocked {
                    reason: "URL is missing a host".to_owned(),
                };
            };

            let is_loopback = match host {
                Host::Domain(domain) => {
                    domain.eq_ignore_ascii_case("localhost")
                        || domain.to_ascii_lowercase().ends_with(".localhost")
                }
                Host::Ipv4(ip) => ip.is_loopback(),
                Host::Ipv6(ip) => ip.is_loopback(),
            };

            let host_str = match host {
                Host::Domain(d) => d.to_ascii_lowercase(),
                Host::Ipv4(ip) => ip.to_string(),
                Host::Ipv6(ip) => format!("[{ip}]"),
            };

            if is_loopback {
                UrlClassification::Local {
                    normalized_url: parsed.to_string(),
                    host: host_str,
                }
            } else {
                UrlClassification::External {
                    normalized_url: parsed.to_string(),
                    host: host_str,
                }
            }
        }
        "file" => {
            if allow_file_urls {
                UrlClassification::External {
                    normalized_url: parsed.to_string(),
                    host: "file".to_owned(),
                }
            } else {
                UrlClassification::Blocked {
                    reason:
                        "`file://` URLs are blocked by default; enable `[browser] allow_file_urls = true` in config.toml if needed"
                            .to_owned(),
                }
            }
        }
        other => UrlClassification::Blocked {
            reason: format!("scheme '{other}:' is blocked for safety"),
        },
    }
}

/// Validate that `raw_url` is not blocked by scheme policy, returning its classification.
pub fn validate_allowed_scheme(
    raw_url: &str,
    allow_file_urls: bool,
) -> Result<UrlClassification, BrowserError> {
    match classify_url(raw_url, allow_file_urls) {
        UrlClassification::Blocked { reason } => Err(BrowserError::UrlBlocked {
            url: raw_url.to_owned(),
            reason,
        }),
        allowed => Ok(allowed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_loopback_external_and_blocked_urls() {
        assert!(matches!(
            classify_url("http://localhost:3000/app", false),
            UrlClassification::Local { ref host, .. } if host == "localhost"
        ));
        assert!(matches!(
            classify_url("http://127.0.0.1:8080/health", false),
            UrlClassification::Local { ref host, .. } if host == "127.0.0.1"
        ));
        assert!(matches!(
            classify_url("http://[::1]:5173/", false),
            UrlClassification::Local { ref host, .. } if host == "[::1]"
        ));
        assert!(matches!(
            classify_url("about:blank", false),
            UrlClassification::Local { .. }
        ));

        assert!(matches!(
            classify_url("https://example.com/docs", false),
            UrlClassification::External { ref host, .. } if host == "example.com"
        ));
        assert!(matches!(
            classify_url("http://example.com/", false),
            UrlClassification::External { ref host, .. } if host == "example.com"
        ));

        assert!(matches!(
            classify_url("javascript:alert(1)", false),
            UrlClassification::Blocked { .. }
        ));
        assert!(matches!(
            classify_url("chrome://settings", false),
            UrlClassification::Blocked { .. }
        ));
        assert!(matches!(
            classify_url("data:text/html,<h1>hi</h1>", false),
            UrlClassification::Blocked { .. }
        ));
        assert!(matches!(
            classify_url("file:///etc/passwd", false),
            UrlClassification::Blocked { .. }
        ));
        assert!(matches!(
            classify_url("file:///tmp/fixture.html", true),
            UrlClassification::External { ref host, .. } if host == "file"
        ));
    }

    #[test]
    fn normalizes_bare_domains_and_loopback_addresses() {
        assert_eq!(normalize_url("google.com"), "https://google.com");
        assert_eq!(normalize_url("docs.rs/tokio"), "https://docs.rs/tokio");
        assert_eq!(normalize_url("localhost:5173"), "http://localhost:5173");
        assert_eq!(
            normalize_url("127.0.0.1:3000/app"),
            "http://127.0.0.1:3000/app"
        );
        assert_eq!(normalize_url("[::1]:5173"), "http://[::1]:5173");

        assert!(matches!(
            classify_url("google.com", false),
            UrlClassification::External { ref normalized_url, ref host }
                if normalized_url == "https://google.com/" && host == "google.com"
        ));
        assert!(matches!(
            classify_url("example.com:8080/api", false),
            UrlClassification::External { ref normalized_url, ref host }
                if normalized_url == "https://example.com:8080/api" && host == "example.com"
        ));
        assert!(matches!(
            classify_url("localhost:5173", false),
            UrlClassification::Local { ref normalized_url, ref host }
                if normalized_url == "http://localhost:5173/" && host == "localhost"
        ));
        assert!(matches!(
            classify_url("127.0.0.1:3000/app", false),
            UrlClassification::Local { ref host, .. } if host == "127.0.0.1"
        ));
        assert!(matches!(
            classify_url("[::1]:5173", false),
            UrlClassification::Local { ref host, .. } if host == "[::1]"
        ));
        assert!(matches!(
            classify_url("javascript:alert(1)", false),
            UrlClassification::Blocked { .. }
        ));
    }
}
