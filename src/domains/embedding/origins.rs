//! Origin patterns are https://host[:port], https://*.host[:port] (any subdomain, not the bare host),
//! and plain-HTTP loopback for development. There are no paths and no "*" on its own.

use std::sync::LazyLock;

use regex::Regex;

static ORIGIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^https://(\*\.)?((?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z0-9-]{2,63}|localhost)(?::([0-9]{1,5}))?$",
    )
    .expect("constant origin pattern")
});
static LOOPBACK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^http://(?:localhost|127\.0\.0\.1)(?::([0-9]{1,5}))?$").expect("constant loopback pattern")
});

/// The pattern in its one spelling, or nothing when it is not acceptable.
pub fn normalize(value: &str) -> Option<String> {
    let lower = value.trim().to_lowercase();
    let origin = lower.trim_end_matches('/');
    if origin.len() > 255 {
        return None;
    }
    let port = if let Some(found) = LOOPBACK.captures(origin) {
        found.get(1)
    } else {
        let found = ORIGIN.captures(origin)?;
        if found.get(1).is_some() && !found.get(2)?.as_str().contains('.') {
            return None;
        }
        found.get(3)
    };
    let valid = port.is_none_or(|p| p.as_str().parse::<u16>().is_ok_and(|n| n > 0));
    valid.then(|| origin.to_owned())
}

fn matches(origin: &str, pattern: &str) -> bool {
    let origin = origin.to_lowercase();
    let Some((scheme, rest)) = pattern.split_once("://*.") else {
        return origin == pattern;
    };
    origin
        .strip_prefix(scheme)
        .and_then(|o| o.strip_prefix("://"))
        .and_then(|host| host.strip_suffix(rest))
        .and_then(|host| host.strip_suffix('.'))
        .is_some_and(|sub| {
            !sub.is_empty()
                && sub
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
        })
}

pub fn matches_any(origin: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|p| matches(origin, p))
}

/// Whether a token's origin is inside a key's. A wildcard is only covered by the same or a broader
/// wildcard.
pub fn covers(key_patterns: &[String], claimed: &str) -> bool {
    if key_patterns.iter().any(|p| p == claimed) {
        return true;
    }
    let Some((scheme, rest)) = claimed.split_once("://*.") else {
        return matches_any(claimed, key_patterns);
    };
    key_patterns.iter().any(|p| {
        p.split_once("://*.")
            .filter(|(s, _)| *s == scheme)
            .and_then(|(_, broader)| rest.strip_suffix(broader))
            .is_some_and(|inside| inside.ends_with('.'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_have_one_spelling() {
        for (value, want) in [
            ("https://App.Example.com/", Some("https://app.example.com")),
            ("https://*.example.com", Some("https://*.example.com")),
            ("http://localhost:3000", Some("http://localhost:3000")),
            ("https://example.com:8443", Some("https://example.com:8443")),
            ("http://example.com", None),
            ("*", None),
            ("https://*", None),
            ("https://*.com", None),
            ("https://*.localhost", None),
            ("https://example.com/path", None),
            ("https://example.com:99999", None),
            ("https://example.com:0", None),
            ("https://example.com\n", Some("https://example.com")),
            ("https://example.com\nhttps://evil.example", None),
            ("https://example.com; script-src *", None),
            ("javascript:alert(1)", None),
        ] {
            assert_eq!(normalize(value).as_deref(), want, "{value:?}");
        }
    }

    #[test]
    fn wildcards_match_subdomains_only() {
        for (origin, pattern, want) in [
            ("https://a.example.com", "https://*.example.com", true),
            ("https://a.b.example.com", "https://*.example.com", true),
            ("https://A.example.com", "https://*.example.com", true),
            ("https://example.com", "https://*.example.com", false),
            ("https://evilexample.com", "https://*.example.com", false),
            ("https://x@a.example.com", "https://*.example.com", false),
            ("http://a.example.com", "https://*.example.com", false),
            ("https://a.example.com:8443", "https://*.example.com", false),
        ] {
            assert_eq!(matches(origin, pattern), want, "{origin} {pattern}");
        }
        assert!(!covers(&["https://*.a.example.com".into()], "https://*.example.com"));
        assert!(!covers(&["https://*.example.com".into()], "https://*.evilexample.com"));
        assert!(!covers(&["https://*.example.com".into()], "http://*.a.example.com"));
        assert!(covers(&["https://*.example.com".into()], "https://*.a.example.com"));
        assert!(covers(&["https://*.example.com".into()], "https://a.example.com"));
    }
}
