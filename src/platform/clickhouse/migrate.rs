use super::{Client, Error, Params, Result, Transport};
use std::collections::HashSet;

macro_rules! migrations {
    ($($name:literal),+ $(,)?) => { [$(($name, include_str!(concat!("migrations/", $name, ".sql")))),+] };
}

const MIGRATIONS: [(&str, &str); 5] = migrations![
    "0001_create_events",
    "0002_create_ingest_drops",
    "0003_events_deduplication_window",
    "0004_ingest_drops_deduplication_window",
    "0005_create_ingest_usage",
];

impl<T: Transport> Client<T> {
    pub async fn migrate(&self) -> Result<Vec<&'static str>> {
        self.migrate_after(&[]).await
    }

    /// Only the initial readiness probe may be retried. Never replay a partially
    /// applied migration or hide an unsupported server version.
    pub(crate) async fn migrate_after(&self, delays: &[std::time::Duration]) -> Result<Vec<&'static str>> {
        let mut delays = delays.iter();
        let version = loop {
            match self.version().await {
                Ok(version) => break version,
                Err(error @ (Error::Transport(_) | Error::Http { status: 502..=504, .. })) => {
                    let Some(&delay) = delays.next() else {
                        return Err(error);
                    };
                    tracing::warn!(
                        "{} Retrying the startup check in {}s.",
                        error.summary(),
                        delay.as_secs()
                    );
                    tokio::time::sleep(delay).await;
                }
                Err(error) => return Err(error),
            }
        };
        if older_than(&version, "24.8") {
            return Err(Error::UnsupportedVersion(version));
        }
        self.exec(
            "CREATE TABLE IF NOT EXISTS ryvr_migrations (name String, applied_at DateTime DEFAULT now()) \
             ENGINE = MergeTree ORDER BY name",
            &Params::new(),
        )
        .await?;
        let ledger = self
            .exec("SELECT name FROM ryvr_migrations FORMAT TSV", &Params::new())
            .await?;
        let done: HashSet<_> = ledger.split_whitespace().collect();
        let mut applied = Vec::new();
        for (name, sql) in MIGRATIONS {
            if done.contains(name) {
                continue;
            }
            let record_error = |source| Error::Migration {
                name,
                applied: applied.clone(),
                source: Box::new(source),
            };
            for statement in statements(sql) {
                self.exec(&statement, &Params::new()).await.map_err(record_error)?;
            }
            self.exec(
                "INSERT INTO ryvr_migrations (name) SELECT {name:String}",
                &Params::from([("name".into(), name.into())]),
            )
            .await
            .map_err(record_error)?;
            applied.push(name);
        }
        Ok(applied)
    }
}

fn statements(sql: &str) -> Vec<String> {
    sql.lines()
        .filter(|s| !s.trim_start().starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n")
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn older_than(version: &str, minimum: &str) -> bool {
    let mut actual = version.split('.');
    for component in minimum.split('.') {
        let a = actual.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or_default();
        let b = component.parse::<i64>().unwrap_or_default();
        if a != b {
            return a < b;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StartupProbe {
        answers: std::sync::Mutex<std::collections::VecDeque<Result<(u16, String)>>>,
    }

    impl Transport for StartupProbe {
        async fn post(
            &self,
            _: &str,
            _: &std::collections::BTreeMap<String, String>,
            _: [(&str, &str); 2],
            body: String,
        ) -> Result<(u16, String)> {
            assert_eq!(body, "SELECT version()");
            self.answers.lock().unwrap().pop_front().expect("unexpected retry")
        }
    }

    #[tokio::test]
    async fn startup_retries_temporary_errors_but_respects_the_budget_and_version_gate() {
        let probe = |answers| {
            Client::with_transport(
                "",
                "",
                "",
                "",
                StartupProbe {
                    answers: std::sync::Mutex::new(answers),
                },
            )
        };
        let delay = std::time::Duration::ZERO;
        let recovering = probe(
            [
                Err(Error::Transport("offline".into())),
                Ok((503, "starting".into())),
                Ok((200, "23.1".into())),
            ]
            .into(),
        );
        assert!(matches!(
            recovering.migrate_after(&[delay; 2]).await,
            Err(Error::UnsupportedVersion(_))
        ));
        let down = probe([Ok((503, String::new())), Ok((504, String::new()))].into());
        assert!(matches!(
            down.migrate_after(&[delay]).await,
            Err(Error::Http { status: 504, .. })
        ));
        let permanent = probe([Ok((400, String::new()))].into());
        assert!(matches!(
            permanent.migrate_after(&[delay]).await,
            Err(Error::Http { status: 400, .. })
        ));
    }

    #[test]
    fn skips_comments_and_blanks() {
        assert_eq!(
            statements("-- note; not SQL\nSELECT 1;\n\nSELECT 2\n;\n"),
            ["SELECT 1", "SELECT 2"]
        );
    }

    #[test]
    fn checks_minimum_version() {
        for (version, want) in [
            ("24.7.9.1", true),
            ("24.8.1.1", false),
            ("25.1", false),
            ("23.12", true),
            ("24", true),
        ] {
            assert_eq!(older_than(version, "24.8"), want, "{version}");
        }
    }
}
