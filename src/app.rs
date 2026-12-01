use std::sync::Arc;

use laravel::foundation::ApplicationBuilder;
use laravel::http::middleware::PreventRequestForgery;
use laravel::prelude::*;
use laravel::{Application, inertia, model};

use crate::config::Ryvr;
use crate::domains::identity::User;
use crate::domains::sites::secrets::{KeyResult, SecretKey, SecretKeys};
use crate::domains::{exclusions, identity, ingestion, installation, reporting::Analytics, sites};
use crate::platform::clickhouse::Client;
use crate::shell::{HandleInertiaRequests, content_security_policy, read_form};

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(laravel::db::migrations!("database/migrations"))
        .with_services(identity::services)
        .with_services(ingestion::services)
        .with_ticks(|ticks, _| {
            identity::ticks(ticks);
            ingestion::ticks(ticks);
            ticks
                .every(5.minutes(), erase)
                .name("sites.erase")
                .when(|host| host.is_server());
        })
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_services(|app| {
            app.instance_as::<dyn sites::secrets::SecretKeys>(Arc::new(IngestionKeys));
            app.singleton(async |app| {
                let cfg = app.config().section::<Ryvr>();
                Ok(Client::new(
                    &cfg.clickhouse_url,
                    &cfg.clickhouse_database,
                    &cfg.clickhouse_user,
                    &cfg.clickhouse_password,
                ))
            });
            app.singleton(async |app| Ok(Analytics::new((*app.resolve::<Client>().await?).clone())));
        })
        .with_routing(|routing, config| {
            // Hits come from other sites, without cookies, so they are outside the web group.
            routing
                .web(identity::routes)
                .web(installation::routes)
                .web(exclusions::routes)
                .web(sites::routes)
                .routes(ingestion::tracker_routes)
                .health("/up");
            if config.section::<Ryvr>().collector_enabled {
                routing.routes(ingestion::routes);
            }
        })
        .with_middleware(|middleware, _| {
            middleware.remove::<PreventRequestForgery>();
            middleware.web(|web| {
                web.prepend(read_form)
                    .prepend(identity::same_origin)
                    .prepend(identity::remember_cookie)
                    .append(identity::intended)
                    .append(content_security_policy)
                    .append(inertia::middleware(HandleInertiaRequests));
            });
        })
}

pub fn create() -> Application {
    configure().create()
}

/// Erases what deleted sites left behind, once their queued hits are written. One site that fails
/// does not hold up the others.
async fn erase(events: Inject<Client>) -> laravel::Result<()> {
    let mut outcome = Ok(());
    for site in sites::store::due_erasures(chrono::Utc::now()).await? {
        if let Err(error) = erase_one(&events, &site).await {
            outcome = Err(error);
        }
    }
    outcome
}

async fn erase_one(events: &Client, site: &str) -> laravel::Result<()> {
    if ingestion::holds(site).await? {
        return Ok(());
    }
    ingestion::forget(site).await?;
    events
        .erase_site(site)
        .await
        .map_err(|_| laravel::Error::msg("The event store did not erase a deleted site"))?;
    sites::store::erased(site).await
}

/// The site settings page shows the keys that ingestion owns.
struct IngestionKeys;

impl SecretKeys for IngestionKeys {
    fn secret_keys<'a>(&'a self, site_id: &'a str) -> KeyResult<'a, Vec<SecretKey>> {
        Box::pin(async move {
            let keys = ingestion::secret_keys(site_id).await?;
            Ok(keys
                .into_iter()
                .map(|key| SecretKey {
                    id: key.id,
                    preview: format!("ryvr_sk_…{}", key.last_four),
                })
                .collect())
        })
    }

    fn add_secret_key<'a>(&'a self, site_id: &'a str, replace: &'a str) -> KeyResult<'a, String> {
        Box::pin(ingestion::add_secret_key(site_id, replace))
    }

    fn delete_secret_key<'a>(&'a self, site_id: &'a str, id: &'a str) -> KeyResult<'a, ()> {
        Box::pin(ingestion::delete_secret_key(site_id, id))
    }
}
