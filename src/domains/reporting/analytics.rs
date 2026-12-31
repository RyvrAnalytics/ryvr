use super::cache::Cache;
use super::{Error, Filter, Query, Result, SESSION_DIMENSIONS, dimension_column};
use crate::domains::text::{stored_path, trim_path};
use crate::platform::clickhouse::{Client, FrameworkTransport, Params, Transport};
use chrono::{Duration, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
};

pub(super) const MAX_BREAKDOWN_ROWS: i64 = 500;
const TOTALS: &str = "uniqIf(visitor_id, interactions > 0) AS visitors, countIf(interactions > 0) AS visits, sum(pv) AS pageviews, \
    countIf(interactions = 1) AS bounces, avgOrNullIf(duration, interactions > 0) AS avg_duration, sum(ev) AS events";

pub struct Analytics<T = FrameworkTransport> {
    ch: Client<T>,
    cache: Cache,
}

#[derive(Clone, Default, Debug, Serialize)]
pub struct Summary {
    pub visitors: i64,
    pub visits: i64,
    pub pageviews: i64,
    pub bounce_rate: f64,
    pub avg_duration: i64,
    pub views_per_visit: f64,
    pub events: i64,
}

impl Summary {
    pub fn has_traffic(&self) -> bool {
        self.visitors > 0 || self.visits > 0 || self.pageviews > 0 || self.events > 0
    }
}

#[derive(Default, Deserialize)]
struct Totals {
    #[serde(default)]
    project: String,
    visitors: i64,
    visits: i64,
    pageviews: i64,
    bounces: i64,
    avg_duration: Option<f64>,
    events: i64,
}

impl Totals {
    fn bounce_rate(&self) -> f64 {
        if self.visits == 0 {
            return 0.0;
        }
        round(self.bounces as f64 / self.visits as f64 * 100.0, 1)
    }
    fn avg(&self) -> i64 {
        self.avg_duration.unwrap_or_default().round() as i64
    }
}

