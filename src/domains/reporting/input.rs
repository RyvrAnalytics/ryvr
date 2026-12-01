use chrono::{DateTime, Utc};
use laravel::prelude::*;
use percent_encoding::percent_decode;
use serde_json::json;

use super::Error;

/// The application's clock, which tests can move.
pub(crate) fn now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(laravel::now().timestamp().as_millisecond()).unwrap_or(DateTime::UNIX_EPOCH)
}

/// The address's parameters in order. Values may hold any bytes; a parameter that is not encoded
/// properly is left out.
pub(crate) fn query_pairs(request: &Request) -> Vec<(String, Vec<u8>)> {
    parse_pairs(request.uri().query().unwrap_or_default())
}

fn parse_pairs(raw: &str) -> Vec<(String, Vec<u8>)> {
    raw.split('&')
        .filter(|pair| !pair.is_empty() && !pair.contains(';'))
        .filter_map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((String::from_utf8(decode(name)?).ok()?, decode(value)?))
        })
        .collect()
}

fn decode(raw: &str) -> Option<Vec<u8>> {
    let bytes = raw.as_bytes();
    let hex = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_hexdigit);
    if (0..bytes.len()).any(|i| bytes[i] == b'%' && !(hex(i + 1) && hex(i + 2))) {
        return None;
    }
    let spaced = raw.replace('+', " ");
    Some(percent_decode(spaced.as_bytes()).collect())
}

pub(super) fn text(value: &[u8]) -> String {
    String::from_utf8_lossy(value).into_owned()
}

/// The first value of a parameter, or "".
pub(super) fn first(pairs: &[(String, Vec<u8>)], name: &str) -> String {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| text(v))
        .unwrap_or_default()
}

/// The number a value starts with, between 1 and `most`.
pub(super) fn read_limit(value: &str, default: i64, most: i64) -> i64 {
    let value = value.trim_start_matches([' ', '\t']);
    let sign = usize::from(value.starts_with(['+', '-']));
    let digits = value[sign..].bytes().take_while(u8::is_ascii_digit).count();
    value[..sign + digits].parse().unwrap_or(default).clamp(1, most)
}

/// What the event store said can repeat a query or its address, so only its error code is kept.
pub(crate) fn event_store_failed(error: Error) -> laravel::Error {
    let text = error.to_string();
    let code = text
        .split_once("Code: ")
        .map(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).next().unwrap_or_default());
    laravel::Error::msg(match code {
        Some(code) => format!("The event store refused a report (code {code})"),
        None => "The event store did not answer a report".into(),
    })
}

/// Reports the cause and tells the caller nothing about it.
pub(crate) fn server_error(error: laravel::Error) -> Response {
    laravel::report(error);
    Json(json!({"message": "Something went wrong."})).with_status(500)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_parameters_as_bytes() {
        let pairs = parse_pairs("a=1&f%5Bpage%5D=%2Fa+b&bad=%zz&semi=1;2&utf=%FF&flag&&a=2");
        assert_eq!(
            pairs,
            [
                ("a".to_owned(), b"1".to_vec()),
                ("f[page]".into(), b"/a b".to_vec()),
                ("utf".into(), b"\xff".to_vec()),
                ("flag".into(), Vec::new()),
                ("a".into(), b"2".to_vec()),
            ]
        );
        assert_eq!(first(&pairs, "a"), "1");
    }

    #[test]
    fn limits_are_clamped() {
        for (value, want) in [
            ("", 10),
            ("x", 10),
            ("5", 5),
            ("5abc", 5),
            (" 7", 7),
            ("+3", 3),
            ("-4", 1),
            ("0", 1),
            ("9999", 500),
            ("99999999999999999999", 10),
        ] {
            assert_eq!(read_limit(value, 10, 500), want, "{value:?}");
        }
    }

    #[test]
    fn failures_keep_only_the_code() {
        use crate::platform::clickhouse;
        let shown = |error| event_store_failed(Error::Store(error)).to_string();
        let refused = shown(clickhouse::Error::Http {
            operation: String::new(),
            status: 500,
            message: "Code: 241. DB::Exception: memory, query SELECT 'visitor text'".into(),
        });
        assert!(refused.contains("241") && !refused.contains("visitor"), "{refused}");
        let down = shown(clickhouse::Error::Transport("http://10.0.0.9:8123 refused".into()));
        assert!(!down.contains("10.0.0.9"), "{down}");
    }
}
