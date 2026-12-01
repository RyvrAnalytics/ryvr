//! The data of widgets. The token is verified before every request.

use std::collections::BTreeMap;

use laravel::prelude::*;
use serde_json::{Value, json};

use super::token::{self, Failure, Grant, Refusal, forbidden};
use super::{EmbedAnalytics, EmbedLimits, network, origins, private, refuse, store};
use crate::domains::installation;
use crate::domains::reporting::{self, Analytics, Filter, Query, event_store_failed, now, query_pairs, server_error};
use crate::platform::clickhouse::is_limit;

const PER_TOKEN: u32 = 120;
const PER_KEY: u32 = 600;
const PER_REJECTED: u32 = 30;
const MAX_POINTS: usize = 400;

#[derive(Clone, Copy)]
enum Widget {
    Meta,
    Summary,
    Trend,
    TopPages,
    TopSources,
    Realtime,
}

pub(super) fn routes(route: &mut Router) {
    route.prefix("/embed/v1/{key}").group(|route| {
        route.get("/meta", async |r: Request| data(r, Widget::Meta).await);
        route.get("/summary", async |r: Request| data(r, Widget::Summary).await);
        route.get("/trend", async |r: Request| data(r, Widget::Trend).await);
        route.get("/top/pages", async |r: Request| data(r, Widget::TopPages).await);
        route.get("/top/sources", async |r: Request| data(r, Widget::TopSources).await);
        route.get("/realtime", async |r: Request| data(r, Widget::Realtime).await);
        for path in [
            "/meta",
            "/summary",
            "/trend",
            "/top/pages",
            "/top/sources",
            "/realtime",
            "/dashboard",
        ] {
            route.options(path, preflight);
        }
    });
}

/// Whether the key's origins include the request's, which the frame itself always is.
async fn allowed_origin(request: &Request) -> laravel::Result<bool> {
    let Some(origin) = origin(request) else { return Ok(true) };
    let key = store::by_public_id(request.route("key").unwrap_or_default()).await?;
    Ok(key.is_some_and(|key| origins::matches_any(origin, &key.limits.origins)))
}

/// The other origin a request comes from, if any.
fn origin(request: &Request) -> Option<&str> {
    request
        .header("origin")
        .filter(|o| !o.is_empty() && *o != request.origin())
}

/// Lets the key's origins read an answer, never with credentials.
fn share(response: Response, request: &Request, allowed: bool) -> Response {
    let response = private(response).with_header("x-frame-options", "DENY");
    match origin(request) {
        Some(origin) if allowed => response
            .with_header("access-control-allow-origin", origin)
            .with_header("access-control-expose-headers", "Retry-After"),
        _ => response,
    }
}

async fn preflight(request: Request) -> Response {
    match allowed_origin(&request).await {
        Err(error) => share(server_error(error), &request, false),
        Ok(false) => share("".with_status(403), &request, false),
        Ok(true) => share("".with_status(204), &request, true).with_headers([
            ("access-control-allow-methods", "GET, OPTIONS"),
            ("access-control-allow-headers", "Authorization, Content-Type"),
            ("access-control-max-age", "600"),
        ]),
    }
}

async fn data(request: Request, widget: Widget) -> Response {
    let allowed = match allowed_origin(&request).await {
        Ok(allowed) => allowed,
        Err(error) => return share(server_error(error), &request, false),
    };
    let response = match answer(&request, widget).await {
        Ok(response) => response,
        Err(Problem::Refused(no)) => refuse(no.status, no.code, &no.reason),
        Err(Problem::Store(error)) if is_limit(Some(&error)) => refuse(
            503,
            "query_limit_exceeded",
            "This embed query exceeded its resource limit. Try a shorter period or fewer sites.",
        ),
        Err(Problem::Store(error)) => server_error(event_store_failed(error)),
        Err(Problem::Server(error)) => server_error(error),
    };
    share(response, &request, allowed)
}

enum Problem {
    Refused(Refusal),
    Store(reporting::Error),
    Server(laravel::Error),
}

