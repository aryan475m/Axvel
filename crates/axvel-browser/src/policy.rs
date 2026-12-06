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

/// Classify `raw_url` into [`UrlClassification::Local`], [`UrlClassification::External`],
/// or [`UrlClassification::Blocked`].
#[must_use]
pub fn classify_url(raw_url: &str, allow_file_urls: bool) -> UrlClassification {
    let trimmed = raw_url.trim();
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
}