#[derive(Clone, Default, Debug, Deserialize, Serialize)]
pub struct Point {
    pub bucket: String,
    pub visitors: i64,
    pub visits: i64,
    pub pageviews: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ChannelSeries {
    pub name: String,
    pub visitors: Vec<i64>,
    pub visits: Vec<i64>,
    pub pageviews: Vec<i64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Row {
    pub value: String,
    pub visitors: i64,
    pub visits: i64,
    pub pageviews: i64,
    #[serde(default)]
    pub events: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounce_rate: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PropertyRow {
    pub value: String,
    pub visitors: i64,
    pub events: i64,
}

#[derive(Clone, Default, Debug, Serialize)]
pub struct SiteRow {
    pub visitors: i64,
    pub visits: i64,
    pub pageviews: i64,
    pub bounce_rate: f64,
    pub avg_duration: i64,
    pub previous_visitors: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sparkline: Vec<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Count {
    pub value: String,
    pub visitors: i64,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Minute {
    pub minute: String,
    pub visitors: i64,
    pub pageviews: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Live {
    pub online: i64,
    pub minutes: Vec<Minute>,
    pub pages: Vec<Count>,
    pub sources: Vec<Count>,
    pub countries: Vec<Count>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Goal {
    pub id: String,
    #[serde(skip)]
    pub site: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub value: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct GoalResult {
    #[serde(flatten)]
    pub goal: Goal,
    pub visitors: i64,
    pub events: i64,
    pub rate: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Node {
    pub name: String,
    pub visits: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Link {
    pub source: String,
    pub page: String,
    pub visits: i64,
}

#[derive(Default, Debug, Serialize)]
pub struct Nodes {
    pub sources: Vec<Node>,
    pub pages: Vec<Node>,
}

#[derive(Default, Debug, Serialize)]
pub struct Flows {
    pub nodes: Nodes,
    pub links: Vec<Link>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ExportRow {
    #[serde(rename(serialize = "Time"))]
    pub time: String,
    #[serde(rename(serialize = "Name"))]
    pub name: String,
    #[serde(rename(serialize = "Hostname"))]
    pub hostname: String,
    #[serde(rename(serialize = "Pathname"))]
    pub pathname: String,
    pub referrer_domain: String,
    #[serde(rename(serialize = "Channel"))]
    pub channel: String,
    pub utm_source: String,
    pub utm_medium: String,
    pub utm_campaign: String,
    #[serde(rename(serialize = "Country"))]
    pub country: String,
    #[serde(rename(serialize = "Region"))]
    pub region: String,
    #[serde(rename(serialize = "City"))]
    pub city: String,
    #[serde(rename(serialize = "Browser"))]
    pub browser: String,
    #[serde(rename(serialize = "OS"))]
    pub os: String,
    #[serde(rename(serialize = "Device"))]
    pub device: String,
    #[serde(rename(serialize = "Language"))]
    pub language: String,
    #[serde(rename(serialize = "Props"))]
    pub props: String,
    #[serde(rename(serialize = "Revenue"))]
    pub revenue: String,
    #[serde(rename(serialize = "Currency"))]
    pub currency: String,
}

impl<T: Transport> Analytics<T> {
    pub fn new(ch: Client<T>) -> Self {
        Self {
            ch,
            cache: Cache::default(),
        }
    }

    async fn rows<R: DeserializeOwned + Clone + Send + Sync + 'static>(
        &self,
        q: &Query,
        kind: &str,
        sql: &str,
        params: &Params,
    ) -> Result<Vec<R>> {
        self.cache
            .remember(q, kind, async {
                let rows = self.ch.select(sql, params).await?;
                let keep = !rows.is_empty();
                Ok((rows, keep))
            })
            .await
    }

    pub async fn summary(&self, q: &Query) -> Result<Summary> {
        if q.sites.is_empty() {
            return Ok(Summary::default());
        }
        self.cache
            .remember(q, "summary", async {
                let (sessions, params) = sessions_sql(q)?;
                let r = self
                    .ch
                    .select::<Totals>(&format!("SELECT {TOTALS} FROM ({sessions})"), &params)
                    .await?
                    .into_iter()
                    .next()
                    .unwrap_or_default();
                let views_per_visit = if r.visits > 0 {
                    round(r.pageviews as f64 / r.visits as f64, 2)
                } else {
                    0.0
                };
                Ok((
                    Summary {
                        visitors: r.visitors,
                        visits: r.visits,
                        pageviews: r.pageviews,
                        bounce_rate: r.bounce_rate(),
                        avg_duration: r.avg(),
                        views_per_visit,
                        events: r.events,
                    },
                    r.visits > 0,
                ))
            })
            .await
    }

    pub async fn timeseries(&self, q: &Query, interval: &str) -> Result<Vec<Point>> {
        let mut by = HashMap::new();
        if !q.sites.is_empty() {
            let (predicate, mut params) = where_sql(q)?;
            params.insert("tz".into(), q.zone.name().into());
            let bucket = bucket_sql(interval);
            let sql = format!(
                "SELECT {bucket} AS bucket, uniqIf(visitor_id, name != 'engagement') AS visitors, \
                uniqIf(session_id, name != 'engagement') AS visits, countIf(name = 'pageview') AS pageviews FROM events WHERE {predicate} \
                GROUP BY bucket ORDER BY bucket"
            );
            for p in self
                .rows::<Point>(q, &format!("timeseries|{interval}"), &sql, &params)
                .await?
            {
                by.insert(p.bucket.clone(), p);
            }
        }
        Ok(q.buckets(interval)
            .into_iter()
            .map(|bucket| {
                by.get(&bucket).cloned().unwrap_or(Point {
                    bucket,
                    ..Point::default()
                })
            })
            .collect())
    }

    pub async fn channels(&self, q: &Query, interval: &str) -> Result<Vec<ChannelSeries>> {
        let buckets = q.buckets(interval);
        let mut out = Vec::<ChannelSeries>::new();
        if q.sites.is_empty() || buckets.is_empty() {
            return Ok(out);
        }
        #[derive(Clone, Deserialize)]
        struct ChannelRow {
            channel: String,
            #[serde(flatten)]
            point: Point,
        }
        let (predicate, mut params) = where_sql(q)?;
        params.insert("tz".into(), q.zone.name().into());
        let bucket = bucket_sql(interval);
        let sql = format!(
            "SELECT {bucket} AS bucket, channel, uniqIf(visitor_id, name != 'engagement') AS visitors, \
            uniqIf(session_id, name != 'engagement') AS visits, countIf(name = 'pageview') AS pageviews FROM events WHERE {predicate} \
            GROUP BY bucket, channel ORDER BY bucket, channel"
        );
        let rows = self
            .rows::<ChannelRow>(q, &format!("channels|{interval}"), &sql, &params)
            .await?;
        let n = buckets.len();
        let indices: HashMap<_, _> = buckets.into_iter().enumerate().map(|(i, b)| (b, i)).collect();
        let mut channels = HashMap::new();
        for r in rows {
            let name = if r.channel.is_empty() {
                "Direct".into()
            } else {
                r.channel
            };
            let Some(&i) = indices.get(&r.point.bucket) else {
                continue;
            };
            let c = *channels.entry(name.clone()).or_insert_with(|| {
                out.push(ChannelSeries {
                    name,
                    visitors: vec![0; n],
                    visits: vec![0; n],
                    pageviews: vec![0; n],
                });
                out.len() - 1
            });
            out[c].visitors[i] += r.point.visitors;
            out[c].visits[i] += r.point.visits;
            out[c].pageviews[i] += r.point.pageviews;
        }
        out.sort_by_cached_key(|c| Reverse(c.visits.iter().sum::<i64>()));
        Ok(out)
    }

    pub async fn breakdown(&self, q: &Query, dimension: &str, limit: i64) -> Result<Vec<Row>> {
        let limit = limit.clamp(1, MAX_BREAKDOWN_ROWS);
        let session = SESSION_DIMENSIONS.contains(&dimension);
        if !session && dimension_column(dimension).is_none() {
            return Err(Error::Dimension);
        }
        if q.sites.is_empty() {
            return Ok(Vec::new());
        }
        let (sql, mut params) = if session {
            let (sessions, params) = sessions_sql(q)?;
            (
                format!(
                    "SELECT {dimension} AS value, uniq(visitor_id) AS visitors, count() AS visits, sum(pv) AS pageviews, \
                round(countIf(interactions = 1) / count() * 100, 1) AS bounce_rate FROM ({sessions}) WHERE pv > 0 AND {dimension} != '' \
                GROUP BY value ORDER BY visits DESC, value LIMIT {{limit:UInt32}}"
                ),
                params,
            )
        } else {
            let column = dimension_column(dimension).ok_or(Error::Dimension)?;
            let (predicate, params) = where_sql(q)?;
            let (scope, order) = match dimension {
                "page" => ("name = 'pageview'", "pageviews DESC, visitors DESC"),
                "event" => ("name NOT IN ('pageview', 'engagement')", "events DESC, visitors DESC"),
                _ => ("name != 'engagement'", "visitors DESC, pageviews DESC"),
            };
            let nonempty = if dimension.starts_with("utm_") {
                format!(" AND {column} != ''")
            } else {
                String::new()
            };
            (
                format!(
                    "SELECT {column} AS value, uniq(visitor_id) AS visitors, uniq(session_id) AS visits, \
                countIf(name = 'pageview') AS pageviews, countIf(name NOT IN ('pageview', 'engagement')) AS events FROM events WHERE {predicate} \
                AND {scope}{nonempty} GROUP BY value ORDER BY {order}, value LIMIT {{limit:UInt32}}"
                ),
                params,
            )
        };
        params.insert("limit".into(), limit.into());
        self.rows(q, &format!("breakdown|{dimension}|{limit}"), &sql, &params)
            .await
    }

    pub async fn breakdowns(&self, q: &Query, dimensions: &[&str], limit: i64) -> Result<BTreeMap<String, Vec<Row>>> {
        let mut out = BTreeMap::new();
        let mut dimensions = dimensions.to_vec();
        dimensions.sort_unstable();
        dimensions.dedup();
        let mut labels = Vec::with_capacity(dimensions.len());
        for d in dimensions {
            let column = dimension_column(d).ok_or(Error::Dimension)?;
            labels.push(format!("('{d}', {column})"));
            out.insert(d.to_owned(), Vec::new());
        }
        if out.is_empty() || q.sites.is_empty() {
            return Ok(out);
        }
        let labels = labels.join(", ");
        #[derive(Clone, Deserialize)]
        struct DimensionRow {
            dimension: String,
            #[serde(flatten)]
            row: Row,
        }
        let (predicate, mut params) = where_sql(q)?;
        params.insert("limit".into(), limit.clamp(1, MAX_BREAKDOWN_ROWS).into());
        let sql = format!(
            "SELECT item.1 AS dimension, item.2 AS value, uniq(visitor_id) AS visitors, uniq(session_id) AS visits, \
            countIf(name = 'pageview') AS pageviews, countIf(name NOT IN ('pageview', 'engagement')) AS events \
            FROM events ARRAY JOIN [{labels}] AS item WHERE {predicate} AND name != 'engagement' \
            AND (item.1 != 'page' OR name = 'pageview') AND (item.1 != 'event' OR name != 'pageview') \
            AND (NOT startsWith(item.1, 'utm_') OR item.2 != '') GROUP BY dimension, value ORDER BY dimension, \
            multiIf(dimension = 'page', pageviews, dimension = 'event', events, visitors) DESC, \
            visitors DESC, pageviews DESC, value LIMIT {{limit:UInt32}} BY dimension"
        );
        for r in self
            .rows::<DimensionRow>(q, &format!("breakdowns|{labels}|{limit}"), &sql, &params)
            .await?
        {
            out.entry(r.dimension).or_default().push(r.row);
        }
        Ok(out)
    }

    pub async fn property(&self, q: &Query, event: &str, property: &str, limit: i64) -> Result<Vec<PropertyRow>> {
        if q.sites.is_empty() {
            return Ok(Vec::new());
        }
        let (predicate, mut params) = where_sql(q)?;
        params.extend([
            ("event".into(), event.into()),
            ("prop".into(), property.into()),
            ("limit".into(), limit.clamp(1, MAX_BREAKDOWN_ROWS).into()),
        ]);
        let sql = format!(
            "SELECT props[{{prop:String}}] AS value, uniq(visitor_id) AS visitors, count() AS events FROM events WHERE \
            {predicate} AND name = {{event:String}} AND mapContains(props, {{prop:String}}) GROUP BY value ORDER BY events DESC, value LIMIT {{limit:UInt32}}"
        );
        self.rows(q, &format!("props|{event:?}|{property:?}|{limit}"), &sql, &params)
            .await
    }

    pub async fn property_keys(&self, q: &Query, event: &str) -> Result<Vec<String>> {
        if q.sites.is_empty() {
            return Ok(Vec::new());
        }
        #[derive(Clone, Deserialize)]
        struct Key {
            key: String,
        }
        let (predicate, mut params) = where_sql(q)?;
        params.insert("event".into(), event.into());
        let sql = format!(
            "SELECT arrayJoin(mapKeys(props)) AS key, count() AS c FROM events WHERE {predicate} \
            AND name = {{event:String}} GROUP BY key ORDER BY c DESC, key LIMIT 50"
        );
        Ok(self
            .rows::<Key>(q, &format!("prop-keys|{event:?}"), &sql, &params)
            .await?
            .into_iter()
            .map(|r| r.key)
            .collect())
    }

    async fn site_totals(&self, q: &Query) -> Result<HashMap<String, Totals>> {
        let (sessions, params) = sessions_sql(q)?;
        let sql = format!("SELECT toString(project_id) AS project, {TOTALS} FROM ({sessions}) GROUP BY project");
        Ok(self
            .ch
            .select::<Totals>(&sql, &params)
            .await?
            .into_iter()
            .map(|r| (r.project.clone(), r))
            .collect())
    }

    pub async fn per_site(&self, q: &Query) -> Result<BTreeMap<String, SiteRow>> {
        if q.sites.is_empty() {
            return Ok(BTreeMap::new());
        }
        let interval = q.interval();
        let compared = q.compared();
        let fetch = async {
            let (current, previous) = tokio::try_join!(self.site_totals(q), self.site_totals(&compared))?;
            #[derive(Deserialize)]
            struct Spark {
                project: String,
                bucket: String,
                visitors: i64,
            }
            let (predicate, mut params) = where_sql(q)?;
            params.insert("tz".into(), q.zone.name().into());
            let bucket = bucket_sql(interval);
            let sql = format!(
                "SELECT toString(project_id) AS project, {bucket} AS bucket, uniqIf(visitor_id, name != 'engagement') AS visitors FROM events WHERE \
                {predicate} GROUP BY project, bucket"
            );
            let mut spark = HashMap::<String, HashMap<String, i64>>::new();
            for r in self.ch.select::<Spark>(&sql, &params).await? {
                spark.entry(r.project).or_default().insert(r.bucket, r.visitors);
            }
            let buckets = q.buckets(interval);
            let zero = Totals::default();
            let mut out = BTreeMap::new();
            for id in &q.sites {
                let t = current.get(id).unwrap_or(&zero);
                let line = buckets
                    .iter()
                    .map(|b| spark.get(id).and_then(|m| m.get(b)).copied().unwrap_or_default())
                    .collect();
                out.insert(
                    id.clone(),
                    SiteRow {
                        visitors: t.visitors,
                        visits: t.visits,
                        pageviews: t.pageviews,
                        bounce_rate: t.bounce_rate(),
                        avg_duration: t.avg(),
                        previous_visitors: previous.get(id).unwrap_or(&zero).visitors,
                        sparkline: line,
                    },
                );
            }
            Ok((out, !current.is_empty()))
        };
        // The comparison cutoff advances hourly even while the visible dates stay fixed.
        self.cache
            .remember(q, &format!("per-site|{interval}|{}", compared.to.timestamp()), fetch)
            .await
    }

    pub async fn now(&self, site: &str, zone: Tz) -> Result<Live> {
        const WINDOW: &str =
            "project_id = {p:UUID} AND ts >= now64(3) - INTERVAL 30 MINUTE AND ts <= now64(3) AND name != 'engagement'";
        const RECENT: &str =
            "project_id = {p:UUID} AND ts >= now64(3) - INTERVAL 5 MINUTE AND ts <= now64(3) AND name != 'engagement'";
        let fetch = async {
            let params = Params::from([("p".into(), site.into()), ("tz".into(), zone.name().into())]);
            let sql = format!(
                "SELECT formatDateTime(toStartOfMinute(toTimeZone(ts, {{tz:String}})), '%H:%i') AS minute, \
                uniq(visitor_id) AS visitors, countIf(name = 'pageview') AS pageviews FROM events WHERE {WINDOW} GROUP BY minute"
            );
            let by: HashMap<_, _> = self
                .ch
                .select::<Minute>(&sql, &params)
                .await?
                .into_iter()
                .map(|r| (r.minute.clone(), r))
                .collect();
            let now = Utc::now();
            let minutes = (0..30)
                .rev()
                .map(|i| {
                    let minute = (now - Duration::minutes(i))
                        .with_timezone(&zone)
                        .format("%H:%M")
                        .to_string();
                    by.get(&minute).cloned().unwrap_or(Minute {
                        minute,
                        ..Minute::default()
                    })
                })
                .collect();
            let top = async |column: &str, scope: &str| {
                self.ch
                    .select::<Count>(
                        &format!(
                            "SELECT {column} AS value, uniq(visitor_id) AS visitors FROM events WHERE {scope} \
                    GROUP BY value ORDER BY visitors DESC, value LIMIT 10"
                        ),
                        &params,
                    )
                    .await
            };
            let pages = top("pathname", &format!("{RECENT} AND name = 'pageview'")).await?;
            let sources = top("if(referrer_domain = '', channel, referrer_domain)", WINDOW).await?;
            let countries = top("country", WINDOW).await?;
            let online = self
                .realtime(&[site.to_owned()])
                .await?
                .get(site)
                .copied()
                .unwrap_or_default();
            Ok((
                Live {
                    online,
                    minutes,
                    pages,
                    sources,
                    countries,
                },
                true,
            ))
        };
        self.cache
            .cached(format!("now|{site}|{zone}"), Duration::seconds(5), Utc::now(), fetch)
            .await
    }

    pub async fn has_data(&self, site: &str) -> Result<bool> {
        self.cache
            .cached(format!("has-data|{site}"), Duration::hours(24), Utc::now(), async {
                #[derive(Deserialize)]
                struct Found {}
                let rows = self
                    .ch
                    .select::<Found>(
                        "SELECT 1 AS found FROM events WHERE project_id = {p:UUID} AND name != 'engagement' LIMIT 1",
                        &Params::from([("p".into(), site.into())]),
                    )
                    .await?;
                Ok((!rows.is_empty(), !rows.is_empty()))
            })
            .await
    }

    pub async fn realtime(&self, sites: &[String]) -> Result<BTreeMap<String, i64>> {
        if sites.is_empty() {
            return Ok(BTreeMap::new());
        }
        self.cache
            .cached(format!("rt|{sites:?}"), Duration::seconds(15), Utc::now(), async {
                #[derive(Deserialize)]
                struct Online {
                    project: String,
                    visitors: i64,
                }
                let rows = self
                    .ch
                    .select::<Online>(
                        "SELECT toString(project_id) AS project, uniq(visitor_id) AS visitors FROM events \
                WHERE project_id IN {projects:Array(UUID)} AND ts >= now64(3) - INTERVAL 5 MINUTE AND ts <= now64(3) GROUP BY project",
                        &Params::from([("projects".into(), sites.to_vec().into())]),
                    )
                    .await?;
                Ok((rows.into_iter().map(|r| (r.project, r.visitors)).collect(), true))
            })
            .await
    }

    pub async fn realtime_filtered(&self, sites: &[String], filters: &[Filter]) -> Result<i64> {
        if sites.is_empty() {
            return Ok(0);
        }
        let now = Utc::now();
        let mut q = Query::new(sites.to_vec(), "today", chrono_tz::UTC, filters.to_vec(), "", "", now)?;
        let key = format!("rtf|{sites:?}|{:?}", q.filters());
        q.from = now - Duration::minutes(5);
        q.to = now + Duration::milliseconds(1);
        let fetch = async {
            #[derive(Deserialize)]
            struct Online {
                visitors: i64,
            }
            let (predicate, params) = where_sql(&q)?;
            let sql = format!(
                "SELECT sum(v) AS visitors FROM (SELECT uniq(visitor_id) AS v FROM events WHERE {predicate} GROUP BY project_id)"
            );
            let rows = self.ch.select::<Online>(&sql, &params).await?;
            Ok((rows.first().map_or(0, |r| r.visitors), !rows.is_empty()))
        };
        self.cache.cached(key, Duration::seconds(10), now, fetch).await
    }

    pub async fn drops(&self, q: &Query) -> Result<BTreeMap<String, i64>> {
        if q.sites.is_empty() {
            return Ok(BTreeMap::new());
        }
        #[derive(Clone, Deserialize)]
        struct DropCount {
            reason: String,
            hits: i64,
        }
        let rows = self
            .rows::<DropCount>(
                q,
                "drops",
                "SELECT reason, sum(hits) AS hits FROM ingest_drops WHERE project_id IN {projects:Array(UUID)} \
            AND day >= toDate({from:DateTime64(3)}) AND day <= toDate({to:DateTime64(3)} - INTERVAL 1 SECOND) GROUP BY reason",
                &range_params(q),
            )
            .await?;
        Ok(rows.into_iter().map(|r| (r.reason, r.hits)).collect())
    }

    pub async fn goals(&self, q: &Query, goals: &[Goal]) -> Result<Vec<GoalResult>> {
        let goals: Vec<_> = goals.iter().filter(|g| q.sites.contains(&g.site)).collect();
        if goals.is_empty() {
            return Ok(Vec::new());
        }
        let row = self
            .cache
            .remember(q, &format!("goals|{goals:?}"), async {
                let (predicate, mut params) = where_sql(q)?;
                let mut selects = vec!["uniqIf(visitor_id, name != 'engagement') AS total".to_string()];
                for (i, g) in goals.iter().enumerate() {
                    params.insert(format!("gp{i}"), g.site.as_str().into());
                    let condition = if g.kind == "event" {
                        params.insert(format!("g{i}"), g.value.as_str().into());
                        format!("project_id = {{gp{i}:UUID}} AND name = {{g{i}:String}}")
                    } else {
                        params.insert(format!("g{i}"), like_pattern(&stored_path(&g.value)).into());
                        format!("project_id = {{gp{i}:UUID}} AND name = 'pageview' AND pathname LIKE {{g{i}:String}}")
                    };
                    selects.push(format!(
                        "uniqIf(visitor_id, {condition}) AS v{i}, countIf({condition}) AS e{i}"
                    ));
                }
                let sql = format!("SELECT {} FROM events WHERE {predicate}", selects.join(", "));
                let row = self
                    .ch
                    .select::<HashMap<String, i64>>(&sql, &params)
                    .await?
                    .into_iter()
                    .next()
                    .unwrap_or_default();
                let keep = row.get("total").copied().unwrap_or_default() > 0;
                Ok((row, keep))
            })
            .await?;
        let total = row.get("total").copied().unwrap_or_default();
        Ok(goals
            .into_iter()
            .enumerate()
            .map(|(i, g)| {
                let visitors = row.get(&format!("v{i}")).copied().unwrap_or_default();
                let events = row.get(&format!("e{i}")).copied().unwrap_or_default();
                let rate = if total > 0 {
                    round(visitors as f64 / total as f64 * 100.0, 2)
                } else {
                    0.0
                };
                GoalResult {
                    goal: g.clone(),
                    visitors,
                    events,
                    rate,
                }
            })
            .collect())
    }

    pub async fn flows(&self, q: &Query) -> Result<Flows> {
        if q.sites.is_empty() {
            return Ok(Flows::default());
        }
        #[derive(Clone, Deserialize)]
        struct FlowRow {
            channel: String,
            entry_page: String,
            visits: i64,
        }
        let (sessions, params) = sessions_sql(q)?;
        let sql = format!(
            "SELECT visit_channel AS channel, entry_page, count() AS visits FROM ({sessions}) \
            WHERE pv > 0 AND entry_page != '' GROUP BY channel, entry_page ORDER BY visits DESC, channel, entry_page LIMIT 2000"
        );
        let rows = self.rows::<FlowRow>(q, "flows", &sql, &params).await?;
        let mut channels = HashMap::new();
        let mut pages = HashMap::new();
        for r in &rows {
            *channels.entry(r.channel.clone()).or_default() += r.visits;
            *pages.entry(r.entry_page.clone()).or_default() += r.visits;
        }
        let channels = nodes(channels);
        let pages = nodes(pages);
        let mut links = BTreeMap::new();
        let mut sources = HashMap::new();
        let mut landings = HashMap::new();
        for r in rows {
            let source = if channels.iter().take(5).any(|n| n.name == r.channel) {
                r.channel
            } else {
                "Other".into()
            };
            let page = if pages.iter().take(6).any(|n| n.name == r.entry_page) {
                r.entry_page
            } else {
                "Other pages".into()
            };
            *sources.entry(source.clone()).or_default() += r.visits;
            *landings.entry(page.clone()).or_default() += r.visits;
            *links.entry((source, page)).or_default() += r.visits;
        }
        let mut links: Vec<_> = links
            .into_iter()
            .map(|((source, page), visits)| Link { source, page, visits })
            .collect();
        links.sort_by_cached_key(|l| (Reverse(l.visits), format!("{}{}", l.source, l.page)));
        Ok(Flows {
            nodes: Nodes {
                sources: nodes(sources),
                pages: nodes(landings),
            },
            links,
        })
    }

    pub async fn export(&self, q: &Query, limit: i64) -> Result<Vec<ExportRow>> {
        if q.sites.is_empty() {
            return Ok(Vec::new());
        }
        let (predicate, mut params) = where_sql(q)?;
        params.extend([("tz".into(), q.zone.name().into()), ("limit".into(), limit.into())]);
        let sql = format!(
            "SELECT formatDateTime(toTimeZone(ts, {{tz:String}}), '%Y-%m-%d %H:%i:%S') AS time, name, \
            hostname, pathname, referrer_domain, channel, utm_source, utm_medium, utm_campaign, country, region, city, \
            browser, os, device, language, toJSONString(props) AS props, toString(revenue) AS revenue, currency FROM events WHERE {predicate} \
            AND name != 'engagement' ORDER BY ts DESC LIMIT {{limit:UInt32}}"
        );
        Ok(self.ch.select(&sql, &params).await?)
    }
}

fn nodes(tally: HashMap<String, i64>) -> Vec<Node> {
    let mut out: Vec<_> = tally.into_iter().map(|(name, visits)| Node { name, visits }).collect();
    out.sort_by(|a, b| b.visits.cmp(&a.visits).then_with(|| a.name.cmp(&b.name)));
    out
}

fn sessions_sql(q: &Query) -> Result<(String, Params)> {
    // A page or event can match just one interaction in a longer visit. Count
    // matching views and events, but measure bounces and time across the visit.
    // Keep both site and time boundaries on the scan.
    if q.filters()
        .iter()
        .any(|f| matches!(f.dimension.as_str(), "page" | "event"))
    {
        let (filters, params) = filter_sql(q)?;
        return Ok((
            format!(
                "WITH ({filters}) AS matched SELECT project_id, session_id, any(visitor_id) AS visitor_id, \
                countIf(name = 'pageview' AND matched) AS pv, \
                countIf(name NOT IN ('pageview', 'engagement') AND matched) AS ev, \
                countIf(name != 'engagement') AS interactions, \
                greatest(dateDiff('second', min(ts), max(ts)), intDiv(sum(engagement_ms), 1000)) AS duration, \
                argMinIf(pathname, ts, name = 'pageview' AND matched) AS entry_page, \
                argMaxIf(pathname, ts, name = 'pageview' AND matched) AS exit_page, \
                anyIf(channel, matched) AS visit_channel FROM events WHERE {RANGE} \
                GROUP BY project_id, session_id HAVING pv > 0 OR ev > 0"
            ),
            params,
        ));
    }
    let (predicate, params) = where_sql(q)?;
    Ok((
        format!(
            "SELECT project_id, session_id, any(visitor_id) AS visitor_id, \
        countIf(name = 'pageview') AS pv, countIf(name NOT IN ('pageview', 'engagement')) AS ev, \
        countIf(name != 'engagement') AS interactions, \
        greatest(dateDiff('second', min(ts), max(ts)), intDiv(sum(engagement_ms), 1000)) AS duration, \
        argMinIf(pathname, ts, name = 'pageview') AS entry_page, argMaxIf(pathname, ts, name = 'pageview') AS exit_page, \
        any(channel) AS visit_channel FROM events WHERE {predicate} GROUP BY project_id, session_id"
        ),
        params,
    ))
}

fn range_params(q: &Query) -> Params {
    Params::from([
        ("projects".into(), q.sites.clone().into()),
        ("from".into(), q.from.into()),
        ("to".into(), q.to.into()),
    ])
}

const RANGE: &str = "project_id IN {projects:Array(UUID)} AND ts >= {from:DateTime64(3)} AND ts < {to:DateTime64(3)}";

fn where_sql(q: &Query) -> Result<(String, Params)> {
    let (filters, params) = filter_sql(q)?;
    let sql = if filters.is_empty() {
        RANGE.to_owned()
    } else {
        format!("{RANGE} AND {filters}")
    };
    Ok((sql, params))
}

fn filter_sql(q: &Query) -> Result<(String, Params)> {
    let mut params = range_params(q);
    let mut sql = String::new();
    for (i, f) in q.filters().iter().enumerate() {
        let column = dimension_column(&f.dimension).ok_or(Error::Dimension)?;
        let negate = f.value.starts_with('!');
        let value = f.value.strip_prefix('!').unwrap_or(&f.value);
        let value = if f.dimension == "page" { trim_path(value) } else { value };
        let pattern = f.dimension == "page" && value.contains('*');
        let op = match (pattern, negate) {
            (true, true) => "NOT LIKE",
            (true, false) => "LIKE",
            (false, true) => "!=",
            (false, false) => "=",
        };
        let param = if pattern { like_pattern(value) } else { value.into() };
        params.insert(format!("f{i}"), param.into());
        if i > 0 {
            sql.push_str(" AND ");
        }
        sql.push_str(&format!("{column} {op} {{f{i}:String}}"));
    }
    Ok((sql, params))
}

fn like_pattern(glob: &str) -> String {
    glob.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
        .replace('*', "%")
}

fn bucket_sql(interval: &str) -> &'static str {
    match interval {
        "hour" => "formatDateTime(toStartOfHour(toTimeZone(ts, {tz:String})), '%Y-%m-%d %H:00')",
        "day" => "formatDateTime(toDate(ts, {tz:String}), '%Y-%m-%d')",
        _ => "formatDateTime(toStartOfMonth(toDate(ts, {tz:String})), '%Y-%m')",
    }
}

pub(super) fn round(v: f64, places: i32) -> f64 {
    let factor = 10_f64.powi(places);
    (v * factor).round() / factor
}
