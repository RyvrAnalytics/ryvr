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

/// One character per input character, so lengths and positions stay comparable.
pub(super) fn lowercase(value: &str) -> String {
    value.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}
