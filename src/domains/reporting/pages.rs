//! The dashboard.

use std::collections::BTreeMap;

use chrono_tz::Tz;
use laravel::axum::Extension;
use laravel::inertia::{self, props};
use laravel::prelude::*;
use serde::Serialize;
use serde_json::{Value, json};

use super::input::{event_store_failed, first, now, query_pairs, read_limit};
use super::{Analytics, Error, Filter, Limiter, PERIODS, Point, Query, SiteRef, SiteRow, dimension_column, export};
use crate::domains::gate::{Capability::*, require};
use crate::domains::identity::User;
use crate::domains::installation;
use crate::domains::sites::{Site, active_site, goals, store as sites};
use crate::platform::lang::t;

/// The breakdowns on a site's dashboard. The first tab loads with the page.
const PANELS: &[(&str, &[&str])] = &[
    ("pages", &["page", "entry_page", "exit_page"]),
    ("sources", &["referrer", "channel", "utm_source", "utm_campaign"]),
    ("audience", &["country", "city", "device", "browser", "os"]),
];

const EXPORT_LIMIT: i64 = 100_000;
const EXPORTS_PER_MINUTE: u32 = 10;

/// Counts exports per person.
#[derive(Default)]
pub struct ExportLimits(Limiter);

pub fn routes(route: &mut Router) {
    route.get("/sites", index).middleware(require(ViewAnalytics));
    route.middleware((require(ViewAnalytics), active_site)).group(|route| {
        route.get("/sites/{site}", show);
        route.get("/sites/{site}/breakdown", breakdown);
        route.get("/sites/{site}/realtime", realtime);
        route.get("/sites/{site}/now", live);
    });
    route
        .get("/sites/{site}/export", download)
        .middleware((require(ExportData), active_site));
}

/// Reports fail as one kind of error, without what the event store said.
trait Answer<T> {
    fn answer(self) -> laravel::Result<T>;
}

impl<T> Answer<T> for super::Result<T> {
    fn answer(self) -> laravel::Result<T> {
        self.map_err(event_store_failed)
    }
}

/// Takes the period and filters from the address. Unknown filters are ignored.
fn read_query(request: &Request, ids: Vec<String>, zone: Tz) -> laravel::Result<Query> {
    let pairs = query_pairs(request);
    let mut filters = BTreeMap::new();
    for (name, value) in &pairs {
        let Some(dimension) = name.strip_prefix("f[").and_then(|d| d.strip_suffix(']')) else {
            continue;
        };
        if filters.contains_key(dimension) || dimension_column(dimension).is_none() || value.is_empty() {
            continue;
        }
        let Ok(text) = std::str::from_utf8(value) else {
            return Err(laravel::abort_with(400, t("The filter contains invalid text.")));
        };
        // The longest recorded value is a path of 1024 characters, and "!" may come before it.
        if text.chars().count() > 1025 {
            return Err(laravel::abort_with(400, t("The filter contains invalid text.")));
        }
        filters.insert(dimension.to_owned(), text.to_owned());
    }
    let filters = filters
        .into_iter()
        .map(|(dimension, value)| Filter { dimension, value })
        .collect();
    let period = first(&pairs, "period");
    let period = PERIODS.iter().copied().find(|&p| p == period).unwrap_or("30d");
    let (from, to) = (first(&pairs, "from"), first(&pairs, "to"));
    Query::new(ids, period, zone, filters, &from, &to, now()).answer()
}

fn describe(q: &Query) -> Value {
    json!({"period": q.period, "from": q.from_date(), "to": q.to_date(), "filters": q.filter_map(),
        "interval": q.interval(), "timezone": q.zone.name()})
}

pub(super) fn site_ref(site: &Site) -> SiteRef {
    SiteRef {
        id: site.id.clone(),
        name: site.name.clone(),
        domain: site.domain.clone(),
    }
}

