use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use regex::{Regex, RegexBuilder};

/// Repetition makes a short pattern large once compiled, so the compiled size is bounded.
const SIZE_LIMIT: usize = 1 << 20;
const CACHED: usize = 1_000;

// Rules are tried on every hit, and compiling is far slower than matching.
static CACHE: LazyLock<Mutex<HashMap<String, Option<Regex>>>> = LazyLock::new(Mutex::default);

/// A pattern that ignores case, or None when it is not valid or too large.
pub(super) fn compile(pattern: &str) -> Option<Regex> {
    let mut cache = CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(known) = cache.get(pattern) {
        return known.clone();
    }
    let compiled = RegexBuilder::new(pattern)
        .case_insensitive(true)
        .size_limit(SIZE_LIMIT)
        .dfa_size_limit(SIZE_LIMIT)
        .build()
        .ok();
    if cache.len() >= CACHED {
        cache.clear();
    }
    cache.insert(pattern.to_owned(), compiled.clone());
    compiled
}

#[cfg(test)]
mod tests {
    use super::compile;

    #[test]
    fn patterns_are_bounded() {
        assert!(compile(r"^/admin(/|$)").is_some_and(|re| re.is_match("/ADMIN/x")));
        for refused in [r"(a)\1", "(?=x)", "(?<!a)b", "[", r"(\w{1000}){1000}"] {
            assert!(compile(refused).is_none(), "{refused}");
        }
    }
}
