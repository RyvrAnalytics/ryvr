use app::domains::reporting::{Analytics, DIMENSION_NAMES, Filter, Goal, Node, Query, SESSION_DIMENSIONS};
use app::platform::clickhouse::{self, Client, Params, Transport};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};
use std::{collections::BTreeMap, env, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use url::{Position, Url};

const DATABASE: &str = "ryvr_test_analytics";
const SITE: &str = "01960000-0000-7000-8000-000000000001";

#[derive(Clone)]
struct TestHttp;

impl Transport for TestHttp {
    async fn post(
        &self,
        url: &str,
        query: &BTreeMap<String, String>,
        headers: [(&str, &str); 2],
        body: String,
    ) -> clickhouse::Result<(u16, String)> {
        // HTTP/1.0 delimits the response by closing the socket.
        let send = async {
            let mut url = Url::parse(url).unwrap();
            assert_eq!(url.scheme(), "http");
            url.query_pairs_mut().extend_pairs(query);
            let mut stream =
                TcpStream::connect((url.host_str().unwrap(), url.port_or_known_default().unwrap())).await?;
            let mut request = format!(
                "POST {} HTTP/1.0\r\nHost: {}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n",
                &url[Position::BeforePath..],
                &url[Position::BeforeHost..Position::AfterPort],
                body.len()
            );
            for (k, v) in headers {
                assert!(!v.contains(['\r', '\n']));
                request.push_str(&format!("{k}: {v}\r\n"));
            }
            request.push_str("\r\n");
            request.push_str(&body);
            stream.write_all(request.as_bytes()).await?;
            let mut response = String::new();
            stream.read_to_string(&mut response).await?;
            let (head, body) = response.split_once("\r\n\r\n").expect("complete HTTP response");
            let status = head
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse()
                .unwrap();
            Ok::<_, std::io::Error>((status, body.to_owned()))
        };
        tokio::time::timeout(Duration::from_secs(30), send)
            .await
            .map_err(|e| clickhouse::Error::Transport(e.to_string()))?
            .map_err(|e| clickhouse::Error::Transport(e.to_string()))
    }
}

#[derive(Deserialize)]
struct Case {
    sites: Vec<String>,
    zone: String,
    from: String,
    to: String,
    filters: Filters,
    #[serde(flatten)]
    expected: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Filters {
    Map(BTreeMap<String, String>),
    Empty([(); 0]),
}

impl Case {
    fn query(&self) -> Query {
        let filters = match &self.filters {
            Filters::Map(m) => m
                .iter()
                .map(|(k, v)| Filter {
                    dimension: k.clone(),
                    value: v.clone(),
                })
                .collect(),
            Filters::Empty([]) => vec![],
        };
        Query::new(
            self.sites.clone(),
            "custom",
            self.zone.parse().unwrap(),
            filters,
            &self.from,
            &self.to,
            Utc::now(),
        )
        .unwrap()
    }
}

// The recorded answers omit zero events and encode empty collections both ways.
fn normal(v: Value) -> Value {
    match v {
        Value::Object(map) => {
            let map: serde_json::Map<_, _> = map
                .into_iter()
                .filter(|(k, x)| !(k == "events" && x.as_f64() == Some(0.0)))
                .map(|(k, x)| (k, normal(x)))
                .filter(|(_, x)| !x.is_null())
                .collect();
            if map.is_empty() {
                Value::Null
            } else {
                Value::Object(map)
            }
        }
        Value::Array(items) if items.is_empty() => Value::Null,
        Value::Array(items) => Value::Array(items.into_iter().map(normal).collect()),
        Value::Number(n) => Value::Number(Number::from_f64(n.as_f64().unwrap()).unwrap()),
        other => other,
    }
}

fn check(i: usize, case: &Case, field: &str, got: impl Serialize) {
    assert_eq!(
        normal(serde_json::to_value(got).unwrap()),
        normal(case.expected[field].clone()),
        "case {i}, {field}"
    );
}

async fn fixture_case(a: &Analytics<TestHttp>, i: usize, case: &Case) -> app::domains::reporting::Result<()> {
    let q = case.query();
    let interval = q.interval();
    check(i, case, "interval", interval);
    check(i, case, "buckets", q.buckets(interval));
    check(i, case, "from_date", q.from_date());
    let summary = a.summary(&q).await?;
    check(i, case, "summary", &summary);
    check(i, case, "previous", a.summary(&q.previous()).await?);
    check(i, case, "series", a.timeseries(&q, interval).await?);
    let channels: Vec<Node> = a
        .channels(&q, interval)
        .await?
        .into_iter()
        .map(|c| Node {
            name: c.name,
            visits: c.visits.iter().sum(),
        })
        .collect();
    check(i, case, "channels", channels);
    let mut breakdowns = BTreeMap::new();
    for d in [
        "page",
        "channel",
        "referrer",
        "country",
        "city",
        "event",
        "utm_campaign",
        "browser",
        "entry_page",
        "exit_page",
    ] {
        breakdowns.insert(d, a.breakdown(&q, d, 20).await?);
    }
    check(i, case, "breakdowns", &breakdowns);
    check(
        i,
        case,
        "batched",
        a.breakdowns(&q, &["page", "event", "utm_campaign", "channel"], 20)
            .await?,
    );
    check(i, case, "per_site", a.per_site(&q).await?);
    check(i, case, "drops", a.drops(&q).await?);
    let goals: Vec<_> = [("pageview", "/blog/*"), ("event", "Signup"), ("pageview", "/pricing")]
        .into_iter()
        .enumerate()
        .map(|(i, (kind, value))| Goal {
            id: format!("g{i}"),
            name: format!("g{i}"),
            site: SITE.into(),
            kind: kind.into(),
            value: value.into(),
        })
        .collect();
    check(i, case, "goals", a.goals(&q, &goals).await?);
    let flows = a.flows(&q).await?;
    check(i, case, "flow_total", flows.links.iter().map(|l| l.visits).sum::<i64>());
    check(i, case, "flow_sources", flows.nodes.sources);
    check(i, case, "keys", a.property_keys(&q, "Signup").await?);
    check(i, case, "plan", a.property(&q, "Signup", "plan", 20).await?);
    check(i, case, "changes", a.changes(&q).await?);
    let events: i64 = breakdowns["event"].iter().map(|r| r.events).sum();
    let rows = a.export(&q, 100_000).await?;
    assert_eq!(rows.len() as i64, summary.pageviews + events, "case {i}, export");
    Ok(())
}

async fn filter_queries(a: &Analytics<TestHttp>, dimension: &str, value: &str) -> app::domains::reporting::Result<()> {
    let q = Query::new(
        vec![SITE.into()],
        "custom",
        chrono_tz::UTC,
        vec![Filter {
            dimension: dimension.into(),
            value: value.into(),
        }],
        "2026-03-31",
        "2026-04-29",
        Utc::now(),
    )?;
    a.summary(&q).await?;
    a.timeseries(&q, "day").await?;
    a.channels(&q, "day").await?;
    a.breakdowns(&q, DIMENSION_NAMES, 5).await?;
    a.flows(&q).await?;
    a.per_site(&q).await?;
    a.changes(&q).await?;
    a.export(&q, 10).await?;
    for d in SESSION_DIMENSIONS.iter().chain(DIMENSION_NAMES) {
        a.breakdown(&q, d, 5).await?;
    }
    Ok(())
}

#[tokio::test]
async fn reporting_matches_recorded_answers() {
    let (Ok(url), Ok(user), Ok(password)) = (
        env::var("RYVR_TEST_CLICKHOUSE_URL"),
        env::var("RYVR_TEST_CLICKHOUSE_USER"),
        env::var("RYVR_TEST_CLICKHOUSE_PASSWORD"),
    ) else {
        eprintln!("Skipping the live reporting test because the ClickHouse test settings are absent");
        return;
    };
    if url.is_empty() {
        eprintln!("Skipping the live reporting test because RYVR_TEST_CLICKHOUSE_URL is empty");
        return;
    }
    let http = TestHttp;
    let admin = Client::with_transport(&url, "default", &user, &password, http.clone());
    admin
        .exec("DROP DATABASE IF EXISTS ryvr_test_analytics", &Params::new())
        .await
        .unwrap();
    admin
        .exec("CREATE DATABASE ryvr_test_analytics", &Params::new())
        .await
        .unwrap();
    let ch = Client::with_transport(&url, DATABASE, &user, &password, http);
    ch.ping().await.unwrap();
    println!("ClickHouse {} on {DATABASE}", ch.version().await.unwrap());
    assert_eq!(ch.migrate().await.unwrap().len(), 5);
    assert!(ch.migrate().await.unwrap().is_empty());
    let params = Params::from([("v".into(), "tab\t newline\n back\\slash 'quote' é".into())]);
    let round_trip = ch.exec(
        "SELECT {v:String} = concat('tab', char(9), ' newline', char(10), ' back', char(92), 'slash ', char(39), 'quote', char(39), ' é')",
        &params,
    ).await.unwrap();
    assert_eq!(round_trip, "1\n");
    check_live_client(&ch).await;
    for sql in include_str!("data/reporting.sql")
        .split(';')
        .filter(|s| !s.trim().is_empty())
    {
        ch.exec(sql, &Params::new()).await.unwrap();
    }
    let cases: Vec<Case> = serde_json::from_str(include_str!("data/reporting.json")).unwrap();
    assert!(cases.len() >= 8);
    let a = Analytics::new(ch);
    for (i, case) in cases.iter().enumerate() {
        fixture_case(&a, i, case)
            .await
            .unwrap_or_else(|e| panic!("case {i}: {e}"));
    }
    println!("{} live fixture cases passed", cases.len());
    // Every signup in this fixture ends a four-hit session, 111 seconds
    // after the first pageview. The event filter should not turn it into a bounce.
    let signups = Query::new(
        vec![SITE.into()],
        "custom",
        chrono_tz::UTC,
        vec![Filter {
            dimension: "event".into(),
            value: "Signup".into(),
        }],
        "2026-03-01",
        "2026-05-01",
        Utc::now(),
    )
    .unwrap();
    let summary = a.summary(&signups).await.unwrap();
    assert!(summary.events > 0);
    assert_eq!(summary.events, summary.visits);
    assert_eq!(summary.pageviews, 0);
    assert_eq!(summary.bounce_rate, 0.0);
    assert_eq!(summary.avg_duration, 111);
    let mut count = 0;
    for &dimension in DIMENSION_NAMES {
        for value in ["x", "!x", "/a*", "it's 100%"] {
            filter_queries(&a, dimension, value)
                .await
                .unwrap_or_else(|e| panic!("filter {dimension}={value}: {e}"));
            count += 1;
        }
    }
    println!("{count} live filter combinations passed");
}

async fn check_live_client(ch: &Client<TestHttp>) {
    let values = vec!["it's 100%".to_owned(), "C:\\dir".to_owned(), "é".to_owned()];
    let params = Params::from([
        ("values".into(), values.clone().into()),
        ("text".into(), "\r\n\t\\".into()),
    ]);
    let rows: Vec<Value> = ch
        .clone()
        .with_limits(clickhouse::Limits { seconds: 4, rows: 120 })
        .select(
            "SELECT {values:Array(String)} AS values, {text:String} AS text, \
            toUInt32(getSetting('max_execution_time')) AS seconds, getSetting('max_rows_to_read') AS rows",
            &params,
        )
        .await
        .unwrap();
    assert_eq!(
        rows,
        [serde_json::json!({"values":values, "text":"\r\n\t\\", "seconds":4, "rows":120})]
    );

    const SITE: &str = "01960000-0000-7000-8000-000000000003";
    let a = Analytics::new(ch.clone());
    assert!(!a.has_data(SITE).await.unwrap());
    let now = Utc::now();
    let pageview = |ts, visitor| {
        serde_json::json!({
            "project_id": SITE, "ts": ts, "name": "pageview", "pathname": "/welcome",
            "visitor_id": visitor, "session_id": visitor, "channel": "Direct", "country": "CA"
        })
        .to_string()
    };
    let recent = pageview(now.to_rfc3339(), 1);
    let old = pageview((now - chrono::Duration::days(2)).to_rfc3339(), 2);
    let future = pageview((now + chrono::Duration::minutes(4)).to_rfc3339(), 4);
    ch.insert("events", &[recent, old, future], "two-pageviews")
        .await
        .unwrap();
    ch.insert("events", &[pageview(now.to_rfc3339(), 3)], "two-pageviews")
        .await
        .unwrap();
    let projects = Params::from([("site".into(), SITE.into())]);
    let count = "SELECT count() FROM events WHERE project_id = {site:UUID}";
    assert_eq!(ch.exec(count, &projects).await.unwrap(), "3\n");
    assert!(a.has_data(SITE).await.unwrap());
    let live = a.now(SITE, chrono_tz::UTC).await.unwrap();
    assert_eq!(live.online, 1);
    assert_eq!(live.minutes.len(), 30);
    assert_eq!(live.minutes.iter().map(|m| m.pageviews).sum::<i64>(), 1);
    assert_eq!(live.pages[0].value, "/welcome");
    assert_eq!(live.sources[0].value, "Direct");
    assert_eq!(live.countries[0].value, "CA");
    let local = a.now(SITE, chrono_tz::Asia::Kolkata).await.unwrap();
    assert_ne!(local.minutes[0].minute, live.minutes[0].minute);
    assert_eq!(local.minutes.iter().map(|m| m.pageviews).sum::<i64>(), 1);
    let filters = [Filter {
        dimension: "country".into(),
        value: "CA".into(),
    }];
    assert_eq!(a.realtime_filtered(&[SITE.into()], &filters).await.unwrap(), 1);

    let drops: Vec<_> = [now - chrono::Duration::days(2), now].into_iter().map(|date| {
        serde_json::json!({"project_id":SITE, "day": date.format("%Y-%m-%d").to_string(), "reason":"rule", "hits":1}).to_string()
    }).collect();
    ch.insert("ingest_drops", &drops, "two-drops").await.unwrap();
    let count_drops = "SELECT sum(hits) FROM ingest_drops WHERE project_id = {site:UUID}";
    ch.erase_before(SITE, now - chrono::Duration::days(1)).await.unwrap();
    assert_eq!(ch.exec(count, &projects).await.unwrap(), "2\n");
    assert_eq!(ch.exec(count_drops, &projects).await.unwrap(), "1\n");
    ch.erase_site(SITE).await.unwrap();
    assert_eq!(ch.exec(count, &projects).await.unwrap(), "0\n");
    assert_eq!(ch.exec(count_drops, &projects).await.unwrap(), "0\n");
}
