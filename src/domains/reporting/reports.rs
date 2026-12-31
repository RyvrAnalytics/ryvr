//! Answers for the REST API and MCP. A key only ever reads the sites it covers, and a site that does
//! not exist looks the same as one it may not read.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use chrono_tz::Tz;
use serde::Serialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::access::Key;
use super::input::{event_store_failed, now};
use super::pages::site_ref;
use super::{
    Analytics, DIMENSION_NAMES, Error, Filter, PERIODS, Query, SESSION_DIMENSIONS, SiteRef, SiteRow, dimension_column,
    portfolio_changes,
};
use crate::domains::installation;
use crate::domains::sites::{Site, goals, normalize_host, store as sites};

pub enum Problem {
    /// The site does not exist, or the key may not read it.
    Missing(&'static str),
    /// A mistake in the request that the caller can fix.
    Invalid(String),
    Failed(laravel::Error),
}

impl From<laravel::Error> for Problem {
    fn from(error: laravel::Error) -> Self {
        Self::Failed(error)
    }
}

impl From<Error> for Problem {
    fn from(error: Error) -> Self {
        Self::Failed(event_store_failed(error))
    }
}

pub type Answer = Result<Value, Problem>;

/// What a caller may choose.
#[derive(Default)]
pub struct Params {
    pub period: String,
    pub from: String,
    pub to: String,
    pub interval: String,
    pub filters: BTreeMap<String, String>,
    pub limit: i64,
    pub sites: Vec<String>,
}

pub struct Reports<'a> {
    pub analytics: &'a Analytics,
    pub key: &'a Key,
}

/// What `top` can rank.
pub fn top_dimensions() -> Vec<&'static str> {
    [DIMENSION_NAMES, SESSION_DIMENSIONS].concat()
}

fn range(q: &Query) -> Value {
    json!({"from": q.from_date(), "to": q.to_date(), "timezone": q.zone.name(), "filters": q.filter_map()})
}

fn query(ids: Vec<String>, zone: Tz, p: &Params) -> Result<Query, Problem> {
    let period = if p.period.is_empty() { "30d" } else { p.period.as_str() };
    if !PERIODS.contains(&period) {
        return Err(Problem::Invalid(format!(
            "Unknown period. Use one of: {}.",
            PERIODS.join(", ")
        )));
    }
    let mut filters = Vec::new();
    for (dimension, value) in &p.filters {
        if dimension_column(dimension).is_none() {
            return Err(Problem::Invalid(format!(
                "Unknown filter [{dimension}]. Use one of: {}.",
                DIMENSION_NAMES.join(", ")
            )));
        }
        if !value.is_empty() {
            filters.push(Filter {
                dimension: dimension.clone(),
                value: value.chars().take(1025).collect(),
            });
        }
    }
    Ok(Query::new(ids, period, zone, filters, &p.from, &p.to, now())?)
}

#[derive(Serialize)]
struct SiteNumbers {
    #[serde(flatten)]
    site: SiteRef,
    #[serde(flatten)]
    row: SiteRow,
}

