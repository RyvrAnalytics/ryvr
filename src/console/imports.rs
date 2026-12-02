use laravel::config::Section;
use laravel::config::database::ConnectionConfig;
use laravel::console::{Console, command};
use laravel::db::DatabaseManager;
use laravel::prelude::*;

use crate::config::Import;
use crate::domains::installation::import::{self, Moved, php};

/// Move one organization from ryvr-php into this empty install.
#[command("ryvr:import-php")]
async fn import_php(
    /// The organization's slug, needed when there is more than one.
    organization: Option<String>,
    settings: Section<Import>,
    database: Inject<DatabaseManager>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let (Some(url), Some(key)) = (settings.database.as_deref(), settings.app_key.as_deref()) else {
        console.error("Set RYVR_IMPORT_DATABASE and RYVR_IMPORT_APP_KEY.");
        return Ok(1);
    };
    let moved = async {
        import::ensure_empty().await?;
        let old = database.connect(ConnectionConfig::new(url))?;
        php::read(&old, key, organization.as_deref()).await
    };
    finish(console, moved.await).await
}

async fn finish(console: &mut Console, moved: laravel::Result<Moved>) -> laravel::Result<u8> {
    let written = match moved {
        Ok(moved) => {
            moved.report.iter().for_each(|line| console.line(line));
            import::write(&moved).await
        }
        Err(error) => Err(error),
    };
    match written {
        Ok(()) => {
            console.success("Done. Start the server now; if it is running, restart it.");
            Ok(0)
        }
        Err(error) => {
            console.error(format!("Nothing was imported. {error:#}"));
            Ok(1)
        }
    }
}
