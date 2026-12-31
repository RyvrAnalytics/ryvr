use std::collections::HashMap;

use chrono::{DateTime, Datelike, Days, Duration, NaiveTime, Offset, TimeZone, Utc, Weekday};
use chrono_tz::Tz;
use laravel::console::{Console, command};
use laravel::model::create;
use laravel::prelude::*;
use laravel::{OrAbort, db};
use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::domains::exclusions::{self, Rule};
use crate::domains::identity::keys::{self, ApiKey};
use crate::domains::identity::{Role, User};
use crate::domains::ingestion::bots::{
    REASON_AI_AGENT, REASON_AUTOMATION, REASON_BOT, REASON_MONITOR, REASON_RULE, REASON_SPAM,
};
use crate::domains::ingestion::{geo::Place, source::resolve_source, useragent};
use crate::domains::installation;
use crate::domains::reporting::{Goal, now};
use crate::domains::sites::{Site, goals, store as sites};
use crate::platform::clickhouse::{self, Client};

const EMAIL: &str = "alex@northwind.test";
const PASSWORD: &str = "northwind-demo";
const ZONE: &str = "America/Toronto";
const DAYS: u64 = 60;
const ROWS: usize = 20_000;

struct DemoSite {
    name: &'static str,
    domain: &'static str,
    visits: f64,
    live: usize,
}

const SITES: [DemoSite; 4] = [
    demo_site("Northwind", "northwind.example", 420.0, 30),
    demo_site("Northwind Docs", "docs.northwind.example", 260.0, 14),
    demo_site("Fieldnote", "fieldnote.example", 170.0, 8),
    demo_site("Harbor Coffee", "harborcoffee.example", 90.0, 4),
];

const fn demo_site(name: &'static str, domain: &'static str, visits: f64, live: usize) -> DemoSite {
    DemoSite {
        name,
        domain,
        visits,
        live,
    }
}

type Weighted<T> = [(T, u32)];

const PAGES: &Weighted<&str> = &[
    ("/", 30),
    ("/pricing", 12),
    ("/features", 10),
    ("/blog", 8),
    ("/blog/launch-week", 6),
    ("/blog/privacy-first-analytics", 5),
    ("/docs", 7),
    ("/docs/install", 6),
    ("/about", 4),
    ("/contact", 3),
    ("/signup", 5),
    ("/login", 4),
];

/// A referrer, and the source and medium of a campaign.
const SOURCES: &Weighted<(&str, &str, &str)> = &[
    (("", "", ""), 30),
    (("https://www.google.com/", "", ""), 28),
    (("https://duckduckgo.com/", "", ""), 4),
    (("https://news.ycombinator.com/", "", ""), 5),
    (("https://www.reddit.com/r/selfhosted/", "", ""), 5),
    (("https://chatgpt.com/", "", ""), 4),
    (("https://www.perplexity.ai/", "", ""), 2),
    (("https://t.co/x", "", ""), 4),
    (("https://www.linkedin.com/", "", ""), 3),
    (("https://github.com/", "", ""), 5),
    (("", "newsletter", "email"), 4),
    (("https://www.google.com/", "google", "cpc"), 3),
];

const PLACES: &Weighted<(&str, &str)> = &[
    (("US", "New York"), 20),
    (("US", "Seattle"), 14),
    (("CA", "Toronto"), 14),
    (("GB", "London"), 10),
    (("DE", "Berlin"), 8),
    (("FR", "Paris"), 5),
    (("IN", "Bengaluru"), 6),
    (("NL", "Amsterdam"), 4),
    (("AU", "Sydney"), 4),
    (("BR", "Recife"), 3),
    (("JP", "Osaka"), 3),
    (("SE", "Malmö"), 2),
];

/// Browser, its version, system, its version, device and screen width.
type DemoClient = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    i64,
);

const CLIENTS: &Weighted<DemoClient> = &[
    (("Chrome", "131", "Windows", "10/11", "desktop", 1536), 30),
    (("Chrome", "131", "macOS", "10.15", "desktop", 1440), 16),
    (("Safari", "18", "macOS", "10.15", "desktop", 1512), 8),
    (("Safari", "18", "iOS", "18", "mobile", 393), 18),
    (("Chrome", "131", "Android", "14", "mobile", 412), 14),
    (("Firefox", "133", "Windows", "10/11", "desktop", 1920), 5),
    (("Edge", "131", "Windows", "10/11", "desktop", 1536), 6),
    (("Safari", "18", "iPadOS", "18", "tablet", 820), 1),
];

const HOURS: &Weighted<i64> = &[
    (0, 1),
    (3, 1),
    (6, 3),
    (8, 6),
    (9, 8),
    (10, 9),
    (11, 9),
    (13, 9),
    (14, 9),
    (15, 8),
    (17, 6),
    (19, 5),
    (21, 4),
    (23, 2),
];
const DEPTH: &Weighted<u32> = &[(1, 45), (2, 22), (3, 14), (4, 9), (5, 6), (7, 4)];
const PLANS: &Weighted<&str> = &[("starter", 5), ("pro", 3), ("team", 1)];
const DROPS: &Weighted<&str> = &[
    (REASON_BOT, 40),
    (REASON_AI_AGENT, 22),
    (REASON_MONITOR, 18),
    (REASON_AUTOMATION, 6),
    (REASON_RULE, 9),
    (REASON_SPAM, 3),
];

