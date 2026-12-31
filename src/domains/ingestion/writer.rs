use laravel::{Result, prelude::Inject};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, oneshot};
use uuid::Uuid;

use super::collector::{Collector, DropRow, now};
use super::limits::locked;
use super::queue;
use crate::platform::clickhouse::{self, Client, FrameworkTransport, Transport, is_bad_data};

const STUCK_AFTER: i64 = 300;

#[derive(Default)]
struct State {
    pending_shed: Option<(String, Vec<String>)>,
    failures: u32,
    retry: Option<Instant>,
}

pub struct Writer<T = FrameworkTransport> {
    client: Client<T>,
    state: Mutex<State>,
    /// When inserts began to fail, in seconds since 1970, or 0 while they work.
    failing_since: AtomicI64,
}

fn drop_rows(drops: &BTreeMap<DropRow, u64>) -> Result<Vec<String>> {
    #[derive(Serialize)]
    struct Count<'a> {
        #[serde(flatten)]
        row: &'a DropRow,
        hits: u64,
    }
    drops
        .iter()
        .map(|(row, &hits)| Ok(serde_json::to_string(&Count { row, hits })?))
        .collect()
}

impl<T: Transport> Writer<T> {
    pub fn new(client: Client<T>) -> Self {
        Self {
            client,
            state: Mutex::default(),
            failing_since: AtomicI64::default(),
        }
    }

    /// Whether nothing could be written for longer than a restart of the event store takes.
    pub fn stuck(&self) -> bool {
        let since = self.failing_since.load(Ordering::Relaxed);
        since > 0 && now().timestamp() - since >= STUCK_AFTER
    }

    async fn flush_shed(&self, state: &mut State, c: &Collector) -> Result<()> {
        if state.pending_shed.is_none() {
            let mut counts = locked(&c.shed);
            if counts.is_empty() {
                return Ok(());
            }
            state.pending_shed = Some((Uuid::new_v4().to_string(), drop_rows(&counts)?));
            counts.clear();
        }
        if let Some((token, rows)) = &state.pending_shed {
            self.client
                .insert("ingest_drops", rows, token)
                .await
                .map_err(|e| failed("Shed counts", &e))?;
        }
        state.pending_shed = None;
        Ok(())
    }

    async fn insert_events(&self, rows: &[String], token: &str) -> Result<Vec<(usize, String)>> {
        let mut rejected = Vec::new();
        let mut ranges = vec![(0, rows.len(), token.to_owned())];
        while let Some((start, end, token)) = ranges.pop() {
            let Err(err) = self.client.insert("events", &rows[start..end], &token).await else {
                continue;
            };
            if !is_bad_data(Some(&err)) {
                return Err(failed("Events", &err));
            }
            if end - start == 1 {
                // Store the error code; the diagnostic after it may echo client data.
                let reason = err
                    .to_string()
                    .split_once("Code: ")
                    .and_then(|(_, s)| s.split_once('.'))
                    .map(|(code, _)| format!("Event store rejected row (code {code})"))
                    .unwrap_or_else(|| "Unreadable event".into());
                rejected.push((start, reason));
            } else {
                let half = start + (end - start) / 2;
                ranges.push((half, end, format!("{token}>")));
                ranges.push((start, half, format!("{token}<")));
            }
        }
        if rows.len() >= 20 && rejected.len() == rows.len() {
            return Err(laravel::Error::msg("The event store cannot read any event"));
        }
        Ok(rejected)
    }

    pub async fn flush(&self, collector: &Collector) -> Result<usize> {
        self.flush_one(&mut *self.state.lock().await, collector).await
    }

    async fn flush_one(&self, state: &mut State, collector: &Collector) -> Result<usize> {
        self.flush_shed(state, collector).await?;
        let Some(batch) = queue::next().await? else {
            return Ok(0);
        };
        let rejected = self.insert_events(&batch.events, &batch.token).await?;
        self.client
            .insert("ingest_drops", &drop_rows(&batch.drops)?, &batch.token)
            .await
            .map_err(|e| failed("Filtered hits", &e))?;
        queue::done(&batch, &rejected).await?;
        Ok(batch.count)
    }

    async fn drain(&self, collector: &Collector, shutdown: bool) -> Result<()> {
        let mut state = self.state.lock().await;
        if !shutdown && state.retry.is_some_and(|t| Instant::now() < t) {
            return Ok(());
        }
        loop {
            match self.flush_one(&mut state, collector).await {
                Ok(n) => {
                    state.failures = 0;
                    state.retry = None;
                    self.failing_since.store(0, Ordering::Relaxed);
                    if n == 0 {
                        return Ok(());
                    }
                }
                Err(e) => {
                    state.failures = state.failures.saturating_add(1);
                    state.retry = Some(Instant::now() + backoff(state.failures));
                    if self.failing_since.load(Ordering::Relaxed) == 0 {
                        self.failing_since.store(now().timestamp(), Ordering::Relaxed);
                    }
                    return Err(e);
                }
            }
        }
    }
}

fn failed(what: &str, error: &clickhouse::Error) -> laravel::Error {
    laravel::Error::msg(format!("{what} could not be written. {}", error.summary()))
}

fn backoff(failures: u32) -> Duration {
    Duration::from_secs((1 << failures.min(5)).min(30))
}

pub async fn tick(writer: Inject<Writer>, collector: Inject<Collector>) -> Result<()> {
    let (sent, done) = oneshot::channel();
    let (w, c) = (writer.clone(), collector.clone());
    // Managed work closes to new admissions at shutdown. The final tick then drains inline.
    if laravel::task::background(async move {
        let _ = sent.send(w.drain(&c, false).await);
        Ok(())
    })
    .is_err()
    {
        return writer.drain(&collector, true).await;
    }
    done.await?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retry_interval_caps_at_thirty_seconds() {
        assert_eq!(
            [1, 2, 3, 4, 5, 100].map(|n| backoff(n).as_secs()),
            [2, 4, 8, 16, 30, 30]
        );
    }
}
