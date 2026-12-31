use super::{Limits, Params};
use laravel::http::client;
use laravel::time::ToSpan;
use std::collections::BTreeMap;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("clickhouse: {0}")]
    Transport(String),
    #[error("clickhouse: {operation}HTTP {status}: {message}")]
    Http {
        operation: String,
        status: u16,
        message: String,
    },
    #[error("clickhouse: unreadable response: {0}")]
    Unreadable(String),
    #[error("ClickHouse {0} is not supported. RYVR needs 24.8 or newer")]
    UnsupportedVersion(String),
    #[error("{name}: {source}")]
    Migration {
        name: &'static str,
        applied: Vec<&'static str>,
        source: Box<Error>,
    },
}

impl Error {
    /// What went wrong, without the rest of the event store's message: that may repeat stored data.
    pub fn summary(&self) -> String {
        match self {
            Self::Migration { name, source, .. } => format!("{name}: {}", source.summary()),
            Self::UnsupportedVersion(_) => self.to_string(),
            Self::Transport(_) => "The event store did not answer.".into(),
            Self::Unreadable(_) => "The event store gave an unreadable answer.".into(),
            Self::Http { status, message, .. } => {
                let code = message.split_once("Code: ").map(|(_, rest)| rest);
                let code = code.and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next());
                match code {
                    Some(code) => format!("The event store answered with code {code}."),
                    None => format!("The event store answered with HTTP status {status}."),
                }
            }
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub trait Transport: Send + Sync {
    fn post(
        &self,
        url: &str,
        query: &BTreeMap<String, String>,
        headers: [(&str, &str); 2],
        body: String,
    ) -> impl Future<Output = Result<(u16, String)>> + Send;
}

#[derive(Clone)]
pub struct FrameworkTransport;

impl Transport for FrameworkTransport {
    async fn post(
        &self,
        url: &str,
        query: &BTreeMap<String, String>,
        headers: [(&str, &str); 2],
        body: String,
    ) -> Result<(u16, String)> {
        let response = client::post(url)
            .query(query)
            .headers(headers)
            .body(body, "text/plain")
            .timeout(30.seconds())
            .await
            .map_err(|err| Error::Transport(err.to_string()))?;
        Ok((response.status().as_u16(), response.text().into_owned()))
    }
}

#[derive(Clone)]
pub struct Client<T = FrameworkTransport> {
    url: String,
    database: String,
    user: String,
    password: String,
    transport: T,
    pub(super) limits: Option<Limits>,
}

impl Client {
    pub fn new(base: &str, database: &str, user: &str, password: &str) -> Self {
        Self::with_transport(base, database, user, password, FrameworkTransport)
    }
}

impl<T: Transport> Client<T> {
    pub fn with_transport(base: &str, database: &str, user: &str, password: &str, transport: T) -> Self {
        Self {
            url: format!("{}/", base.trim_end_matches('/')),
            database: database.into(),
            user: user.into(),
            password: password.into(),
            transport,
            limits: None,
        }
    }

    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = Some(limits);
        self
    }

    pub(super) async fn request(
        &self,
        mut query: BTreeMap<String, String>,
        body: String,
        table: Option<&str>,
    ) -> Result<String> {
        query.insert("database".into(), self.database.clone());
        let headers = [
            ("X-ClickHouse-User", self.user.as_str()),
            ("X-ClickHouse-Key", self.password.as_str()),
        ];
        let (status, text) = self.transport.post(&self.url, &query, headers, body).await?;
        if status != 200 {
            let operation = table.map(|t| format!("insert into {t}: ")).unwrap_or_default();
            let message = text
                .trim()
                .chars()
                .take(if table.is_some() { 2000 } else { 500 })
                .collect();
            return Err(Error::Http {
                operation,
                status,
                message,
            });
        }
        Ok(text)
    }

    pub async fn exec(&self, sql: &str, params: &Params) -> Result<String> {
        self.request(super::select::bindings(params), sql.into(), None).await
    }

    pub async fn ping(&self) -> Result<()> {
        self.exec("SELECT 1", &Params::new()).await.map(|_| ())
    }

    pub async fn version(&self) -> Result<String> {
        Ok(self.exec("SELECT version()", &Params::new()).await?.trim().into())
    }
}
