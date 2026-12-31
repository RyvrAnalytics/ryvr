use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use laravel::{OrAbort, Result, db};
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};
use tokio::sync::OnceCell;
use uuid::Uuid;

use super::bots::*;
use super::geo::Geo;
use super::hit_url::{page_path, parse_query, split_url, truncate};
use super::limits::{Capacity, Limiter, locked};
use super::rules::Rules;
use super::source::resolve_source;
use super::spam::Spam;
use super::store;
use super::useragent::parse_user_agent;
use super::visitor::visitor_id;
use crate::config::Ryvr;
use crate::domains::sites::{Site, normalize_host};

pub(super) const BODY_LIMIT: usize = 8192;

pub(super) fn now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(laravel::now().timestamp().as_millisecond()).unwrap_or(DateTime::UNIX_EPOCH)
}

pub(super) fn event_id(at: DateTime<Utc>) -> Uuid {
    uuid::Builder::from_unix_timestamp_millis(at.timestamp_millis() as u64, &rand::random()).into_uuid()
}

#[derive(Serialize, Deserialize, Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct DropRow {
    pub project_id: String,
    pub day: String,
    pub reason: String,
}

pub(super) struct Hit<'a> {
    pub payload: Value,
    pub site: &'a Site,
    pub ip: IpAddr,
    pub ua: &'a str,
    pub language: &'a str,
    pub country: &'a str,
    pub at: DateTime<Utc>,
    pub id: Uuid,
    pub claim: bool,
}

#[derive(PartialEq, Eq)]
pub(super) enum Outcome {
    Accepted,
    Dropped,
    Invalid,
}

type DaySalt = (String, Arc<OnceCell<String>>);

pub struct Collector {
    pub(super) config: Ryvr,
    organization: String,
    geo: Geo,
    spam: Spam,
    rules: Rules,
    salt: Mutex<Option<DaySalt>>,
    capacity: Capacity,
    limiter: Mutex<Limiter>,
    pub(super) shed: Mutex<BTreeMap<DropRow, u64>>,
}

impl Collector {
    pub async fn new(config: Ryvr) -> Result<Self> {
        let geo = Geo::new(
            config
                .geoip_database
                .as_deref()
                .filter(|p| !p.is_empty())
                .map(Into::into),
        );
        // A location database is optional, including while it is being installed.
        let _ = geo.reload().await;
        let spam = Spam::new(
            config
                .referrer_spam_file
                .as_deref()
                .filter(|p| !p.is_empty())
                .map(Into::into),
        );
        // A broken extra list must not stop collection: the one that ships still applies.
        let _ = spam.reload().await;
        let rules = Rules::default();
        rules.reload().await?;
        Ok(Self {
            config,
            organization: store::organization().await?,
            geo,
            spam,
            rules,
            salt: Mutex::default(),
            capacity: Capacity::default(),
            limiter: Mutex::default(),
            shed: Mutex::default(),
        })
    }

    pub(super) async fn refresh(&self) -> Result<()> {
        self.rules.reload().await?;
        if let Err(error) = self.spam.reload().await {
            laravel::report(error);
        }
        self.geo.reload().await
    }

    pub(super) fn allow(&self, ip: Option<IpAddr>, key: &str, limit: u32) -> bool {
        locked(&self.limiter).allow(ip, key, limit, now().timestamp())
    }

    async fn day_salt(&self, day: &str) -> Result<String> {
        let cell = {
            let mut stored = locked(&self.salt);
            if stored.as_ref().is_none_or(|(d, _)| d != day) {
                *stored = Some((day.into(), Arc::default()));
            }
            stored.as_ref().map(|(_, c)| c.clone()).or_abort(500)?
        };
        cell.get_or_try_init(|| store::salt(day)).await.cloned()
    }

