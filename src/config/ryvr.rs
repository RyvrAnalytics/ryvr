use laravel::config::Section;

/// Settings of this server. docs/self-hosting.md lists them.
#[derive(Debug, Clone, Section)]
pub struct Ryvr {
    #[env("CLICKHOUSE_URL", default = "http://127.0.0.1:8123")]
    pub clickhouse_url: String,
    #[env("CLICKHOUSE_DATABASE", default = "ryvr")]
    pub clickhouse_database: String,
    #[env("CLICKHOUSE_USERNAME", default = "default")]
    pub clickhouse_user: String,
    #[env("CLICKHOUSE_PASSWORD", default = "")]
    pub clickhouse_password: String,
    #[env("RYVR_SESSION_TIMEOUT", default = 30)]
    pub session_timeout_minutes: i64,
    #[env("RYVR_INGEST_RATE_LIMIT", default = 300)]
    pub rate_limit: u32,
    #[env("RYVR_INGEST_MAX_BUFFERED", default = 2_000_000)]
    pub max_buffered: i64,
    #[env("RYVR_MAX_DATA_MB", default = 4096)]
    pub max_data_mb: i64,
    #[env("RYVR_TRUST_CDN_COUNTRY", default = false)]
    pub trust_cdn_country: bool,
    #[env("RYVR_GEOIP_DATABASE")]
    pub geoip_database: Option<String>,
    #[env("RYVR_GEOIP_AUTO_UPDATE", default = false)]
    pub geoip_auto_update: bool,
    /// A file of more referrer spam domains, one a line, read again when it changes.
    #[env("RYVR_REFERRER_SPAM_FILE")]
    pub referrer_spam_file: Option<String>,
    /// Where to download that file from every week.
    #[env("RYVR_REFERRER_SPAM_URL")]
    pub referrer_spam_url: Option<String>,
    #[env("RYVR_RETENTION_MONTHS", default = 0)]
    pub retention_months: u32,
    #[env("RYVR_TRACKER_URL")]
    pub tracker_url: Option<String>,
    #[env("RYVR_COLLECTOR_ENABLED", default = true)]
    pub collector_enabled: bool,
    #[env("RYVR_INGEST_KEY_PEPPER")]
    pub ingest_key_pepper: Option<String>,
}
