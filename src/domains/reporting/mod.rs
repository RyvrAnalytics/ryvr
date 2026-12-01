pub mod access;
mod analytics;
mod api;
mod cache;
mod changes;
mod export;
mod input;
mod limits;
mod mcp;
mod pages;
mod query;
mod reports;

use std::sync::Arc;

use laravel::container::Registrar;
use laravel::prelude::*;

pub use analytics::*;
pub use changes::{Finding, SiteRef, portfolio_changes};
pub(crate) use input::{event_store_failed, now, query_pairs, server_error};
pub use limits::Limiter;
pub use pages::{index, routes};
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

/// Until the keys of people are registered in its place, no key opens the API.
pub fn services(app: &mut Registrar) {
    app.instance_as::<dyn access::ApiKeys>(Arc::new(access::NoKeys));
    app.instance(api::ApiLimits::default());
    app.instance(pages::ExportLimits::default());
}

/// What programs call with a key, outside the web group: there is no session and no cookie.
pub fn api_routes(route: &mut Router) {
    api::routes(route);
    mcp::routes(route);
}
