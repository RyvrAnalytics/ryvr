use super::{Error, Result};
use chrono::{DateTime, Datelike, Duration, Months, NaiveDate, NaiveTime, Offset, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use std::collections::BTreeMap;

pub const DIMENSION_NAMES: &[&str] = &[
    "page",
    "hostname",
    "referrer",
    "channel",
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_content",
    "utm_term",
    "country",
    "region",
    "city",
    "browser",
    "os",
    "device",
    "language",
    "event",
];
pub const SESSION_DIMENSIONS: &[&str] = &["entry_page", "exit_page"];
pub const PERIODS: &[&str] = &[
    "today",
    "yesterday",
    "24h",
    "7d",
    "30d",
    "90d",
    "month",
    "last_month",
    "12mo",
    "year",
    "custom",
];

pub fn dimension_column(dimension: &str) -> Option<&'static str> {
    match dimension {
        "page" => Some("pathname"),
        "referrer" => Some("referrer_domain"),
        "event" => Some("name"),
        name => DIMENSION_NAMES.iter().copied().find(|&d| d == name),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Filter {
    pub dimension: String,
    pub value: String,
}

#[derive(Clone, Debug)]
pub struct Query {
    /// Callers supply the sites this reader may see.
    pub sites: Vec<String>,
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub zone: Tz,
    filters: Vec<Filter>,
    pub period: String,
}

impl Query {
    pub fn new(
        sites: Vec<String>,
        period: &str,
        zone: Tz,
        mut filters: Vec<Filter>,
        from: &str,
        to: &str,
        now: DateTime<Utc>,
    ) -> Result<Self> {
        for filter in &filters {
            if dimension_column(&filter.dimension).is_none() {
                return Err(Error::Filter(filter.dimension.clone()));
            }
        }
        filters.sort_by(|a, b| a.dimension.cmp(&b.dimension));
        let today = midnight(now.with_timezone(&zone).date_naive(), zone);
        let date = today.with_timezone(&zone).date_naive();
        let days_from_today = |n| midnight(date + Duration::days(n), zone);
        let tomorrow = days_from_today(1);
        let month_start = first_of_month(date);
        let period = if PERIODS.contains(&period) { period } else { "30d" };
        let (from, to) = match period {
            "24h" => (
                hour_start(now - Duration::hours(24), zone),
                hour_start(now + Duration::hours(1), zone),
            ),
            "today" => (today, tomorrow),
            "yesterday" => (days_from_today(-1), today),
            "7d" => (days_from_today(-6), tomorrow),
            "90d" => (days_from_today(-89), tomorrow),
            "month" => (midnight(month_start, zone), tomorrow),
            "last_month" => (
                midnight(month_start - Months::new(1), zone),
                midnight(month_start, zone),
            ),
            "12mo" => (midnight(month_start - Months::new(11), zone), tomorrow),
            "year" => (days_from_today(-i64::from(date.ordinal0())), tomorrow),
            "custom" => custom_range(from, to, today, zone),
            _ => (days_from_today(-29), tomorrow),
        };
        Ok(Self {
            sites,
            from,
            to,
            zone,
            filters,
            period: period.into(),
        })
    }

    pub fn previous(&self) -> Self {
        Self {
            from: self.from - (self.to - self.from),
            to: self.from,
            period: "custom".into(),
            ..self.clone()
        }
    }

    pub fn with_sites(&self, sites: Vec<String>) -> Self {
        Self { sites, ..self.clone() }
    }

    pub fn interval(&self) -> &'static str {
        let span = self.to - self.from;
        if span <= Duration::hours(48) {
            "hour"
        } else if span <= Duration::days(120) {
            "day"
        } else {
            "month"
        }
    }

    pub fn buckets(&self, interval: &str) -> Vec<String> {
        let mut keys = Vec::new();
        let mut cur = self.from;
        for _ in 0..2000 {
            let date = cur.with_timezone(&self.zone).date_naive();
            let (start, format) = match interval {
                "hour" => (hour_start(cur, self.zone), "%Y-%m-%d %H:00"),
                "day" => (midnight(date, self.zone), "%Y-%m-%d"),
                _ => (midnight(first_of_month(date), self.zone), "%Y-%m"),
            };
            if start >= self.to {
                break;
            }
            let local = start.with_timezone(&self.zone);
            keys.push(local.format(format).to_string());
            cur = match interval {
                "hour" => start + Duration::hours(1),
                "day" => midnight(local.date_naive() + Duration::days(1), self.zone),
                _ => midnight(first_of_month(local.date_naive()) + Months::new(1), self.zone),
            };
        }
        keys
    }

    pub fn from_date(&self) -> String {
        self.from.with_timezone(&self.zone).format("%Y-%m-%d").to_string()
    }
    pub fn to_date(&self) -> String {
        (self.to - Duration::seconds(1))
            .with_timezone(&self.zone)
            .format("%Y-%m-%d")
            .to_string()
    }
    pub fn filters(&self) -> &[Filter] {
        &self.filters
    }
    pub fn filter_map(&self) -> BTreeMap<String, String> {
        self.filters
            .iter()
            .map(|f| (f.dimension.clone(), f.value.clone()))
            .collect()
    }
    pub(super) fn key(&self) -> String {
        format!(
            "{:?}|{}|{}|{}|{:?}",
            self.sites,
            self.from.timestamp(),
            self.to.timestamp(),
            self.zone,
            self.filters
        )
    }
}

fn custom_range(from: &str, to: &str, today: DateTime<Utc>, zone: Tz) -> (DateTime<Utc>, DateTime<Utc>) {
    let parse = |s: &str| {
        NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .ok()
            .filter(|d| d.format("%Y-%m-%d").to_string() == s && s.len() == 10)
            .map(|date| midnight(date, zone))
    };
    let add_days = |t: DateTime<Utc>, days| midnight(t.with_timezone(&zone).date_naive() + Duration::days(days), zone);
    let start = parse(from).unwrap_or(today);
    let mut end = add_days(parse(to).unwrap_or(start), 1);
    if end <= start {
        end = add_days(start, 1);
    }
    (start.max(add_days(end, -3660)), end)
}

fn first_of_month(date: NaiveDate) -> NaiveDate {
    date - Duration::days(i64::from(date.day0()))
}

fn midnight(date: NaiveDate, zone: Tz) -> DateTime<Utc> {
    // Resolve the offset on the target date, including transitions at midnight.
    let civil = date.and_time(NaiveTime::MIN);
    let offset_at = |utc| Duration::seconds(i64::from(zone.offset_from_utc_datetime(&utc).fix().local_minus_utc()));
    let guess = civil - offset_at(civil);
    (civil - offset_at(guess)).and_utc()
}

fn hour_start(t: DateTime<Utc>, zone: Tz) -> DateTime<Utc> {
    // Subtract elapsed time so the two occurrences of a repeated hour stay distinct.
    let local = t.with_timezone(&zone);
    t - Duration::minutes(i64::from(local.minute()))
        - Duration::seconds(i64::from(local.second()))
        - Duration::nanoseconds(i64::from(local.nanosecond()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_ranges_and_previous_period_boundaries() {
        let zone = chrono_tz::Asia::Kolkata;
        let now = zone.with_ymd_and_hms(2026, 4, 11, 3, 17, 42).unwrap().to_utc();
        let query = |period, from, to| Query::new(vec![], period, zone, vec![], from, to, now).unwrap();
        let capped = query("custom", "1990-01-01", "2026-04-11");
        assert_eq!(capped.to - capped.from, Duration::days(3660));
        for (from, to, date) in [
            ("bad", "", "2026-04-11"),
            ("2026-04-10", "bad", "2026-04-10"),
            ("2026-04-10", "2026-04-01", "2026-04-10"),
        ] {
            let q = query("custom", from, to);
            assert_eq!(q.from_date(), date);
            assert_eq!(q.to_date(), date);
        }
        let q = query("24h", "", "");
        assert_eq!(q.buckets("hour").len(), 25);
        assert_eq!(q.from.with_timezone(&zone).minute(), 0);
        assert_eq!(q.previous().to, q.from);
        assert_eq!(q.previous().from, q.from - Duration::hours(25));
    }

    #[test]
    fn periods_and_daylight_saving() {
        let zone = chrono_tz::America::Edmonton;
        let now = zone.with_ymd_and_hms(2026, 3, 31, 15, 20, 0).unwrap().to_utc();
        for (period, want) in [
            ("today", "2026-03-31 2026-03-31 hour"),
            ("yesterday", "2026-03-30 2026-03-30 hour"),
            ("7d", "2026-03-25 2026-03-31 day"),
            ("30d", "2026-03-02 2026-03-31 day"),
            ("90d", "2026-01-01 2026-03-31 day"),
            ("month", "2026-03-01 2026-03-31 day"),
            ("last_month", "2026-02-01 2026-02-28 day"),
            ("12mo", "2025-04-01 2026-03-31 month"),
            ("year", "2026-01-01 2026-03-31 day"),
            ("nonsense", "2026-03-02 2026-03-31 day"),
        ] {
            let q = Query::new(vec![], period, zone, vec![], "", "", now).unwrap();
            assert_eq!(
                format!("{} {} {}", q.from_date(), q.to_date(), q.interval()),
                want,
                "{period}"
            );
        }
        let hours = |date| {
            Query::new(vec![], "custom", zone, vec![], date, date, now)
                .unwrap()
                .buckets("hour")
        };
        assert_eq!(hours("2026-03-08").len(), 23);
        assert_eq!(hours("2026-11-01").len(), 25);
        assert!(
            Query::new(
                vec![],
                "7d",
                zone,
                vec![Filter {
                    dimension: "visitor_id".into(),
                    value: "1".into()
                }],
                "",
                "",
                now
            )
            .is_err()
        );
    }
}
