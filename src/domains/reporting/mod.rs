mod analytics;
mod cache;
mod changes;
mod query;

pub use analytics::*;
pub use changes::{Finding, SiteRef, portfolio_changes};
pub use query::{DIMENSION_NAMES, Filter, PERIODS, Query, SESSION_DIMENSIONS, dimension_column};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Store(#[from] crate::platform::clickhouse::Error),
    #[error("unknown dimension")]
    Dimension,
    #[error("unknown filter {0:?}")]
    Filter(String),
}
pub type Result<T> = std::result::Result<T, Error>;