/// Every site, with how it did.
#[laravel::auth::page(home)]
pub async fn index(
    Authenticated(user): Authenticated<User>,
    analytics: Inject<Analytics>,
    request: Request,
) -> laravel::Result<Response> {
    #[derive(Serialize)]
    struct Listed {
        #[serde(flatten)]
        site: SiteRef,
        environment: String,
        live: i64,
        #[serde(flatten)]
        row: SiteRow,
    }
    let list = sites::active().await?;
    if list.is_empty() && user.role.can(ManageInstall) {
        return Ok(Redirect::to("/start").status(303).into_response());
    }
    let ids: Vec<_> = list.iter().map(|s| s.id.clone()).collect();
    let q = read_query(&request, ids.clone(), installation::settings().await?.zone())?;
    let rows = analytics.per_site(&q).await.answer()?;
    let live = analytics.realtime(&ids).await.answer()?;
    let refs: Vec<_> = list.iter().map(site_ref).collect();
    let listed: Vec<_> = list
        .iter()
        .map(|s| Listed {
            site: site_ref(s),
            environment: s.environment.clone(),
            live: live.get(&s.id).copied().unwrap_or_default(),
            row: rows.get(&s.id).cloned().unwrap_or_default(),
        })
        .collect();
    Ok(inertia::render(
        "sites/Index",
        props! { query => describe(&q), sites => listed, canCreate => user.role.can(ManageSites),
        currents => super::portfolio_changes(&refs, &rows), days => q.buckets(q.interval()) },
    )
    .into_response())
}

#[derive(Serialize)]
struct SeriesPoint {
    #[serde(flatten)]
    point: Point,
    previous: Option<Point>,
}

async fn show(
    Authenticated(user): Authenticated<User>,
    Extension(site): Extension<Site>,
    analytics: Inject<Analytics>,
    request: Request,
) -> laravel::Result<Response> {
    let mut q = read_query(&request, vec![site.id.clone()], site.zone())?;
    let has_data = analytics.has_data(&site.id).await.answer()?;
    if !has_data {
        q = q.with_sites(Vec::new());
    }
    let before = q.previous();
    let summary = analytics.summary(&q).await.answer()?;
    // Totals are compared up to this point; the chart shows the whole previous period.
    let previous = analytics.summary(&q.compared()).await.answer()?;
    // An empty period needs no further event reads; its dates still fill the charts.
    let quiet = |q: &Query, traffic: bool| if traffic { q.clone() } else { q.with_sites(Vec::new()) };
    let data = quiet(&q, summary.has_traffic());
    let past = quiet(&before, previous.has_traffic() || q.compared().to != before.to);

    let firsts: Vec<_> = PANELS.iter().filter_map(|(_, tabs)| tabs.first().copied()).collect();
    let mut tops = analytics.breakdowns(&data, &firsts, 10).await.answer()?;
    let panels: BTreeMap<_, _> = PANELS
        .iter()
        .zip(firsts)
        .map(|(&(name, _), tab)| (name, tops.remove(tab).unwrap_or_default()))
        .collect();
    let current = analytics.timeseries(&data, q.interval()).await.answer()?;
    let mut earlier = analytics
        .timeseries(&past, q.interval())
        .await
        .answer()?
        .into_iter()
        .map(Some);
    let series: Vec<_> = current
        .into_iter()
        .map(|point| SeriesPoint {
            point,
            previous: earlier.next().flatten(),
        })
        .collect();
    let channels = analytics.channels(&data, q.interval()).await.answer()?;
    let events = analytics.breakdown(&data, "event", 20).await.answer()?;
    let drops = analytics.drops(&q).await.answer()?;
    let flows = analytics.flows(&data).await.answer()?;
    let currents = analytics.changes(&q).await.answer()?;
    let live = analytics.realtime(&q.sites).await.answer()?;
    let goals = goals::goals(&site.id).await?;
    let goals = analytics.goals(&q, &goals).await.answer()?;
    // First run: until the site records a visit, show the snippet and wait for it.
    let setup = (!has_data).then(|| {
        let snippet = user.role.can(ManageSites).then(|| {
            format!(
                r#"<script defer src="{}/r.js" data-key="{}"></script>"#,
                request.origin(),
                site.ingest_key
            )
        });
        json!({"snippet": snippet})
    });
    Ok(inertia::render(
        "sites/Show",
        props! {
            site => json!({"id": site.id, "name": site.name, "domain": site.domain, "timezone": site.timezone,
                "canManage": user.role.can(ManageSites), "canExport": user.role.can(ExportData),
                "canManageGoals": user.role.can(ManageGoals)}),
            query => describe(&q), summary, previous, series, channels, panels,
            panelTabs => PANELS.iter().copied().collect::<BTreeMap<_, _>>(),
            events, goals, drops, currents, flows, live => live.get(&site.id).copied().unwrap_or_default(), setup,
        },
    )
    .into_response())
}

