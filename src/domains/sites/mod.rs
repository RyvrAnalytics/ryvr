pub(crate) mod forms;
pub mod goals;
pub mod host;
pub mod icons;
mod pages;
pub mod secrets;
pub mod store;

pub use host::{Site, normalize_host};
pub(crate) use pages::active_site;
pub use pages::{routes, snippet};
