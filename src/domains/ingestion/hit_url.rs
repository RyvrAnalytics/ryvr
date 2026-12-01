use std::borrow::Cow;
use std::collections::HashMap;

use percent_encoding::percent_decode;

use crate::domains::lowercase;

#[derive(Debug, PartialEq, Eq)]
pub struct UrlParts<'a> {
    pub scheme: String,
    pub host: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    pub fragment: &'a str,
}

// Trackers can send malformed percent escapes and nonstandard schemes.
pub fn split_url(raw: &str) -> Option<UrlParts<'_>> {
    let (scheme, rest) = raw.split_once("://")?;
    if scheme.is_empty() || scheme.contains(['/', '?', '#', ' ']) {
        return None;
    }
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = if authority.starts_with('[') {
        authority.find(']').map_or(authority, |i| &authority[..=i])
    } else {
        authority.split_once(':').map_or(authority, |(host, _)| host)
    };
    (!host.is_empty()).then(|| UrlParts {
        scheme: lowercase(scheme),
        host,
        path,
        query,
        fragment,
    })
}

/// Percent-encoded query names and values may contain arbitrary bytes.
pub type Query = HashMap<Vec<u8>, Vec<u8>>;

fn query_component(raw: &str) -> Vec<u8> {
    let raw = if raw.contains('+') {
        Cow::Owned(raw.replace('+', " "))
    } else {
        Cow::Borrowed(raw)
    };
    percent_decode(raw.as_bytes()).collect()
}

pub fn parse_query(raw: &str) -> Query {
    let mut query = Query::new();
    for pair in raw.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let mut name = query_component(name);
        if name.is_empty() || name.contains(&b'[') {
            continue;
        }
        for byte in &mut name {
            if matches!(*byte, b'.' | b' ') {
                *byte = b'_';
            }
        }
        query.insert(name, query_component(value));
    }
    query
}

pub(super) fn truncate(s: &str, limit: usize) -> &str {
    if s.len() > limit
        && let Some((end, _)) = s.char_indices().nth(limit)
    {
        return &s[..end];
    }
    s
}

fn trim_slashes(path: &mut Vec<u8>) {
    while path.last() == Some(&b'/') {
        path.pop();
    }
}

pub fn page_path(parts: &UrlParts<'_>, hash_routing: bool) -> String {
    let mut path = vec![b'/'];
    path.extend(percent_decode(parts.path.trim_start_matches('/').as_bytes()));
    if hash_routing && parts.fragment.starts_with('/') {
        trim_slashes(&mut path);
        path.extend_from_slice(parts.fragment.as_bytes());
    }
    if path.len() > 1 {
        trim_slashes(&mut path);
    }
    // Each uninterrupted run of invalid bytes becomes one replacement character.
    let mut text = String::with_capacity(path.len());
    let mut invalid = false;
    for chunk in path.utf8_chunks() {
        text.push_str(chunk.valid());
        if !chunk.invalid().is_empty() && (!invalid || !chunk.valid().is_empty()) {
            text.push(char::REPLACEMENT_CHARACTER);
        }
        invalid = !chunk.invalid().is_empty();
    }
    text.truncate(truncate(&text, 1024).len());
    text
}
