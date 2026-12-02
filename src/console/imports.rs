use std::path::PathBuf;

use laravel::config::Section;
use laravel::config::database::ConnectionConfig;
use laravel::console::{Console, command};
use laravel::db::DatabaseManager;
use laravel::db::sqlx::sqlite::SqliteConnectOptions;
use laravel::prelude::*;

use crate::config::Import;
use crate::domains::installation::import::{self, Moved, go, php};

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

/// Move an install of the Go version into this empty install.
#[command("ryvr:import-go")]
async fn import_go(
    /// The data file of the Go version.
    data: PathBuf,
    /// The key file beside it, which holds 32 bytes.
    key: PathBuf,
    database: Inject<DatabaseManager>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let moved = async {
        import::ensure_empty().await?;
        if !tokio::fs::try_exists(&data).await.unwrap_or(false) {
            return Err(laravel::Error::msg("There is no data file at that path."));
        }
        // Immutable would miss what a write-ahead log still holds, so that is refused.
        let mut log = data.clone().into_os_string();
        log.push("-wal");
        if tokio::fs::metadata(&log).await.is_ok_and(|log| log.len() > 0) {
            return Err(laravel::Error::msg(
                "The data file was not closed cleanly. Start the Go version once, stop it, and try again.",
            ));
        }
        let key = tokio::fs::read(&key)
            .await
            .map_err(|_| laravel::Error::msg("The key file cannot be read."))?;
        let key = go::Key::new(&key)?;
        let options = SqliteConnectOptions::new()
            .filename(&data)
            .read_only(true)
            .immutable(true);
        let old = database.connect(ConnectionConfig::sqlite(options).max_connections(1))?;
        go::read(&old, &key).await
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
