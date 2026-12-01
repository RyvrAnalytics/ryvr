use super::{Query, Result};
use chrono::{DateTime, Duration, Utc};
use std::{any::Any, collections::HashMap, sync::Mutex};

struct Entry {
    value: Box<dyn Any + Send + Sync>,
    expires: DateTime<Utc>,
}

#[derive(Default)]
pub(super) struct Cache {
    entries: Mutex<HashMap<String, Entry>>,
}

impl Cache {
    pub async fn cached<T>(
        &self,
        key: String,
        ttl: Duration,
        now: DateTime<Utc>,
        fetch: impl Future<Output = Result<(T, bool)>>,
    ) -> Result<T>
    where
        T: Clone + Send + Sync + 'static,
    {
        {
            let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(hit) = entries
                .get(&key)
                .filter(|e| now < e.expires)
                .and_then(|e| e.value.downcast_ref::<T>())
            {
                return Ok(hit.clone());
            }
        }
        let (value, keep) = fetch.await?;
        if keep {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            if entries.len() >= 2000 {
                entries.retain(|_, e| now < e.expires);
                if entries.len() >= 2000 {
                    entries.clear();
                }
            }
            entries.insert(
                key,
                Entry {
                    value: Box::new(value.clone()),
                    expires: now + ttl,
                },
            );
        }
        Ok(value)
    }

    pub async fn remember<T>(&self, q: &Query, kind: &str, fetch: impl Future<Output = Result<(T, bool)>>) -> Result<T>
    where
        T: Clone + Send + Sync + 'static,
    {
        let now = Utc::now();
        let ttl = if q.to > now - Duration::minutes(5) {
            Duration::minutes(1)
        } else {
            Duration::hours(1)
        };
        self.cached(format!("{kind}|{}", q.key()), ttl, now, fetch).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn caches_only_permitted_results_until_expiry() {
        let cache = Cache::default();
        let now = Utc::now();
        let ttl = Duration::minutes(1);
        let get = |at, value, keep| cache.cached("summary".into(), ttl, at, async move { Ok((value, keep)) });
        assert_eq!(get(now, 0, false).await.unwrap(), 0);
        assert_eq!(get(now, 5, true).await.unwrap(), 5);
        assert_eq!(get(now + Duration::seconds(59), 8, true).await.unwrap(), 5);
        assert_eq!(get(now + ttl, 8, true).await.unwrap(), 8);
    }
}