    pub(super) async fn record(&self, hit: Hit<'_>) -> Result<Outcome> {
        let p = &hit.payload;
        let raw = text(&p["u"]);
        let Some(url) = split_url(truncate(&raw, 2048)).filter(|u| matches!(u.scheme.as_str(), "http" | "https"))
        else {
            return Ok(Outcome::Invalid);
        };
        let host = normalize_host(url.host);
        let path = page_path(&url, hit.site.hash_routing);
        let ua = truncate(hit.ua, 512);
        let ip = hit.ip.to_string();
        let src = resolve_source(
            truncate(&text(&p["r"]), 2048),
            &parse_query(url.query),
            &hit.site.hostnames(),
        );
        let mut place = self.geo.locate(hit.ip);
        if place.country.is_empty() {
            place.country = hit.country.to_owned();
        }
        let agent = classify_agent(ua);
        let reason = if !hit.site.accepts(&host) {
            REASON_HOSTNAME
        } else if truthy(&p["wd"]) {
            REASON_AUTOMATION
        } else if !agent.is_empty() {
            agent
        } else if self.spam.is_spam(&src.referrer_domain) {
            REASON_SPAM
        } else if self.rules.excludes(
            &hit.site.id,
            &[
                ("ip", &ip),
                ("user_agent", ua),
                ("path", &path),
                ("hostname", &host),
                ("referrer", &src.referrer_domain),
                ("country", &place.country),
            ],
        ) {
            REASON_RULE
        } else {
            ""
        };

        let now = now();
        let site = &hit.site.id;
        let drop_row = |reason: &str| DropRow {
            project_id: site.clone(),
            day: now.date_naive().to_string(),
            reason: reason.into(),
        };
        let Some(slot) = self
            .capacity
            .reserve(
                now.timestamp_millis(),
                self.config.max_buffered,
                self.config.max_data_mb,
            )
            .await?
        else {
            *locked(&self.shed).entry(drop_row(REASON_SHED)).or_default() += 1;
            return Ok(Outcome::Dropped);
        };
        if !reason.is_empty() {
            let data = serde_json::to_string(&drop_row(reason))?;
            db::query!("INSERT INTO queue(kind,data) VALUES ('drop',{data})")
                .insert()
                .await?;
            slot.commit();
            return Ok(Outcome::Dropped);
        }

        let salt = self.day_salt(&hit.at.date_naive().to_string()).await?;
        let visitor = visitor_id(salt, site, &ip, ua);
        let width = bounded(&p["w"], 65535.0);
        let mut name = text(&p["n"]);
        name.retain(|c| !c.is_control());
        let name = truncate(name.trim(), 120);
        let name = if name.is_empty() { "pageview" } else { name };
        let revenue = p["$"]
            .as_f64()
            .map(|v| format!("{:.4}", v.clamp(0.0, 1e12)))
            .unwrap_or_else(|| "0".into());
        let currency = text(&p["cur"]).to_ascii_uppercase();
        let currency = if p["$"].is_number() && code(&currency, 3) {
            &currency
        } else {
            ""
        };
        let mut event = serde_json::json!({
            "project_id":site, "organization_id":&self.organization, "event_id":hit.id.to_string(),
            "ts":hit.at.format("%Y-%m-%d %H:%M:%S%.3f").to_string(), "visitor_id":visitor.parse::<u64>()?,
            "hostname":host, "pathname":path, "name":name, "screen_width":width, "language":hit.language,
            "props":props(&p["p"]), "currency":currency, "revenue":revenue.parse::<Number>()?,
            "engagement_ms":if name == "engagement" { bounded(&p["e"], 3_600_000.0) } else { 0 },
            "consent":p["c"].as_str().filter(|v| matches!(*v,"granted"|"denied"|"minimal")).unwrap_or("none")
        });
        let fields = event.as_object_mut().or_abort(500)?;
        for part in [
            serde_json::to_value(place)?,
            serde_json::to_value(parse_user_agent(ua, width))?,
        ] {
            if let Value::Object(map) = part {
                fields.extend(map);
            }
        }
        let time = now.timestamp();
        let expires = time.saturating_add(self.config.session_timeout_minutes.saturating_mul(60));
        let accepted = db::transaction(async |tx| {
            if hit.claim {
                let claim = format!("{site}:{}", hit.id);
                let until = time + 86400;
                if db::query!(
                    tx,
                    "INSERT OR IGNORE INTO seen_events(id,expires_at) VALUES ({claim},{until})"
                )
                .update()
                .await?
                    == 0
                {
                    return Ok(false);
                }
            }
            let (session, source) = store::session(tx, site, &visitor, &src, time, expires).await?;
            let fields = event.as_object_mut().or_abort(500)?;
            fields.insert("session_id".into(), Value::from(session));
            if let Value::Object(map) = serde_json::to_value(source)? {
                fields.extend(map);
            }
            let data = serde_json::to_string(&event)?;
            db::query!(tx, "INSERT INTO queue(kind,data) VALUES ('event',{data})")
                .insert()
                .await?;
            Ok(true)
        })
        .await?;
        if accepted {
            slot.commit();
            Ok(Outcome::Accepted)
        } else {
            Ok(Outcome::Dropped)
        }
    }
}

pub(super) fn code(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_uppercase())
}

/// The language a browser asks for first, with its region when it names one: "de" or "en-ca".
pub(super) fn language(header: &str) -> String {
    let first = header.split([',', ';']).next().unwrap_or_default().trim();
    let two_letters = |s: &&str| s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic());
    let mut parts = first.split('-');
    let Some(language) = parts.next().filter(two_letters) else {
        return String::new();
    };
    // A script may stand between them, as in zh-Hans-CN.
    match parts.find(two_letters) {
        Some(region) => format!("{language}-{region}").to_ascii_lowercase(),
        None => language.to_ascii_lowercase(),
    }
}

pub(super) fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.as_f64().map(|v| v.to_string()).unwrap_or_default(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.0),
        Value::String(s) => !s.is_empty() && s != "0",
        _ => false,
    }
}

fn bounded(v: &Value, max: f64) -> i64 {
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .unwrap_or_default()
        .clamp(0.0, max) as i64
}

fn props(v: &Value) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Some(map) = v.as_object() {
        let mut keys: Vec<_> = map.keys().collect();
        keys.sort_unstable();
        for k in keys {
            let key = truncate(k.trim(), 64);
            if !key.is_empty() && !matches!(map[k], Value::Array(_) | Value::Object(_)) {
                out.insert(key.to_owned(), truncate(&text(&map[k]), 512).to_owned());
                if out.len() == 30 {
                    break;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_language_a_browser_asks_for() {
        for (header, want) in [
            ("en-CA,en;q=0.9", "en-ca"),
            ("de,en-US;q=0.7,en;q=0.3", "de"),
            ("fr;q=0.8", "fr"),
            ("zh-Hans-CN, zh;q=0.9", "zh-cn"),
            ("fil-PH", ""),
            ("*", ""),
            ("\u{e9}\u{e9}", ""),
            ("", ""),
        ] {
            assert_eq!(language(header), want, "{header}");
        }
    }
}
