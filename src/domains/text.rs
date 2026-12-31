use std::borrow::Cow;

pub(super) fn decoded_chars(bytes: &[u8]) -> impl Iterator<Item = char> {
    bytes.utf8_chunks().flat_map(|chunk| {
        chunk
            .valid()
            .chars()
            .chain(std::iter::repeat_n(char::REPLACEMENT_CHARACTER, chunk.invalid().len()))
    })
}

pub(super) fn decoded_text(bytes: &[u8]) -> Cow<'_, str> {
    match str::from_utf8(bytes) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => Cow::Owned(decoded_chars(bytes).collect()),
    }
}

/// A path without its closing slashes, the way pages are recorded.
pub(super) fn trim_path(path: &str) -> &str {
    match path.trim_end_matches('/') {
        "" if !path.is_empty() => "/",
        trimmed => trimmed,
    }
}

/// A path as someone copies it from the address bar, the way pages are recorded.
pub(super) fn stored_path(path: &str) -> String {
    let bytes: Vec<u8> = percent_encoding::percent_decode(path.as_bytes()).collect();
    trim_path(&decoded_text(&bytes)).to_owned()
}

/// One character per input character, so lengths and positions stay comparable.
pub(super) fn lowercase(value: &str) -> String {
    value.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_paths_become_recorded_paths() {
        for (typed, stored) in [
            ("/", "/"),
            ("//", "/"),
            ("/thank-you/", "/thank-you"),
            ("/caf%C3%A9/", "/caf\u{e9}"),
            ("/blog/*", "/blog/*"),
            ("/100%", "/100%"),
            ("", ""),
        ] {
            assert_eq!(stored_path(typed), stored);
        }
    }
}
