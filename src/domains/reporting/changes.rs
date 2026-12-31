use super::{
    Analytics, Query, Result, Row, SiteRow, Summary,
    analytics::{MAX_BREAKDOWN_ROWS, round},
};
use crate::platform::clickhouse::Transport;
use serde::Serialize;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
};

/// How many values of a dimension are compared.
const COMPARED: i64 = MAX_BREAKDOWN_ROWS;
const MOVER_DIMENSIONS: &[&str] = &["referrer", "page", "channel", "utm_campaign", "country", "event"];

#[derive(Clone, Debug, Serialize)]
pub struct SiteRef {
    pub id: String,
    pub name: String,
    pub domain: String,
}

#[derive(Debug, Serialize)]
pub struct Finding {
    pub kind: String,
    pub dimension: Option<String>,
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<SiteRef>,
    pub current: i64,
    pub previous: i64,
    pub change: Option<f64>,
    pub metric: String,
    #[serde(skip)]
    weight: i64,
}

impl Finding {
    fn new(
        kind: &str,
        dimension_value: Option<(&str, &str)>,
        current: i64,
        previous: i64,
        metric: &str,
        weight: i64,
    ) -> Self {
        let (dimension, value) = dimension_value.map(|(d, v)| (d.to_owned(), v.to_owned())).unzip();
        Self {
            kind: kind.into(),
            dimension,
            value,
            site: None,
            current,
            previous,
            change: (previous > 0).then(|| round((current - previous) as f64 / previous as f64 * 100.0, 1)),
            metric: metric.into(),
            weight,
        }
    }
}

impl<T: Transport> Analytics<T> {
    pub async fn changes(&self, q: &Query) -> Result<Vec<Finding>> {
        let previous = q.compared();
        let (now, before) = tokio::try_join!(self.summary(q), self.summary(&previous))?;
        self.changes_from(q, &now, &before).await
    }

    // An empty summary is deliberately not cached. Reuse the page's snapshot
    // so a quiet period doesn't need a second query or change mid-response.
    pub(super) async fn changes_from(&self, q: &Query, now: &Summary, before: &Summary) -> Result<Vec<Finding>> {
        let mut out = Vec::new();
        if q.sites.is_empty() || (!now.has_traffic() && !before.has_traffic()) {
            return Ok(out);
        }
        let mut previous = q.compared();
        let empty;
        let q = if now.has_traffic() {
            q
        } else {
            empty = q.with_sites(Vec::new());
            &empty
        };
        if !before.has_traffic() {
            previous.sites.clear();
        }
        let floor = 10.max((now.visitors as f64 * 0.02).round() as i64);
        if before.visitors >= floor {
            let pct = (now.visitors - before.visitors) as f64 / before.visitors as f64 * 100.0;
            if pct.abs() >= 15.0 {
                out.push(Finding::new(
                    if pct > 0.0 { "rising" } else { "falling" },
                    None,
                    now.visitors,
                    before.visitors,
                    "visitors",
                    1000,
                ));
            }
        }
        let (current, past) = tokio::try_join!(
            self.breakdowns(q, MOVER_DIMENSIONS, COMPARED),
            self.breakdowns(&previous, MOVER_DIMENSIONS, COMPARED),
        )?;
        for &d in MOVER_DIMENSIONS {
            let metric = match d {
                "event" => "events",
                "page" => "pageviews",
                _ => "visitors",
            };
            let pick = |r: &Row| match d {
                "event" => r.events,
                "page" => r.pageviews,
                _ => r.visitors,
            };
            let was: HashMap<_, _> = past[d].iter().map(|r| (r.value.as_str(), pick(r))).collect();
            let is: HashMap<_, _> = current[d].iter().map(|r| (r.value.as_str(), pick(r))).collect();
            // A value missing from a list that was cut off may only have slipped in rank, so nothing is
            // said about it.
            let complete = |rows: &[Row]| (rows.len() as i64) < COMPARED;
            let (was_complete, is_complete) = (complete(&past[d]), complete(&current[d]));
            // Keep the query's order when two findings have equal weight.
            for r in &current[d] {
                if r.value.is_empty() || (d == "channel" && r.value == "Direct") {
                    continue;
                }
                let Some(w) = was.get(r.value.as_str()).copied().or(was_complete.then_some(0)) else {
                    continue;
                };
                let n = pick(r);
                if w == 0 && n >= floor {
                    out.push(Finding::new("new", Some((d, &r.value)), n, 0, metric, n));
                } else if w >= floor && n as f64 >= w as f64 * 1.5 && n - w >= floor {
                    out.push(Finding::new("rising", Some((d, &r.value)), n, w, metric, n - w));
                }
            }
            for r in &past[d] {
                let w = pick(r);
                let Some(n) = is.get(r.value.as_str()).copied().or(is_complete.then_some(0)) else {
                    continue;
                };
                if !r.value.is_empty() && w >= floor * 2 && n as f64 <= w as f64 * 0.6 {
                    out.push(Finding::new("falling", Some((d, &r.value)), n, w, metric, w - n));
                }
            }
        }

        if q.interval() == "day" {
            let mut series = self.timeseries(q, "day").await?;
            if series.len() >= 5 {
                // Stable ordering preserves the earliest day at a tied peak.
                series.sort_by_key(|p| Reverse(p.visitors));
                let peak = &series[0];
                let median = series[(series.len() - 1) / 2].visitors;
                if median >= 5 && peak.visitors >= median * 2 {
                    out.push(Finding::new(
                        "spike",
                        Some(("day", &peak.bucket)),
                        peak.visitors,
                        median,
                        "visitors",
                        (peak.visitors - median) * 2,
                    ));
                }
            }
        }
        Ok(rank(out))
    }
}