impl From<Refusal> for Problem {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<reporting::Error> for Problem {
    fn from(error: reporting::Error) -> Self {
        Self::Store(error)
    }
}

impl From<laravel::Error> for Problem {
    fn from(error: laravel::Error) -> Self {
        Self::Server(error)
    }
}

async fn answer(request: &Request, widget: Widget) -> Result<Response, Problem> {
    let limits = &laravel::resolve::<EmbedLimits>().await?.0;
    let rejected = format!("rejected|{}", network(request.ip()));
    if limits.over(&rejected, PER_REJECTED) {
        let message = "Too many rejected requests. Retry in a minute.";
        return Ok(refuse(429, "rate_limited", message));
    }
    let key = request.route("key").unwrap_or_default();
    let verified = token::verify(request.bearer_token().unwrap_or_default(), key).await;
    // The browser's origin must be one the token names; the frame itself is same-origin.
    let verified = verified.and_then(|grant| match origin(request) {
        Some(origin) if !origins::matches_any(origin, &grant.origins) => {
            Err(forbidden("origin_not_allowed", "This page is not allowed to show the embed.").into())
        }
        _ => Ok(grant),
    });
    let grant = match verified {
        Ok(grant) => grant,
        Err(Failure::Server(error)) => return Err(error.into()),
        Err(Failure::Refused(no)) => {
            limits.allow(rejected, PER_REJECTED);
            return Err(no.into());
        }
    };
    if !limits.allow(format!("token|{}", grant.token_id), PER_TOKEN)
        || !limits.allow(format!("key|{}", grant.key.id), PER_KEY)
    {
        let message = "Too many requests. Slow down and retry in a minute.";
        return Ok(refuse(429, "rate_limited", message));
    }
    store::touch(&grant.key).await?;
    let analytics = &laravel::resolve::<EmbedAnalytics>().await?.0;
    let out = show(request, analytics, &grant, widget).await?;
    Ok(Json(json!({"data": out})).into_response())
}

struct Choice {
    site: Option<String>,
    period: Option<String>,
    by: String,
    filters: BTreeMap<String, String>,
    limit: i64,
}

fn bad(reason: impl Into<String>) -> Refusal {
    Refusal {
        status: 400,
        code: "invalid_parameter",
        reason: reason.into(),
    }
}

/// Reads what the viewer picked. Anything outside the grant is refused, never ignored.
fn choose(pairs: &[(String, Vec<u8>)], g: &Grant, allowed: &[&str]) -> Result<Choice, Refusal> {
    let mut c = Choice {
        site: None,
        period: None,
        by: "channel".into(),
        filters: BTreeMap::new(),
        limit: 10,
    };
    for (name, value) in pairs {
        let bare = name.strip_suffix(']').unwrap_or(name);
        let (base, dimension) = match bare.split_once('[') {
            Some((base, dimension)) => (base, Some(dimension)),
            None => (bare, None),
        };
        let repeated = pairs.iter().filter(|(n, _)| n == name).count() > 1;
        if !allowed.contains(&base) || repeated || dimension.is_some() != (base == "filters") {
            return Err(bad(format!("Unknown parameter [{name}].")));
        }
        let value = std::str::from_utf8(value).map_err(|_| bad("Parameters must be valid text."))?;
        match base {
            "site" => {
                g.site(value)
                    .ok_or_else(|| bad("The site is not part of this embed."))?;
                c.site = Some(value.into());
            }
            "period" => {
                if !g.periods.iter().any(|p| p == value) {
                    let reason = format!("The period is not allowed. Use one of: {}.", g.periods.join(", "));
                    return Err(bad(reason));
                }
                c.period = Some(value.into());
            }
            "filters" => {
                let dimension = dimension.unwrap_or_default();
                if !g.adjustable.iter().any(|d| d == dimension) {
                    let reason = format!("Filtering on [{dimension}] is not allowed in this embed.");
                    return Err(bad(reason));
                }
                if value.is_empty() || value.chars().count() > 500 {
                    return Err(bad(
                        "Filter values must be non-empty strings of at most 500 characters.",
                    ));
                }
                c.filters.insert(dimension.into(), value.into());
            }
            "limit" => {
                c.limit = value
                    .parse()
                    .ok()
                    .filter(|n| (1..=50).contains(n))
                    .ok_or_else(|| bad("limit must be between 1 and 50."))?;
            }
            _ => {
                if !matches!(value, "channel" | "referrer") {
                    return Err(bad("by must be channel or referrer."));
                }
                c.by = value.into();
            }
        }
    }
    Ok(c)
}

fn filters(list: &BTreeMap<String, String>) -> Vec<Filter> {
    list.iter()
        .map(|(dimension, value)| Filter {
            dimension: dimension.clone(),
            value: value.clone(),
        })
        .collect()
}

async fn query(g: &Grant, c: &Choice) -> Result<Query, Problem> {
    let ids = c.site.clone().map_or_else(|| g.site_ids(), |id| vec![id]);
    let own = match ids.as_slice() {
        [one] => g.site(one).map(|s| s.zone()),
        _ => None,
    };
    let zone = match g.zone.or(own) {
        Some(zone) => zone,
        None => installation::settings().await?.zone(),
    };
    // Locked filters come last, so a viewer's filter can never replace them.
    let mut all = c.filters.clone();
    all.extend(g.locked.clone());
    let period = c.period.as_deref().unwrap_or(&g.default_period);
    Ok(Query::new(ids, period, zone, filters(&all), "", "", now())?)
}

fn need(g: &Grant, widget: &str) -> Result<(), Refusal> {
    if g.widgets.iter().any(|w| w == widget) {
        return Ok(());
    }
    let reason = format!("This token does not allow the {widget} widget.");
    Err(forbidden("widget_not_allowed", reason))
}

fn range(q: &Query) -> Value {
    json!({"period": q.period, "from": q.from_date(), "to": q.to_date(), "timezone": q.zone.name()})
}

async fn show(request: &Request, analytics: &Analytics, g: &Grant, widget: Widget) -> Result<Value, Problem> {
    let pairs = query_pairs(request);
    let (name, allowed): (_, &[&str]) = match widget {
        Widget::Meta => ("", &[]),
        Widget::Summary => ("kpi", &["site", "period", "filters"]),
        Widget::Trend => ("trend", &["site", "period", "filters"]),
        Widget::TopPages => ("top_pages", &["site", "period", "filters", "limit"]),
        Widget::TopSources => ("top_sources", &["site", "period", "filters", "limit", "by"]),
        Widget::Realtime => ("realtime", &["site"]),
    };
    if !name.is_empty() {
        need(g, name)?;
    }
    let c = choose(&pairs, g, allowed)?;
    Ok(match widget {
        Widget::Meta => meta(g),
        Widget::Summary => {
            let q = query(g, &c).await?;
            let current = analytics.summary(&q).await?;
            let previous = analytics.summary(&q.previous()).await?;
            json!({"range": range(&q), "current": current, "previous": previous})
        }
        Widget::Trend => {
            let q = query(g, &c).await?;
            let mut points = analytics.timeseries(&q, q.interval()).await?;
            points.truncate(MAX_POINTS);
            json!({"range": range(&q), "interval": q.interval(), "points": points})
        }
        Widget::TopPages | Widget::TopSources => {
            let q = query(g, &c).await?;
            let dimension = if matches!(widget, Widget::TopPages) {
                "page"
            } else {
                &c.by
            };
            let rows = analytics.breakdown(&q, dimension, c.limit).await?;
            json!({"range": range(&q), "dimension": dimension, "rows": rows})
        }
        Widget::Realtime => {
            let ids = c.site.map_or_else(|| g.site_ids(), |id| vec![id]);
            let visitors = analytics.realtime_filtered(&ids, &filters(&g.locked)).await?;
            json!({"window": "last 5 minutes", "visitors": visitors})
        }
    })
}

fn meta(g: &Grant) -> Value {
    let sites: Vec<_> = g
        .sites
        .iter()
        .map(|s| json!({"id": s.id, "name": s.name, "domain": s.domain}))
        .collect();
    json!({"key_id": g.key.public_id, "sites": sites, "widgets": g.widgets,
        "period": {"default": g.default_period, "allowed": g.periods},
        "filters": {"adjustable": g.adjustable, "locked": g.locked.keys().collect::<Vec<_>>()},
        "origins": g.origins, "theme": g.theme, "expires_at": g.expires_at})
}
