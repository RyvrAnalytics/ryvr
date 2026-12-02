//! Keeping events only as long as the install wants them.

use chrono::{DateTime, Datelike, TimeZone, Utc};
use laravel::config::Section;
use laravel::console::{Console, command};
use laravel::prelude::*;

use super::failure;
use crate::config::Ryvr;
use crate::domains::reporting::now;
use crate::domains::sites::store as sites;
use crate::platform::clickhouse::Client;

/// The first moment that is kept: the start of the month `months` before this one, so whole months go
/// at once. None keeps everything.
pub fn cutoff(now: DateTime<Utc>, months: u32) -> Option<DateTime<Utc>> {
    if months == 0 {
        return None;
    }
    let month = i64::from(now.year()) * 12 + i64::from(now.month0()) - i64::from(months);
    let year = i32::try_from(month.div_euclid(12)).ok()?;
    let month = u32::try_from(month.rem_euclid(12)).ok()? + 1;
    Utc.with_ymd_and_hms(year, month, 1, 0, 0, 0).single()
}

/// Deletes what every site, archived ones too, recorded before a time. One site that fails does not
/// hold up the others.
async fn prune(events: &Client, before: DateTime<Utc>) -> laravel::Result<()> {
    let mut all = sites::active().await?;
    all.extend(sites::archived().await?);
    let mut outcome = Ok(());
    for site in all {
        if let Err(error) = events.erase_before(&site.id, before).await {
            outcome = Err(laravel::Error::msg(failure(&error)));
        }
    }
    outcome
}

/// Delete events past the retention period now.
#[command("ryvr:prune")]
async fn prune_now(events: Inject<Client>, config: Section<Ryvr>, console: &mut Console) -> laravel::Result<u8> {
    let Some(before) = cutoff(now(), config.retention_months) else {
        console.info("RYVR_RETENTION_MONTHS is not set, so every event is kept.");
        return Ok(0);
    };
    if let Err(error) = prune(&events, before).await {
        console.error(error.to_string());
        return Ok(1);
    }
    console.line(format!("Deleted the events before {}.", before.format("%Y-%m-%d")));
    Ok(0)
}

/// The daily prune.
pub(crate) async fn daily(events: Inject<Client>, config: Section<Ryvr>) -> laravel::Result<()> {
    match cutoff(now(), config.retention_months) {
        Some(before) => prune(&events, before).await,
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).unwrap().to_utc()
    }

    #[test]
    fn whole_months_are_kept() {
        let now = at("2026-03-31T23:59:59Z");
        assert_eq!(cutoff(now, 0), None);
        assert_eq!(cutoff(now, 1), Some(at("2026-02-01T00:00:00Z")));
        assert_eq!(cutoff(now, 3), Some(at("2025-12-01T00:00:00Z")));
        assert_eq!(cutoff(now, 15), Some(at("2024-12-01T00:00:00Z")));
        assert_eq!(cutoff(at("2026-01-01T00:00:00Z"), 1), Some(at("2025-12-01T00:00:00Z")));
        assert_eq!(cutoff(now, u32::MAX), None);
    }
}
