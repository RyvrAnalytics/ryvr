use super::{Error, Result};
use chrono::{DateTime, Datelike, Duration, Months, NaiveDate, NaiveTime, TimeZone, Timelike, Utc};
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
    now: DateTime<Utc>,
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
        let date = now.with_timezone(&zone).date_naive();
        let today = midnight(date, zone);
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
            now,
            filters,
            period: period.into(),
        })
    }

    pub fn previous(&self) -> Self {
        // Calendar ranges start at the local day's boundary. The same number of
        // seconds can reach into another date when a clock change is involved.
        let first = self.from.with_timezone(&self.zone).date_naive();
        let end = self.to.with_timezone(&self.zone).date_naive();
        let from = if self.period == "24h" {
            self.from - (self.to - self.from)
        } else {
            midnight(first - (end - first), self.zone)
        };
        Self {
            from,
            to: self.from,
            period: "custom".into(),
            ..self.clone()
        }
    }

    /// The previous period up to the same point, for comparing totals. A day that is half over is
    /// compared with half a day. Whole hours keep the answer cacheable.
    pub fn compared(&self) -> Self {
        let mut previous = self.previous();
        let done = hour_start(self.now, self.zone) + Duration::hours(1);
        if done > self.from && done < self.to {
            let local = done.with_timezone(&self.zone).naive_local();
            let days =
                self.to.with_timezone(&self.zone).date_naive() - self.from.with_timezone(&self.zone).date_naive();
            // If the corresponding hour did not exist, compare to the next clock hour.
            let cutoff = self.zone.from_local_datetime(&(local - days));
            previous.to = cutoff
                .earliest()
                .map(|date| date.to_utc())
                .unwrap_or_else(|| previous.from + (done - self.from))
                .min(self.from);
        }
        previous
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
        let mut keys = Vec::<String>::new();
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
            let key = local.format(format).to_string();
            // When clocks go back, the event store counts both of the repeated hours under one name.
            if keys.last() != Some(&key) {
                keys.push(key);
            }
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
    // Where clocks go forward at midnight, the day starts at the first time that exists. A zone that
    // moved across the date line skipped a whole day.
    let civil = date.and_time(NaiveTime::MIN);
    (0..=96)
        .find_map(|quarters| {
            zone.from_local_datetime(&(civil + Duration::minutes(15 * quarters)))
                .earliest()
        })
        .map_or_else(|| civil.and_utc(), |start| start.to_utc())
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
    fn days_that_do_not_start_at_midnight() {
        for (zone, date, before, after) in [
            (chrono_tz::America::Santiago, "2026-09-06", "2026-09-05", "2026-09-07"),
            (chrono_tz::America::Havana, "2026-03-08", "2026-03-07", "2026-03-09"),
            (chrono_tz::Atlantic::Azores, "2026-03-29", "2026-03-28", "2026-03-30"),
        ] {
            let noon = NaiveDate::parse_from_str(date, "%Y-%m-%d")
                .unwrap()
                .and_hms_opt(12, 0, 0)
                .unwrap();
            let now = zone.from_local_datetime(&noon).unwrap().to_utc();
            let query = |period, from, to| Query::new(vec![], period, zone, vec![], from, to, now).unwrap();
            let today = query("today", "", "");
            assert_eq!((today.from_date(), today.to_date()), (date.into(), date.into()));
            assert_eq!(today.to - today.from, Duration::hours(23), "{zone}");
            assert_eq!(today.buckets("hour").len(), 23, "{zone}");
            assert_eq!(query("custom", before, after).buckets("day"), [before, date, after]);
            assert_eq!(query("30d", "", "").buckets("day").len(), 30, "{zone}");
        }
    }

    #[test]
    fn a_period_under_way_is_compared_up_to_the_same_point() {
        let zone = chrono_tz::Asia::Kolkata;
        let now = zone.with_ymd_and_hms(2026, 4, 11, 9, 20, 0).unwrap().to_utc();
        let query = |period, from, to| Query::new(vec![], period, zone, vec![], from, to, now).unwrap();
        let today = query("today", "", "").compared();
        assert_eq!(today.from, zone.with_ymd_and_hms(2026, 4, 10, 0, 0, 0).unwrap());
        assert_eq!(today.to, zone.with_ymd_and_hms(2026, 4, 10, 10, 0, 0).unwrap());
        let week = query("7d", "", "").compared();
        assert_eq!(week.from, zone.with_ymd_and_hms(2026, 3, 29, 0, 0, 0).unwrap());
        assert_eq!(week.to, zone.with_ymd_and_hms(2026, 4, 4, 10, 0, 0).unwrap());
        for whole in [
            query("yesterday", "", ""),
            query("24h", "", ""),
            query("custom", "2026-04-01", "2026-04-05"),
            query("custom", "2026-05-01", "2026-05-05"),
        ] {
            assert_eq!(whole.compared().to, whole.previous().to);
        }
    }

    #[test]
    fn compare_calendar_days_by_local_clock_on_both_sides_of_a_clock_change() {
        let zone = chrono_tz::America::Edmonton;
        for (month, day) in [(3, 8), (3, 9), (11, 1), (11, 2)] {
            let now = zone.with_ymd_and_hms(2026, month, day, 9, 15, 0).unwrap();
            let q = Query::new(vec![], "today", zone, vec![], "", "", now.to_utc()).unwrap();
            let yesterday = now.date_naive() - Duration::days(1);
            assert_eq!(q.previous().from, midnight(yesterday, zone));
            assert_eq!(q.previous().to, q.from);
            assert_eq!(
                q.compared().to.with_timezone(&zone).naive_local(),
                yesterday.and_hms_opt(10, 0, 0).unwrap()
            );
        }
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
        let repeated = hours("2026-11-01");
        assert_eq!(repeated.len(), 24);
        assert_eq!(repeated[1..3], ["2026-11-01 01:00", "2026-11-01 02:00"]);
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
