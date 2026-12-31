use std::{collections::HashMap, fs, path::Path, sync::LazyLock};

use app::domains::{
    exclusions::{Rule, field_options},
    ingestion::{
        bots::classify_agent,
        hit_url::{Query, page_path, parse_query, split_url},
        source::{Source, resolve_source},
        spam::is_spam_referrer,
        useragent::{Client, parse_user_agent},
        visitor::visitor_id,
    },
    sites::{Site, normalize_host},
};
use serde::Deserialize;

#[derive(Deserialize)]
struct AgentCase {
    ua: String,
    width: i64,
    parsed: Client,
    class: String,
}

#[derive(Deserialize)]
struct SourceCase {
    r#ref: String,
    query: HashMap<String, String>,
    out: Source,
}

#[derive(Deserialize)]
struct OperatorCase {
    op: String,
    subject: String,
    value: String,
    out: bool,
}

#[derive(Deserialize)]
struct InOut<T> {
    r#in: String,
    out: T,
}

#[derive(Deserialize)]
struct Vectors {
    agents: Vec<AgentCase>,
    sources: Vec<SourceCase>,
    operators: Vec<OperatorCase>,
    hosts: Vec<InOut<String>>,
    spam: Vec<InOut<bool>>,
    uint60: String,
}

// The expected answers are recorded in tests/data/ingestion.json.
static VECTORS: LazyLock<Vectors> = LazyLock::new(|| {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/ingestion.json");
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
});

#[test]
fn fixture_agents() {
    assert!(VECTORS.agents.len() >= 100);
    for c in &VECTORS.agents {
        assert_eq!(
            parse_user_agent(&c.ua, c.width),
            c.parsed,
            "agent {:?}, width {}",
            c.ua,
            c.width
        );
        assert_eq!(classify_agent(&c.ua), c.class, "class for {:?}", c.ua);
    }
}

#[test]
fn browser_precedence_versions_and_device_boundaries() {
    for (ua, browser, version, os) in [
        (
            "Mozilla (Nintendo 3DS) Safari/4",
            "NintendoBrowser",
            "4",
            "Nintendo 3DS",
        ),
        ("Mozilla (X11; CrOS; Xbox One) Firefox/4", "Firefox", "4", "Xbox One"),
        ("Mozilla (Linux) Puffin/23IT", "Puffin", "23", "iPadOS"),
        ("Mozilla (Linux) Puffin/23ZZ", "Puffin", "23", "Linux"),
        (
            "Mozilla (Linux) AppleWebKit/6 Silk/abc Version/9",
            "Silk",
            "9",
            "Kindle Fire",
        ),
        (
            "Mozilla (BB10; Mobile) AppleWebKit/6 Version/9",
            "BlackBerry Browser",
            "9",
            "BlackBerry",
        ),
        (
            "Mozilla (PlayBook) AppleWebKit/6",
            "BlackBerry Browser",
            "6",
            "PlayBook",
        ),
        ("Mozilla PLAYSTATION 4/6", "NetFront", "6", "PlayStation 4"),
        ("Mozilla PLAYSTATION Vita/3", "Browser", "3", "PlayStation Vita"),
        ("Mozilla Chrome/9 Edg/ABC", "Edge", "", "Unknown"),
        ("Mozilla (Adr) Kindle/5", "Kindle", "5", "Kindle"),
        ("Agent/3.2 (+https://other.test)", "Agent", "3", "Unknown"),
    ] {
        let c = parse_user_agent(ua, 0);
        assert_eq!(
            (c.browser.as_str(), c.browser_version.as_str(), c.os.as_str()),
            (browser, version, os),
            "{ua}"
        );
    }
    for (w, device) in [
        (-1, "desktop"),
        (0, "desktop"),
        (1, "mobile"),
        (767, "mobile"),
        (768, "desktop"),
    ] {
        assert_eq!(parse_user_agent("Mozilla (Macintosh) Safari/1", w).device, device);
    }
    assert_eq!(classify_agent("GPTBot UptimeRobot curl/8"), "ai_agent");
    assert_eq!(classify_agent("UptimeRobot curl/8"), "monitor");
    assert_eq!(classify_agent("curl/8 somebot"), "automation");
}

