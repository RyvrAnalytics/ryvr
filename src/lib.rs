//! RYVR: privacy-first web analytics. Each domain owns its routes, models, pages and tests.

mod app;
pub mod config;
mod console;
pub mod domains;
pub mod platform;
mod shell;
pub mod testing;

pub use app::{configure, create};
