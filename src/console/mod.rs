//! Commands of the server.

mod accounts;
mod demo;
mod geoip;
mod imports;
mod retention;
mod sites;

use laravel::Application;
use laravel::console::{Console, clap, command};
use laravel::prelude::*;

use crate::platform::clickhouse::{self, Client};

pub(crate) use retention::daily as prune;

/// Update the schema of the event store.
#[command("ryvr:migrate")]
async fn migrate(events: Inject<Client>, console: &mut Console) -> laravel::Result<u8> {
    match events.migrate().await {
        Ok(applied) if applied.is_empty() => console.line("The event store is up to date."),
        Ok(applied) => applied.iter().for_each(|name| console.line(format!("applied {name}"))),
        Err(error) => {
            if let clickhouse::Error::Migration { applied, .. } = &error {
                applied.iter().for_each(|name| console.line(format!("applied {name}")));
            }
            console.error(failure(&error));
            return Ok(1);
        }
    }
    Ok(0)
}

/// Why the schema could not be updated, without the store's address or what it echoed.
fn failure(error: &clickhouse::Error) -> String {
    match error {
        clickhouse::Error::Migration { name, source, .. } => format!("{name}: {}", failure(source)),
        clickhouse::Error::UnsupportedVersion(_) => error.to_string(),
        clickhouse::Error::Transport(_) => "The event store did not answer.".into(),
        clickhouse::Error::Unreadable(_) => "The event store gave an unreadable answer.".into(),
        clickhouse::Error::Http { status, message, .. } => {
            let code = message.split_once("Code: ").map(|(_, rest)| rest);
            let code = code.and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next());
            match code {
                Some(code) => format!("The event store answered with code {code}."),
                None => format!("The event store answered with HTTP status {status}."),
            }
        }
    }
}

/// Serve the application.
#[derive(clap::Parser)]
#[command(name = "serve")]
pub struct Serve {
    /// The address to listen on, instead of the server configuration's.
    #[arg(long, value_name = "ADDRESS")]
    host: Option<String>,
    /// The port to listen on, instead of the server configuration's.
    #[arg(long, value_name = "PORT")]
    port: Option<u16>,
}

#[laravel::console::command(long_running)]
impl Serve {
    /// The event store is updated first, so no request meets an older schema.
    async fn handle(self, app: &Application, events: Inject<Client>) -> laravel::Result<()> {
        events
            .migrate()
            .await
            .map_err(|error| laravel::Error::msg(failure(&error)))?;
        let server = &app.config().server;
        let host = self.host.unwrap_or_else(|| server.host.clone());
        let port = self.port.unwrap_or(server.port);
        app.clone()
            .serve((host.as_str(), port))
            .await
            .with_context(|| format!("failed to serve on `{host}:{port}`"))
    }
}
