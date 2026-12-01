use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

/// Bounds the memory of one limiter.
const MAX_KEYS: usize = 200_000;

#[derive(Default)]
struct Window {
    minute: i64,
    hits: HashMap<String, u32>,
}

/// Counts attempts per key in windows of one minute.
#[derive(Default)]
pub struct Limiter(Mutex<Window>);

impl Limiter {
    /// Records an attempt and says whether it is within the limit.
    pub fn allow(&self, key: String, limit: u32) -> bool {
        self.allow_at(key, limit, super::now().timestamp() / 60)
    }

    /// Says whether the limit is already used up, without recording an attempt.
    pub fn over(&self, key: &str, limit: u32) -> bool {
        self.window(super::now().timestamp() / 60)
            .hits
            .get(key)
            .is_some_and(|&n| n >= limit)
    }

    fn allow_at(&self, key: String, limit: u32, minute: i64) -> bool {
        let mut window = self.window(minute);
        // Forgetting everyone for a moment is better than refusing every new caller.
        if window.hits.len() >= MAX_KEYS {
            window.hits.clear();
        }
        let count = window.hits.entry(key).or_default();
        *count = count.saturating_add(1);
        *count <= limit
    }

    fn window(&self, minute: i64) -> MutexGuard<'_, Window> {
        let mut window = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if window.minute != minute {
            window.minute = minute;
            window.hits.clear();
        }
        window
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_per_key_and_minute_within_bounds() {
        let limiter = Limiter::default();
        assert!(limiter.allow_at("a".into(), 1, 0));
        assert!(!limiter.allow_at("a".into(), 1, 0));
        assert!(limiter.allow_at("b".into(), 1, 0));
        assert!(limiter.allow_at("a".into(), 1, 1));
        for n in 0..MAX_KEYS + 100 {
            limiter.allow_at(n.to_string(), 1, 1);
        }
        assert!(limiter.0.lock().unwrap().hits.len() <= MAX_KEYS);
    }
}