fn pick<T: Copy>(r: &mut StdRng, list: &Weighted<T>) -> T {
    let mut roll = r.random_range(0..list.iter().map(|(_, weight)| weight).sum());
    for &(value, weight) in list {
        if roll < weight {
            return value;
        }
        roll -= weight;
    }
    list[0].0
}

/// Fill an empty install with example sites and traffic.
#[command("ryvr:demo")]
async fn demo(events: Inject<Client>, console: &mut Console) -> laravel::Result<u8> {
    if User::query().exists().await? {
        console.error("This install already has accounts; the demo only fills an empty one.");
        return Ok(1);
    }
    let store = |error: clickhouse::Error| laravel::Error::msg(error.summary());
    events.migrate().await.map_err(store)?;
    let organization = organization().await?;
    let all = db::transaction(async |_| accounts_and_sites().await).await?;
    for (order, (site, demo)) in all.iter().zip(&SITES).enumerate() {
        let mut r = StdRng::seed_from_u64(1000 + order as u64);
        traffic(&events, &mut r, site, &organization, demo, order)
            .await
            .map_err(store)?;
        console.line(&site.name);
    }
    console.line(format!("Sign in as {EMAIL} with the password {PASSWORD}"));
    Ok(0)
}

/// The id that events of this install carry, which the collector makes too.
async fn organization() -> laravel::Result<String> {
    let id = Uuid::new_v4().to_string();
    db::query!("INSERT OR IGNORE INTO settings(name,value) VALUES ('organization_id',{id})")
        .insert()
        .await?;
    db::query!("SELECT value FROM settings WHERE name='organization_id'")
        .scalar()
        .await?
        .or_abort(500)
}

async fn accounts_and_sites() -> laravel::Result<Vec<Site>> {
    let mut owner = None;
    for (name, email, role) in [
        ("Alex Morgan", EMAIL, Role::Owner),
        ("Priya Shah", "priya@northwind.test", Role::Admin),
        ("Sam Lee", "sam@northwind.test", Role::Analyst),
        ("Jordan Ellis", "jordan@northwind.test", Role::Viewer),
    ] {
        let user = create!(User {
            name,
            email,
            role,
            password: PASSWORD,
        })
        .await?;
        owner.get_or_insert(user.id);
    }
    let expires = (now() + Duration::days(90)).timestamp();
    for (name, user_id, expires_at) in [
        ("Weekly report script", None, Some(expires)),
        ("Assistant over MCP", owner, None),
    ] {
        keys::add(&ApiKey {
            name: name.into(),
            user_id,
            scopes: vec![keys::SCOPE_READ.into()],
            expires_at,
            ..ApiKey::default()
        })
        .await?;
    }
    installation::save(&installation::Settings {
        name: "Northwind Studio".into(),
        timezone: ZONE.into(),
        mcp_enabled: true,
    })
    .await?;
    let mut all = Vec::new();
    for d in &SITES {
        all.push(sites::add(d.name, d.domain, ZONE).await?);
    }
    let id = |i: usize| all.get(i).map(|s| s.id.clone()).or_abort(500);
    let (main, docs) = (id(0)?, id(1)?);
    for (site, name, kind, value) in [
        (&main, "Signed up", "event", "Signup"),
        (&main, "Saw pricing", "pageview", "/pricing"),
        (&docs, "Read the install guide", "pageview", "/docs/install"),
    ] {
        goals::add_goal(&Goal {
            id: String::new(),
            site: site.clone(),
            name: name.into(),
            kind: kind.into(),
            value: value.into(),
        })
        .await?;
    }
    for (site, field, operator, value, note) in [
        ("", "ip", "cidr", "203.0.113.0/24", "Studio office network"),
        ("", "user_agent", "contains", "uptime-checker", "Our own uptime checks"),
        (&main, "path", "starts_with", "/admin", "Staff pages"),
        (&main, "hostname", "equals", "staging.northwind.example", "Staging"),
        (&main, "referrer", "contains", "free-traffic", "Referrer spam"),
    ] {
        let rule = Rule {
            field: field.into(),
            operator: operator.into(),
            value: value.into(),
            note: note.into(),
            ..Rule::default()
        };
        exclusions::store::add(site, rule).await?;
    }
    Ok(all)
}

fn midnight(now: DateTime<Utc>, zone: Tz, days_ago: u64) -> DateTime<Utc> {
    let today = now.with_timezone(&zone).date_naive();
    let civil = today
        .checked_sub_days(Days::new(days_ago))
        .unwrap_or(today)
        .and_time(NaiveTime::MIN);
    let offset = zone.offset_from_utc_datetime(&civil).fix().local_minus_utc();
    (civil - Duration::seconds(offset.into())).and_utc()
}

