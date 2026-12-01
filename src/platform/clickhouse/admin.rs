use super::{Client, Params, Result, Transport};
use chrono::{DateTime, Utc};
use regex::Regex;
use std::{error::Error, sync::LazyLock};

static LIMIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Code: (158|159|160|241|307|396)(?-u:\b)").unwrap());
static BAD_DATA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r": HTTP 400: Code: (6|26|27|38|41|72|117|130|131|376|441|675)\. DB::").unwrap());

pub fn is_limit(error: Option<&dyn Error>) -> bool {
    error.is_some_and(|e| LIMIT.is_match(&e.to_string()))
}

pub fn is_bad_data(error: Option<&dyn Error>) -> bool {
    error.is_some_and(|e| {
        let message = e.to_string();
        BAD_DATA.is_match(&message) && message.contains("(at row ") && !message.contains("pushing to view")
    })
}

impl<T: Transport> Client<T> {
    pub async fn erase_site(&self, site: &str) -> Result<()> {
        self.delete(
            "project_id = {p:UUID}",
            "project_id = {p:UUID}",
            &Params::from([("p".into(), site.into())]),
        )
        .await
    }

    pub async fn erase_before(&self, site: &str, before: DateTime<Utc>) -> Result<()> {
        self.delete(
            "project_id = {p:UUID} AND ts < {before:DateTime64(3)}",
            "project_id = {p:UUID} AND day < toDate({before:DateTime64(3)})",
            &Params::from([("p".into(), site.into()), ("before".into(), before.into())]),
        )
        .await
    }

    async fn delete(&self, events: &str, drops: &str, params: &Params) -> Result<()> {
        self.exec(&format!("DELETE FROM events WHERE {events}"), params).await?;
        self.exec(&format!("DELETE FROM ingest_drops WHERE {drops}"), params)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_only_row_parse_errors() {
        const ROW: &str =
            "clickhouse: insert into events: HTTP 400: Code: 376. DB::Exception: Cannot parse uuid: (at row 1)";
        for (message, want) in [
            (ROW, true),
            (&format!("{ROW}: while pushing to view ryvr.copy"), false),
            (
                "clickhouse: insert into events: HTTP 400: Code: 376. DB::Exception: Cannot parse uuid",
                false,
            ),
            (
                "clickhouse: insert into events: HTTP 500: Code: 241. DB::Exception: Memory limit (at row 1)",
                false,
            ),
            (
                "clickhouse: insert into events: HTTP 400: Code: 53. DB::Exception: Type mismatch (at row 1)",
                false,
            ),
            (
                "clickhouse: insert into events: HTTP 400: Code: 60. DB::Exception: Code: 376. DB:: x (at row 1)",
                false,
            ),
        ] {
            assert_eq!(is_bad_data(Some(&std::io::Error::other(message))), want, "{message}");
        }
        assert!(!is_bad_data(None));
    }

    #[test]
    fn classifies_limit_codes() {
        for code in [158, 159, 160, 241, 307, 396] {
            assert!(is_limit(Some(&std::io::Error::other(format!("Code: {code}.")))));
        }
        assert!(!is_limit(Some(&std::io::Error::other("Code: 2410."))));
        assert!(!is_limit(None));
    }
}
