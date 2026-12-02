//! Translations. `lang/<locale>.json` maps each English text to its translation, and a text with no
//! translation stays in English. Placeholders look like `:name`.

use std::collections::HashMap;
use std::sync::LazyLock;

use laravel::config::Section;
use laravel::context::{self, Context};

/// The shipped languages, English first. docs/translations.md says how to add one.
const SHIPPED: [(&str, &str); 4] = [
    ("en", include_str!("../../lang/en.json")),
    ("fr", include_str!("../../lang/fr.json")),
    ("de", include_str!("../../lang/de.json")),
    ("es", include_str!("../../lang/es.json")),
];

const KEY: &str = "locale";

#[derive(Clone, Section)]
pub struct Lang {
    /// The language of people who chose none and whose browser asks for none that RYVR has.
    #[env("APP_LOCALE", default = "en")]
    pub default: String,
}

pub type Strings = HashMap<String, String>;

static STRINGS: LazyLock<HashMap<&'static str, Strings>> = LazyLock::new(|| {
    // The tests read every file, so a broken one cannot ship; it would only show English.
    SHIPPED
        .iter()
        .map(|(locale, json)| (*locale, serde_json::from_str(json).unwrap_or_default()))
        .collect()
});

/// The shipped locales, English first.
pub fn locales() -> impl Iterator<Item = &'static str> {
    SHIPPED.iter().map(|(locale, _)| *locale)
}

/// The shipped locale a language tag names: `fr`, `fr-CA` and `FR_ca` are all French.
pub fn supported(tag: &str) -> Option<&'static str> {
    let language = tag.trim().split(['-', '_']).next()?.to_ascii_lowercase();
    locales().find(|locale| *locale == language)
}

/// The shipped locale an Accept-Language header prefers, if any.
pub fn negotiate(header: &str) -> Option<&'static str> {
    let mut ranked: Vec<(f32, usize, &'static str)> = header
        .split(',')
        .enumerate()
        .filter_map(|(order, part)| {
            let mut pieces = part.split(';');
            let locale = supported(pieces.next()?)?;
            let quality = pieces
                .filter_map(|piece| piece.trim().strip_prefix("q="))
                .find_map(|q| q.trim().parse::<f32>().ok())
                .unwrap_or(1.0);
            (quality > 0.0).then_some((quality, order, locale))
        })
        .collect();
    // The highest quality wins; among equals, the one listed first.
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    ranked.first().map(|(_, _, locale)| *locale)
}

/// The install's default locale.
pub fn fallback() -> &'static str {
    Context::current()
        .and_then(|_| supported(&laravel::config().section::<Lang>().default))
        .unwrap_or("en")
}

/// The locale of the work at hand: the request's, or the install's default.
pub fn current() -> &'static str {
    Context::current()
        .and_then(|_| context::get_hidden::<String>(KEY))
        .and_then(|locale| supported(&locale))
        .unwrap_or_else(fallback)
}

/// Sets the locale for the rest of the request.
pub fn set(locale: &'static str) {
    context::add_hidden(KEY, locale);
}

/// The strings of a locale, for the pages.
pub fn strings(locale: &str) -> &'static Strings {
    static EMPTY: LazyLock<Strings> = LazyLock::new(Strings::new);
    STRINGS.get(locale).unwrap_or(&EMPTY)
}

/// Marks a text for translation where it is defined; whoever shows it calls [`t`].
pub const fn translatable(key: &'static str) -> &'static str {
    key
}

/// Translates a text into the current locale.
pub fn t(key: &str) -> String {
    t_in(current(), key, &[])
}

/// Translates a text into the current locale and fills in its placeholders.
pub fn tr(key: &str, replace: &[(&str, &str)]) -> String {
    t_in(current(), key, replace)
}

/// Translates a text into a given locale, falling back to English.
pub fn t_in(locale: &str, key: &str, replace: &[(&str, &str)]) -> String {
    let text = strings(locale)
        .get(key)
        .or_else(|| strings("en").get(key))
        .filter(|text| !text.is_empty())
        .map_or(key, String::as_str);
    fill(text, replace)
}

/// Replaces `:name` with its value. Unknown names and values that hold placeholders stay as they are.
fn fill(text: &str, replace: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(':') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        match replace.iter().find(|(name, _)| end > 0 && *name == &after[..end]) {
            Some((_, value)) => {
                out.push_str(value);
                rest = &after[end..];
            }
            None => {
                out.push(':');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_filled_once() {
        let replace = [("count", "3"), ("count_all", ":count"), ("name", "Ada")];
        assert_eq!(fill(":count of :count_all, :name:", &replace), "3 of :count, Ada:");
        assert_eq!(fill("10:30 at https://x", &replace), "10:30 at https://x");
    }

    #[test]
    fn tags_and_headers_choose_a_shipped_locale() {
        assert_eq!(supported("fr-CA"), Some("fr"));
        assert_eq!(supported("DE_at"), Some("de"));
        assert_eq!(supported("pt-BR"), None);
        assert_eq!(negotiate("pt-BR,es;q=0.8,fr;q=0.9"), Some("fr"));
        assert_eq!(negotiate("de;q=0.5, es;q=0.5"), Some("de"));
        assert_eq!(negotiate("fr;q=0, *"), None);
        assert_eq!(negotiate(""), None);
    }

    #[test]
    fn missing_texts_stay_in_english() {
        assert_eq!(t_in("fr", "No such text :x", &[("x", "1")]), "No such text 1");
        assert_eq!(t_in("xx", "Sign in", &[]), "Sign in");
    }
}