pub fn portfolio_changes(sites: &[SiteRef], rows: &BTreeMap<String, SiteRow>) -> Vec<Finding> {
    let mut out = Vec::new();
    for site in sites {
        let Some(r) = rows.get(&site.id) else {
            continue;
        };
        let (now, was) = (r.visitors, r.previous_visitors);
        let (kind, weight) = if was >= 20 && now == 0 {
            ("silent", was * 3)
        } else if was == 0 && now >= 20 {
            ("new", now)
        } else if was >= 20 && ((now - was) as f64 / was as f64 * 100.0).abs() >= 20.0 {
            (if now < was { "falling" } else { "rising" }, (now - was).abs())
        } else {
            continue;
        };
        let mut f = Finding::new(kind, None, now, was, "visitors", weight);
        f.site = Some(site.clone());
        out.push(f);
    }
    rank(out)
}

fn rank(mut findings: Vec<Finding>) -> Vec<Finding> {
    findings.sort_by_key(|f| Reverse(f.weight));
    findings.truncate(6);
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_portfolio_changes_by_volume_and_preserves_ties() {
        let mut sites = Vec::new();
        let mut rows = BTreeMap::new();
        for (id, now, was) in [
            ("silent", 0, 20),
            ("new", 60, 0),
            ("down", 50, 100),
            ("up", 140, 100),
            ("threshold", 120, 100),
            ("small", 19, 0),
            ("steady", 119, 100),
        ] {
            sites.push(SiteRef {
                id: id.into(),
                name: id.into(),
                domain: format!("{id}.example"),
            });
            rows.insert(
                id.into(),
                SiteRow {
                    visitors: now,
                    previous_visitors: was,
                    ..SiteRow::default()
                },
            );
        }
        let findings = portfolio_changes(&sites, &rows);
        let kinds: Vec<_> = findings.iter().map(|f| f.kind.as_str()).collect();
        assert_eq!(kinds, ["silent", "new", "falling", "rising", "rising"]);
        assert_eq!(findings[0].change, Some(-100.0));
        assert_eq!(findings[1].change, None);
        assert_eq!(findings[4].site.as_ref().unwrap().id, "threshold");
    }
}