async fn traffic(
    events: &Client,
    r: &mut StdRng,
    site: &Site,
    organization: &str,
    demo: &DemoSite,
    order: usize,
) -> crate::platform::clickhouse::Result<()> {
    let now = now();
    let zone = site.zone();
    let token = || Uuid::new_v4().to_string();
    let mut rows = Vec::new();
    for ago in (0..DAYS).rev() {
        let day = midnight(now, zone, ago);
        let weight = match day.with_timezone(&zone).weekday() {
            Weekday::Sat | Weekday::Sun => 0.65,
            _ => 1.0,
        };
        let growth = 0.7 + 0.6 * (1.0 - ago as f64 / DAYS as f64);
        let visits = demo.visits * weight * growth * (0.85 + r.random::<f64>() * 0.3);
        for _ in 0..visits as usize {
            let mut start = day + Duration::hours(pick(r, HOURS)) + Duration::seconds(r.random_range(0..3600));
            if start > now {
                start = now - Duration::minutes(r.random_range(1..=300));
            }
            visit(&mut rows, r, site, organization, start, now);
        }
        if rows.len() > ROWS {
            events.insert("events", &rows, &token()).await?;
            rows.clear();
        }
    }
    // Inside the dashboard's five live minutes, so each one counts.
    for _ in 0..demo.live {
        let start = now - Duration::seconds(r.random_range(30..240));
        visit(&mut rows, r, site, organization, start, now);
    }
    events.insert("events", &rows, &token()).await?;
    let mut drops = Vec::new();
    for ago in 0..DAYS {
        let day = now.date_naive().checked_sub_days(Days::new(ago)).unwrap_or_default();
        for &(reason, weight) in DROPS {
            let hits = u64::from(weight) * (8 + (ago * 7 + order as u64 * 3) % 5) / (10 * (order as u64 + 1));
            drops.push(
                json!({"project_id": site.id, "day": day.to_string(), "reason": reason, "hits": hits}).to_string(),
            );
        }
    }
    events.insert("ingest_drops", &drops, &token()).await
}

fn visit(
    rows: &mut Vec<String>,
    r: &mut StdRng,
    site: &Site,
    organization: &str,
    mut at: DateTime<Utc>,
    until: DateTime<Utc>,
) {
    let (referrer, campaign, medium) = pick(r, SOURCES);
    let (browser, browser_version, os, os_version, device, width) = pick(r, CLIENTS);
    let (country, city) = pick(r, PLACES);
    let mut query = HashMap::new();
    if !campaign.is_empty() {
        for (name, value) in [
            ("utm_source", campaign),
            ("utm_medium", medium),
            ("utm_campaign", "autumn-launch"),
        ] {
            query.insert(name.as_bytes().to_vec(), value.as_bytes().to_vec());
        }
    }
    let mut id = || r.random_range(1..(1_u64 << 60));
    let mut event = Map::from_iter([
        ("project_id".to_owned(), json!(site.id)),
        ("organization_id".into(), json!(organization)),
        ("visitor_id".into(), json!(id())),
        ("session_id".into(), json!(id())),
        ("hostname".into(), json!(site.domain)),
        ("screen_width".into(), json!(width)),
        ("language".into(), json!("en-us")),
        ("revenue".into(), json!(0)),
        ("consent".into(), json!("none")),
    ]);
    let parts = [
        serde_json::to_value(Place {
            country: country.into(),
            city: city.into(),
            ..Place::default()
        }),
        serde_json::to_value(useragent::Client {
            browser: browser.into(),
            browser_version: browser_version.into(),
            os: os.into(),
            os_version: os_version.into(),
            device: device.into(),
        }),
        serde_json::to_value(resolve_source(referrer, &query, &site.hostnames())),
    ];
    for part in parts.into_iter().flatten() {
        if let Value::Object(fields) = part {
            event.extend(fields);
        }
    }
    let mut add = |when: DateTime<Utc>, name: &str, path: &str, engaged: i64, props: Value| {
        if when > until {
            return;
        }
        event.extend([
            ("ts".to_owned(), json!(when.format("%Y-%m-%d %H:%M:%S%.3f").to_string())),
            ("event_id".into(), json!(Uuid::new_v4())),
            ("name".into(), json!(name)),
            ("pathname".into(), json!(path)),
            ("engagement_ms".into(), json!(engaged)),
            ("props".into(), props),
        ]);
        rows.push(Value::Object(event.clone()).to_string());
    };
    let direct = referrer.is_empty() && campaign.is_empty();
    let mut path = if direct { "/" } else { pick(r, PAGES) };
    for _ in 0..pick(r, DEPTH) {
        let stay = r.random_range(4..=180);
        let left = at + Duration::seconds(stay);
        add(at, "pageview", path, 0, json!({}));
        add(left, "engagement", path, stay * 1000, json!({}));
        if path == "/pricing" && r.random_range(0..100) < 18 {
            let plan = pick(r, PLANS);
            add(left - Duration::seconds(1), "Signup", path, 0, json!({"plan": plan}));
        }
        if r.random_range(0..100) < 4 {
            let props = json!({"url": "https://github.com/"});
            add(at + Duration::seconds(2), "Outbound link", path, 0, props);
        }
        at = left + Duration::seconds(r.random_range(1..=5));
        path = pick(r, PAGES);
    }
}