fn data(value: Value) -> Response {
    Json(value).with_header("cache-control", "no-store")
}

/// The data for a panel tab, an expanded list or an event's properties.
async fn breakdown(
    Extension(site): Extension<Site>,
    analytics: Inject<Analytics>,
    request: Request,
) -> laravel::Result<Response> {
    let q = read_query(&request, vec![site.id.clone()], site.zone())?;
    let pairs = query_pairs(&request);
    let limit = read_limit(&first(&pairs, "limit"), 10, super::analytics::MAX_BREAKDOWN_ROWS);
    let event = first(&pairs, "event");
    if !event.is_empty() {
        let keys = analytics.property_keys(&q, &event).await.answer()?;
        let mut property = first(&pairs, "property");
        if !keys.contains(&property) {
            property = keys.first().cloned().unwrap_or_default();
        }
        let rows = if property.is_empty() {
            Vec::new()
        } else {
            analytics.property(&q, &event, &property, limit).await.answer()?
        };
        return Ok(data(json!({"keys": keys, "property": property, "rows": rows})));
    }
    match analytics.breakdown(&q, &first(&pairs, "dimension"), limit).await {
        Err(Error::Dimension) => Err(laravel::abort_with(422, t("Unknown dimension."))),
        rows => Ok(data(json!({"rows": rows.answer()?}))),
    }
}

async fn realtime(Extension(site): Extension<Site>, analytics: Inject<Analytics>) -> laravel::Result<Response> {
    let live = analytics
        .realtime(std::slice::from_ref(&site.id))
        .await
        .answer()?
        .get(&site.id)
        .copied()
        .unwrap_or_default();
    let has_data = analytics.has_data(&site.id).await.answer()?;
    Ok(data(json!({"live": live, "hasData": has_data})))
}

async fn live(
    Extension(site): Extension<Site>,
    analytics: Inject<Analytics>,
    request: Request,
) -> laravel::Result<Response> {
    let now = analytics.now(&site.id, site.zone()).await.answer()?;
    if request.header("x-inertia").is_none() && request.wants_json() {
        return Ok(data(serde_json::to_value(now)?));
    }
    Ok(inertia::render(
        "sites/Now",
        props! { site => json!({"id": site.id, "name": site.name, "domain": site.domain, "timezone": site.timezone}), now },
    )
    .into_response())
}

async fn download(
    Authenticated(user): Authenticated<User>,
    Extension(site): Extension<Site>,
    analytics: Inject<Analytics>,
    limits: Inject<ExportLimits>,
    request: Request,
) -> laravel::Result<Response> {
    if !limits.0.allow(user.id.to_string(), EXPORTS_PER_MINUTE) {
        return Err(
            laravel::abort_with(429, t("Too many exports. Try again in a minute.")).with_header("retry-after", "60")
        );
    }
    let q = read_query(&request, vec![site.id.clone()], site.zone())?;
    let rows = analytics.export(&q, EXPORT_LIMIT).await.answer()?;
    let name = format!("{}-{}-to-{}.csv", export::slug(&site.name), q.from_date(), q.to_date());
    Ok(export::download(name, rows)
        .with_header("cache-control", "no-store")
        .into_response())
}
