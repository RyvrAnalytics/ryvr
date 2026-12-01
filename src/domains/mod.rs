pub mod embedding;
pub mod exclusions;
#[path = "identity/gate.rs"]
pub mod gate;
pub mod identity;
pub mod ingestion;
pub mod installation;
pub mod reporting;
pub mod sites;
mod text;

use text::lowercase;
