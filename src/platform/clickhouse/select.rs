use super::{Client, Error, Result, Transport};
use chrono::{DateTime, TimeZone, Utc};
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub seconds: u32,
    pub rows: u64,
}

#[derive(Clone, Debug)]
pub enum Param {
    String(String),
    Time(DateTime<Utc>),
    Strings(Vec<String>),
    Integer(i64),
    Unsigned(u64),
}

impl From<&str> for Param {
    fn from(value: &str) -> Self {
        Self::String(value.into())
    }
}
impl From<String> for Param {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}
impl From<Vec<String>> for Param {
    fn from(value: Vec<String>) -> Self {
        Self::Strings(value)
    }
}
impl<Z: TimeZone> From<DateTime<Z>> for Param {
    fn from(value: DateTime<Z>) -> Self {
        Self::Time(value.to_utc())
    }
}
impl From<i64> for Param {
    fn from(value: i64) -> Self {
        Self::Integer(value)
    }
}
impl From<u64> for Param {
    fn from(value: u64) -> Self {
        Self::Unsigned(value)
    }
}

impl Param {
    fn format(&self) -> String {
        match self {
            Self::String(s) => s
                .replace('\\', "\\\\")
                .replace('\t', "\\t")
                .replace('\n', "\\n")
                .replace('\r', "\\r"),
            // DateTime64(3) filters use exclusive upper bounds. Dropping the
            // milliseconds here would hide every hit in the current second.
            Self::Time(t) => t.format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
            Self::Strings(values) => {
                let quoted: Vec<_> = values
                    .iter()
                    .map(|s| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")))
                    .collect();
                format!("[{}]", quoted.join(","))
            }
            Self::Integer(n) => n.to_string(),
            Self::Unsigned(n) => n.to_string(),
        }
    }
}

pub type Params = BTreeMap<String, Param>;

pub(super) fn bindings(params: &Params) -> BTreeMap<String, String> {
    params.iter().map(|(k, v)| (format!("param_{k}"), v.format())).collect()
}

impl<T: Transport> Client<T> {
    pub async fn select<R: DeserializeOwned>(&self, sql: &str, params: &Params) -> Result<Vec<R>> {
        let mut query = bindings(params);
        for (k, v) in [
            ("session_timezone", "UTC"),
            ("readonly", "2"),
            ("max_execution_time", "20"),
            ("output_format_json_quote_64bit_integers", "0"),
            ("output_format_json_quote_denormals", "0"),
            ("http_write_exception_in_output_format", "0"),
            ("cancel_http_readonly_queries_on_client_close", "1"),
        ] {
            query.insert(k.into(), v.into());
        }
        if let Some(l) = self.limits {
            query.insert("max_execution_time".into(), l.seconds.to_string());
            query.insert("max_rows_to_read".into(), l.rows.to_string());
            query.insert("timeout_overflow_mode".into(), "throw".into());
            query.insert("read_overflow_mode".into(), "throw".into());
        }
        let body = self.request(query, format!("{sql} FORMAT JSONEachRow"), None).await?;
        // A failed query may append an exception after sending valid rows and HTTP 200.
        serde_json::Deserializer::from_str(&body)
            .into_iter::<R>()
            .collect::<std::result::Result<_, _>>()
            .map_err(|_| {
                Error::Unreadable(
                    body[body.ceil_char_boundary(body.len().saturating_sub(500))..]
                        .trim()
                        .into(),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realtime_bounds_retain_the_millisecond_after_the_latest_hit() {
        let now = DateTime::parse_from_rfc3339("2026-12-31T23:59:59.123456Z").unwrap();
        let params = Params::from([
            ("from".into(), (now - chrono::Duration::minutes(5)).into()),
            ("to".into(), (now + chrono::Duration::milliseconds(1)).into()),
        ]);
        let values = bindings(&params);
        assert_eq!(values["param_from"], "2026-12-31 23:54:59.123");
        assert_eq!(values["param_to"], "2026-12-31 23:59:59.124");
    }
}