#[test]
fn fixture_sources() {
    assert!(VECTORS.sources.len() >= 100);
    for c in &VECTORS.sources {
        let query: Query = c
            .query
            .iter()
            .map(|(k, v)| (k.as_bytes().to_vec(), v.as_bytes().to_vec()))
            .collect();
        assert_eq!(
            resolve_source(&c.r#ref, &query, &["example.com", "www.example.com"]),
            c.out,
            "referrer {:?}, query {:?}",
            c.r#ref,
            c.query
        );
    }
}

fn rule(field: &str, op: &str, value: &str) -> Rule {
    Rule {
        field: field.into(),
        operator: op.into(),
        value: value.into(),
        ..Rule::default()
    }
}

#[test]
fn fixture_operators() {
    assert!(VECTORS.operators.len() >= 10);
    for c in &VECTORS.operators {
        assert_eq!(
            rule("", &c.op, &c.value).matches(&c.subject),
            c.out,
            "operator {:?}, value {:?}, subject {:?}",
            c.op,
            c.value,
            c.subject
        );
    }
}

#[test]
fn fixture_hosts_and_spam() {
    for c in &VECTORS.hosts {
        assert_eq!(normalize_host(&c.r#in), c.out, "hostname {:?}", c.r#in);
    }
    for c in &VECTORS.spam {
        assert_eq!(is_spam_referrer(&c.r#in), c.out, "spam referrer {:?}", c.r#in);
    }
}

#[test]
fn fixture_visitor_id() {
    assert_eq!(visitor_id("salt", "project", "203.0.113.5", "agent"), VECTORS.uint60);
}

#[test]
fn header_bytes_count_separately_and_hash_verbatim() {
    let ua = b"Mozilla/12345678901\xe2\x82";
    assert_eq!(classify_agent(ua), "");
    let robot = b"Mozilla/5.0 (Name\xe2\x82; +https://contact.test)";
    assert_eq!(parse_user_agent(robot, 0).browser, "Name��");
    assert_ne!(
        visitor_id("salt", "site", "ip", robot),
        visitor_id("salt", "site", "ip", String::from_utf8_lossy(robot).as_bytes())
    );
}

const CHROME: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[test]
fn accepted_and_filtered_hit_fields() {
    let site = Site {
        domain: "example.com".into(),
        ..Site::default()
    };
    let url = split_url("https://www.example.com/a%20b/?utm_source=news&utm_medium=email").unwrap();
    assert_eq!(page_path(&url, site.hash_routing), "/a b");
    assert_eq!(normalize_host(url.host), "www.example.com");
    assert!(site.accepts(url.host));
    assert_eq!(
        resolve_source("", &parse_query(url.query), &site.hostnames()).channel,
        "Email"
    );
    let client = parse_user_agent(CHROME, 1920);
    assert_eq!(client.browser, "Chrome");
    assert_eq!(client.device, "desktop");
    assert_eq!(classify_agent(CHROME), "");
    assert_eq!(classify_agent("curl/8.9.1"), "automation");
    assert_eq!(classify_agent("my-server/1.0"), "bot");
    assert!(!site.accepts("evil.test"));
    assert!(rule("path", "starts_with", "/admin").matches("/admin/x"));
    let spam = resolve_source("https://semalt.com/", &Query::new(), &site.hostnames());
    assert!(is_spam_referrer(&spam.referrer_domain));
    assert!(split_url("javascript:alert(1)").is_none());
    assert_eq!(split_url("ftp://example.com/").unwrap().scheme, "ftp");
    assert_eq!(page_path(&split_url("https://example.com/é").unwrap(), false), "/é");
    assert_eq!(classify_agent("curl/8"), "automation");
    assert_eq!(
        resolve_source("https://www.google.com/", &Query::new(), &site.hostnames()).channel,
        "Search"
    );
    assert_eq!(resolve_source("", &Query::new(), &site.hostnames()).channel, "Direct");
    let visitor = |salt| visitor_id(salt, "project", "192.0.2.1", CHROME);
    assert_eq!(visitor("first day"), visitor("first day"));
    assert_ne!(visitor("first day"), visitor("next day"));
}

#[test]
fn url_authorities_paths_and_query_bytes() {
    for raw in [
        "relative/path",
        "://host",
        "bad name://host",
        "a/b://host",
        "a?#://host",
        "x://:80",
    ] {
        assert!(split_url(raw).is_none(), "{raw}");
    }
    let p = split_url("X://a@b@[::1]:80///one+/two%2F/?q=why?#/page%20x/?").unwrap();
    assert_eq!(
        (p.scheme.as_str(), p.host, p.query, p.fragment),
        ("x", "[::1]", "q=why?", "/page%20x/?")
    );
    assert_eq!(page_path(&p, false), "/one+/two");
    assert_eq!(page_path(&p, true), "/one+/two/page%20x/?");
    assert_eq!(split_url("1://[unclosed:80").unwrap().host, "[unclosed:80");
    for (raw, path) in [
        ("x://h", "/"),
        ("x://h////", "/"),
        ("x://h/%2f", ""),
        ("x://h/#/", "/"),
        ("x://h/%E2%82%FF-%EF%BF%BD%FE/%zz", "/�-��/%zz"),
        ("x://h/%2f%2Fname/", "///name"),
    ] {
        assert_eq!(page_path(&split_url(raw).unwrap(), true), path, "{raw}");
    }
    let long = format!("x://h/{}", "é".repeat(1024));
    assert_eq!(
        page_path(&split_url(&long).unwrap(), false),
        format!("/{}", "é".repeat(1023))
    );
    let q = parse_query("a.b=1&a+b=last%2B+%xx&array%5Bx%5D=x&=x&bare&bad%FF=%FE&bad%FE=2");
    assert_eq!(q.len(), 4);
    assert_eq!(q[b"a_b".as_slice()], b"last+ %xx");
    assert!(q[b"bare".as_slice()].is_empty());
    assert_eq!(q[b"bad\xff".as_slice()], b"\xfe");
    assert_eq!(q[b"bad\xfe".as_slice()], b"2");
}

#[test]
fn campaign_lengths_count_scalars_and_preserve_bytes() {
    let input = format!(
        "utm_source=+&ref=+{}+&utm_term=+%FF%FE+&utm_medium=+%FF{}+",
        "é".repeat(201),
        "a".repeat(200)
    );
    let s = resolve_source("", &parse_query(&input), &["local"]);
    assert_eq!(s.utm_source, "é".repeat(200).as_bytes());
    assert_eq!(s.utm_term, b"\xff\xfe");
    assert_eq!(s.utm_medium, format!("�{}", "a".repeat(199)).as_bytes());
    assert_eq!(serde_json::to_value(s).unwrap()["utm_term"], "��");
    let reference = format!("x://other/{}", "é".repeat(1024));
    let s = resolve_source(&reference, &Query::new(), &["local"]);
    assert_eq!(s.referrer, reference.chars().take(1024).collect::<String>());
}

#[test]
fn hostname_twins_and_wildcards() {
    let site = Site {
        domain: " WWW.Example.com. ".into(),
        allowed_hostnames: ["https://*.lab.test:84/x", "example.com", " / "]
            .map(String::from)
            .into(),
        ..Site::default()
    };
    assert_eq!(
        site.hostnames(),
        ["www.example.com", "example.com", "*.lab.test", "example.com"]
    );
    for h in [
        "www.example.com",
        "example.com",
        "sub.lab.test",
        "nested.sub.lab.test",
        "*.lab.test",
    ] {
        assert!(site.accepts(h), "{h}");
    }
    for h in ["", "lab.test", "notlab.test", "EXAMPLE.COM"] {
        assert!(!site.accepts(h), "{h}");
    }
    assert_eq!(normalize_host("1bad://Host"), "1bad");
    assert_eq!(normalize_host("a+b.2://İ.example..:80"), "i.example");
}

#[test]
fn rule_validation_and_ip_matching() {
    let mut country = rule(" country ", " equals ", " ca ");
    country.note = " note ".into();
    country.validate().unwrap();
    assert_eq!((&*country.value, &*country.note), ("CA", "note"));
    assert!(rule("country", "equals", "ß").validate().is_err());
    let fields: Vec<_> = field_options().iter().map(|f| f.value).collect();
    assert_eq!(fields, ["ip", "user_agent", "path", "hostname", "referrer", "country"]);
    for (field, op, val, key) in [
        ("foo", "equals", "x", "field"),
        ("ip", "contains", "x", "operator"),
        ("ip", "equals", "127.1", "value"),
        ("ip", "cidr", "10.2.3.4", "value"),
        ("path", "regex", "(?=x)", "value"),
    ] {
        assert!(rule(field, op, val).validate().unwrap_err().contains_key(key));
    }
    let mut too_long = rule("path", "equals", &"é".repeat(501));
    too_long.note = "é".repeat(201);
    assert_eq!(too_long.validate().unwrap_err().len(), 2);
    too_long.value.pop();
    too_long.note.pop();
    too_long.validate().unwrap();
    assert_eq!(
        rule("ip", "cidr", " ").validate().unwrap_err()["value"],
        "The value field is required."
    );
    for (value, subject, valid, matched) in [
        ("10.2.3.4", "10.2.3.4", false, true),
        ("10.0.0.1/8", "10.2.3.4", true, true),
        ("10.0.0.0/08", "10.0.0.1", false, false),
        ("10.0.0.0/8", "::ffff:10.0.0.1", true, false),
        ("fe80::1%eth0", "fe80:0::1%eth0", false, true),
        ("fe80::1%eth0", "fe80::1%ETH0", false, false),
        ("fe80::/64", "fe80::1%eth0", true, false),
    ] {
        let mut r = rule("ip", "cidr", value);
        assert_eq!(r.validate().is_ok(), valid, "{value}");
        assert_eq!(r.matches(subject), matched, "{value} on {subject}");
    }
}

#[test]
fn a_wildcard_hostname_is_the_sites_own() {
    let site = Site {
        domain: "example.com".into(),
        allowed_hostnames: vec!["*.example.com".into()],
        ..Site::default()
    };
    let from = |referrer| resolve_source(referrer, &Query::new(), &site.hostnames());
    assert_eq!(from("https://blog.example.com/post").channel, "Direct");
    assert_eq!(from("https://notexample.com/").channel, "Referral");
}