impl Reports<'_> {
    async fn readable(&self) -> Result<Vec<Site>, Problem> {
        let mut list = sites::active().await?;
        list.retain(|s| self.key.covers(&s.id));
        Ok(list)
    }

    async fn site(&self, id_or_domain: &str) -> Result<Site, Problem> {
        let id = id_or_domain.to_lowercase();
        let domain = Uuid::parse_str(id_or_domain)
            .is_err()
            .then(|| normalize_host(id_or_domain));
        self.readable()
            .await?
            .into_iter()
            .find(|s| s.id == id || domain.as_ref().is_some_and(|d| normalize_host(&s.domain) == *d))
            .ok_or(Problem::Missing(
                "Site not found. Call list_sites (or GET /api/v1/sites) for the sites you can read.",
            ))
    }

    async fn one(&self, site: &str, p: &Params) -> Result<(Site, Query), Problem> {
        let site = self.site(site).await?;
        let q = query(vec![site.id.clone()], site.zone(), p)?;
        Ok((site, q))
    }

    pub async fn sites(&self) -> Answer {
        let list = self.readable().await?;
        Ok(list
            .iter()
            .map(|s| {
                json!({"id": s.id, "name": s.name, "domain": s.domain, "timezone": s.timezone, "environment": s.environment})
            })
            .collect())
    }

    pub async fn overview(&self, site: &str, p: &Params) -> Answer {
        let (site, q) = self.one(site, p).await?;
        let current = self.analytics.summary(&q).await?;
        let previous = self.analytics.summary(&q.compared()).await?;
        let live = self.analytics.realtime(&q.sites).await?;
        Ok(
            json!({"site": site_ref(&site), "range": range(&q), "current": current, "previous": previous,
            "live_visitors": live.get(&site.id).copied().unwrap_or_default()}),
        )
    }

    pub async fn trend(&self, site: &str, p: &Params) -> Answer {
        let (site, q) = self.one(site, p).await?;
        let interval = ["hour", "day", "month"]
            .into_iter()
            .find(|&i| i == p.interval)
            .unwrap_or(q.interval());
        let points = self.analytics.timeseries(&q, interval).await?;
        Ok(json!({"site": site_ref(&site), "range": range(&q), "interval": interval, "points": points}))
    }

    pub async fn top(&self, site: &str, dimension: &str, p: &Params) -> Answer {
        let (site, q) = self.one(site, p).await?;
        let limit = if p.limit == 0 { 10 } else { p.limit };
        let rows = match self.analytics.breakdown(&q, dimension, limit).await {
            Err(Error::Dimension) => {
                return Err(Problem::Invalid(format!(
                    "Unknown dimension. Use one of: {}.",
                    top_dimensions().join(", ")
                )));
            }
            rows => rows?,
        };
        Ok(json!({"site": site_ref(&site), "range": range(&q), "dimension": dimension, "rows": rows}))
    }

    pub async fn goals(&self, site: &str, p: &Params) -> Answer {
        let (site, q) = self.one(site, p).await?;
        let goals = goals::goals(&site.id).await?;
        let goals = self.analytics.goals(&q, &goals).await?;
        let events = self.analytics.breakdown(&q, "event", 50).await?;
        Ok(json!({"site": site_ref(&site), "range": range(&q), "goals": goals, "events": events}))
    }

    pub async fn compare(&self, p: &Params) -> Answer {
        let mut list = self.readable().await?;
        if !p.sites.is_empty() {
            list.retain(|s| {
                p.sites.iter().any(|asked| {
                    asked.eq_ignore_ascii_case(&s.id) || normalize_host(asked) == normalize_host(&s.domain)
                })
            });
        }
        let (q, mut rows) = self.per_site(&list, p).await?;
        let (mut visitors, mut pageviews, mut previous) = (0, 0, 0);
        let mut out = Vec::new();
        for s in &list {
            let mut row = rows.remove(&s.id).unwrap_or_default();
            row.sparkline.clear();
            visitors += row.visitors;
            pageviews += row.pageviews;
            previous += row.previous_visitors;
            out.push(SiteNumbers { site: site_ref(s), row });
        }
        out.sort_by_key(|s| Reverse(s.row.visitors));
        Ok(
            json!({"range": range(&q), "note": "Visitors are counted per site; totals are a sum of sites, not unique people.",
            "totals": {"visitors": visitors, "pageviews": pageviews, "previous_visitors": previous}, "sites": out}),
        )
    }

    async fn per_site(&self, list: &[Site], p: &Params) -> Result<(Query, BTreeMap<String, SiteRow>), Problem> {
        let zone = installation::settings().await?.zone();
        let q = query(list.iter().map(|s| s.id.clone()).collect(), zone, p)?;
        let rows = self.analytics.per_site(&q).await?;
        Ok((q, rows))
    }

    pub async fn realtime(&self) -> Answer {
        let list = self.readable().await?;
        let ids: Vec<_> = list.iter().map(|s| s.id.clone()).collect();
        let live = self.analytics.realtime(&ids).await?;
        let sites: Vec<_> = list
            .iter()
            .map(|s| {
                json!({"id": s.id, "name": s.name, "domain": s.domain,
                    "visitors": live.get(&s.id).copied().unwrap_or_default()})
            })
            .collect();
        Ok(json!({"window": "last 5 minutes", "sites": sites}))
    }

    /// Covers one site, or every readable site when `site` is "".
    pub async fn changes(&self, site: &str, p: &Params) -> Answer {
        if !site.is_empty() {
            let (site, q) = self.one(site, p).await?;
            let findings = self.analytics.changes(&q).await?;
            return Ok(json!({"site": site_ref(&site), "findings": findings}));
        }
        let list = self.readable().await?;
        let (_, rows) = self.per_site(&list, p).await?;
        let refs: Vec<_> = list.iter().map(site_ref).collect();
        Ok(json!({"findings": portfolio_changes(&refs, &rows)}))
    }
}

/// The fields of an answer that is an object.
pub fn fields(answer: Value) -> Map<String, Value> {
    match answer {
        Value::Object(fields) => fields,
        other => Map::from_iter([("sites".to_owned(), other)]),
    }
}
