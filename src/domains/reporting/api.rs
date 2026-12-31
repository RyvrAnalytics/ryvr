//! The read-only REST API.

use laravel::prelude::*;
use serde_json::json;

use super::access::{SCOPE_READ, authorize};
use super::input::{first, query_pairs, server_error, text};
use super::reports::{Answer, Params, Problem, Reports};
use super::{Analytics, Limiter};

pub(super) const PER_MINUTE: u32 = 120;

/// Counts requests per key, over the API and MCP together.
#[derive(Default)]
pub struct ApiLimits(pub(super) Limiter);

#[derive(Clone, Copy)]
enum Report {
    Sites,
    Compare,
    Realtime,
    Changes,
    Overview,
    Trend,
    Top,
    Goals,
}

pub(super) fn routes(route: &mut Router) {
    route.prefix("/api/v1").group(|route| {
        route.get("/sites", async |r: Request| answer(r, Report::Sites).await);
        route.get("/sites/compare", async |r: Request| answer(r, Report::Compare).await);
        route.get("/realtime", async |r: Request| answer(r, Report::Realtime).await);
        route.get("/changes", async |r: Request| answer(r, Report::Changes).await);
        route.get("/sites/{site}/overview", async |r: Request| {
            answer(r, Report::Overview).await
        });
        route.get("/sites/{site}/trend", async |r: Request| answer(r, Report::Trend).await);
        route.get("/sites/{site}/top/{dimension}", async |r: Request| {
            answer(r, Report::Top).await
        });
        route.get("/sites/{site}/goals", async |r: Request| answer(r, Report::Goals).await);
    });
}

async fn answer(request: Request, report: Report) -> Response {
    let found = async {
        let limits = laravel::resolve::<ApiLimits>().await.map_err(server_error)?;
        let key = authorize(&request, SCOPE_READ, &limits.0, PER_MINUTE)
            .await
            .map_err(|refused| *refused)?;
        let analytics = laravel::resolve::<Analytics>().await.map_err(server_error)?;
        let reports = Reports {
            analytics: &analytics,
            key: &key,
        };
        Ok::<_, Response>(run(&request, &reports, report).await)
    };
    let refuse = |status: u16, message: &str| Json(json!({"message": message})).with_status(status);
    match found.await {
        Err(refused) => refused,
        Ok(Ok(data)) => Json(json!({"data": data})).with_header("cache-control", "private, no-store"),
        Ok(Err(Problem::Missing(message))) => refuse(404, message),
        Ok(Err(Problem::Invalid(message))) => refuse(422, &message),
        Ok(Err(Problem::Failed(error))) => server_error(error),
    }
}

async fn run(request: &Request, reports: &Reports<'_>, report: Report) -> Answer {
    let pairs = query_pairs(request);
    let p = read_params(&pairs);
    let site = request.route("site").unwrap_or_default();
    match report {
        Report::Sites => reports.sites().await,
        Report::Compare => reports.compare(&p).await,
        Report::Realtime => reports.realtime().await,
        Report::Changes => reports.changes(&first(&pairs, "site"), &p).await,
        Report::Overview => reports.overview(site, &p).await,
        Report::Trend => reports.trend(site, &p).await,
        Report::Top => {
            let dimension = request.route("dimension").unwrap_or_default();
            reports.top(site, dimension, &p).await
        }
        Report::Goals => reports.goals(site, &p).await,
    }
}

fn read_params(pairs: &[(String, Vec<u8>)]) -> Params {
    let mut p = Params {
        period: first(pairs, "period"),
        from: first(pairs, "from"),
        to: first(pairs, "to"),
        interval: first(pairs, "interval"),
        limit: first(pairs, "limit").parse().unwrap_or_default(),
        ..Params::default()
    };
    if p.period.is_empty() && !p.from.is_empty() {
        p.period = "custom".into();
    }
    for (name, value) in pairs {
        if let Some(dimension) = name.strip_prefix("filters[").and_then(|d| d.strip_suffix(']')) {
            p.filters.entry(dimension.to_owned()).or_insert_with(|| text(value));
        }
        if matches!(name.as_str(), "sites[]" | "sites") {
            p.sites.push(text(value));
        }
    }
    p
}
