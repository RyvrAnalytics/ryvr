use laravel::{OrAbort, Result, db};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::OnceCell;

pub(super) fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

const MAX_KEYS: usize = 200_000;

#[derive(Default)]
pub(super) struct Limiter {
    minute: i64,
    counts: HashMap<(Option<IpAddr>, String), u32>,
}

impl Limiter {
    pub fn allow(&mut self, ip: Option<IpAddr>, key: &str, limit: u32, now: i64) -> bool {
        if now / 60 != self.minute {
            self.minute = now / 60;
            self.counts.clear();
        }
        let network = ip.map(|addr| match addr {
            IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) & (u128::MAX << 64)).into()),
            v4 => v4,
        });
        // Forgetting everyone for a moment is better than refusing every new visitor.
        if self.counts.len() >= MAX_KEYS {
            self.counts.clear();
        }
        let count = match self.counts.entry((network, key.to_owned())) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => e.insert(0),
        };
        if *count >= limit {
            return false;
        }
        *count += 1;
        true
    }
}

// A sample that could not be taken is not kept, so the next hit tries again.
type Sample = Arc<OnceCell<AtomicI64>>;

#[derive(Default)]
pub(super) struct Capacity {
    sample: Mutex<Option<(i64, Sample)>>,
    pending: AtomicI64,
}

pub(super) struct Slot<'a> {
    capacity: &'a Capacity,
    sample: Sample,
    committed: bool,
}

impl Slot<'_> {
    pub fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.capacity.pending.fetch_sub(1, Ordering::SeqCst);
        if !self.committed
            && let Some(left) = self.sample.get()
        {
            left.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl Capacity {
    pub async fn reserve(&self, now_ms: i64, limit: i64, max_mb: i64) -> Result<Option<Slot<'_>>> {
        loop {
            let sample = {
                let mut cache = locked(&self.sample);
                let (at, sample) = cache.get_or_insert_with(|| (now_ms, Sample::default()));
                if now_ms.saturating_sub(*at) >= 5000 {
                    *at = now_ms;
                    *sample = Sample::default();
                }
                sample.clone()
            };
            let slots = sample
                .get_or_try_init(async || -> Result<AtomicI64> {
                    // Include admissions that could still be uncommitted in the database snapshot.
                    let pending = self.pending.load(Ordering::SeqCst);
                    let row = db::query!(
                        "SELECT ifnull((SELECT max(id) FROM queue)-(SELECT min(id) FROM queue)+1,0) AS backlog,
                    ((SELECT page_count FROM pragma_page_count())-(SELECT freelist_count FROM pragma_freelist_count()))
                    *(SELECT page_size FROM pragma_page_size()) AS used"
                    )
                    .select_one()
                    .await?
                    .or_abort(500)?;
                    let used: i64 = row.try_get("used")?;
                    let backlog: i64 = row.try_get("backlog")?;
                    let left = if max_mb > 0 && used >= max_mb.saturating_mul(1 << 20) {
                        0
                    } else {
                        limit.saturating_sub(backlog).saturating_sub(pending)
                    };
                    Ok(AtomicI64::new(left))
                })
                .await?;
            let cache = locked(&self.sample);
            if !cache.as_ref().is_some_and(|(_, active)| Arc::ptr_eq(active, &sample)) {
                continue;
            }
            if slots.load(Ordering::SeqCst) <= 0 {
                return Ok(None);
            }
            slots.fetch_sub(1, Ordering::SeqCst);
            self.pending.fetch_add(1, Ordering::SeqCst);
            return Ok(Some(Slot {
                capacity: self,
                sample,
                committed: false,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_is_bounded() {
        let mut l = Limiter::default();
        for n in 0..MAX_KEYS + 100 {
            assert!(l.allow(Some(IpAddr::V4((n as u32).into())), "site", 1, 0));
        }
        assert!(l.counts.len() <= MAX_KEYS);
        assert!(!l.allow(Some(IpAddr::V4((MAX_KEYS as u32 + 99).into())), "site", 1, 0));
        assert!(l.allow(Some(IpAddr::V4((MAX_KEYS as u32 + 99).into())), "site", 1, 60));
    }
}
