use std::path::Path;

use laravel::config::Section;
use laravel::console::{Console, command};

use crate::config::Ryvr;
use crate::domains::ingestion::geo;
use crate::domains::reporting::now;

/// Download the free location database now.
#[command("ryvr:geoip-update")]
async fn geoip_update(config: Section<Ryvr>, console: &mut Console) -> laravel::Result<u8> {
    let Some(path) = config.geoip_database.as_deref().filter(|path| !path.is_empty()) else {
        console.error("Set RYVR_GEOIP_DATABASE to where the file should be kept, such as /data/city.mmdb.");
        return Ok(1);
    };
    match geo::update(Path::new(path), now()).await {
        Ok(name) => {
            console.line(format!("Installed {name}."));
            Ok(0)
        }
        Err(error) => {
            console.error(error.to_string());
            Ok(1)
        }
    }
}
