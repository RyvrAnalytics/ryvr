use std::sync::Arc;

use laravel::foundation::ApplicationBuilder;
use laravel::head::Head;
use laravel::http::middleware::{HandleCors, PreventRequestForgery};
use laravel::prelude::*;
use laravel::{Application, inertia, model};

use crate::config::Ryvr;
use crate::console;
use crate::domains::identity::User;
use crate::domains::reporting::Analytics;
use crate::domains::reporting::access::{ApiKeys, FoundKey, Key};
use crate::domains::sites::secrets::{KeyResult, SecretKey, SecretKeys};
use crate::domains::{embedding, exclusions, identity, ingestion, installation, reporting, sites};
use crate::platform::clickhouse::Client;
use crate::platform::{health, mail};
use crate::shell::{HandleInertiaRequests, content_security_policy, localize, read_form};

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(laravel::db::migrations!("database/migrations"))
        .with_config(mail::configure)
        .with_services(identity::services)
        .with_services(ingestion::services)
        .with_services(reporting::services)
        .with_services(embedding::services)
        .with_services(|app| {
            app.instance(sites::icons::Icons::default());
            app.mail().extend(mail::DRIVER, async |_app, mailer| {
                mail::Smtp::new(mailer.settings::<mail::Server>()?)
            });
            if let Some(mail::Problem(problem)) = app.config().get::<mail::Problem>() {
                tracing::error!("RYVR_SMTP_URL is ignored: {problem}");
            }
        })
        .with_commands(|commands, _| {
            commands.add::<console::Serve>();
        })
        .with_ticks(|ticks, config| {
            identity::ticks(ticks);
            ingestion::ticks(ticks);
            embedding::ticks(ticks);
            ticks
                .every(5.minutes(), erase)
                .name("sites.erase")
                .when(|host| host.is_server());
            if config.section::<Ryvr>().retention_months > 0 {
                ticks
                    .every(1.days(), console::prune)
                    .immediately()
                    .name("events.prune")
                    .when(|host| host.is_server());
            }
        })
        .with_head(|head, _| {
            // Shown until the page's script sets its own title, and to readers without scripts.
            head.defaults(Head::new().title("RYVR"));
        })
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_services(|app| {
            app.instance_as::<dyn sites::secrets::SecretKeys>(Arc::new(IngestionKeys));
            app.instance_as::<dyn ApiKeys>(Arc::new(IdentityKeys));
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
                .web(sites::icons::routes)
                .web(reporting::routes)
                .web(embedding::routes)
                .routes(reporting::api_routes)
                .routes(embedding::public_routes)
                .routes(|route| {
                    route.get("/health", healthy);
                })
                .routes(ingestion::tracker_routes)
                .health("/up");
            if config.section::<Ryvr>().collector_enabled {
                routing.routes(ingestion::routes);
            }
        })
        .with_middleware(|middleware, config| {
            // The API is for programs: pages of other sites may not read its answers.
            middleware
                .remove::<HandleCors>()
                .remove::<PreventRequestForgery>()
                .prepend(embedding::allow_framing);
            let proxies = &config.section::<health::Proxies>().trusted;
            if !proxies.is_empty()
                && let Err(error) = middleware.try_trust_proxies(proxies)
            {
                tracing::error!("RYVR_TRUSTED_PROXIES is ignored: {error}");
            }
            middleware.web(|web| {
                web.prepend(read_form)
                    .prepend(identity::same_origin)
                    .prepend(identity::remember_cookie)
                    .append(localize)
                    .append(identity::intended)
                    .append(content_security_policy)
                    .append(inertia::middleware(HandleInertiaRequests));
            });
        })
}

pub fn create() -> Application {
    configure().create()
}

/// A large backlog means the event store is down or refusing inserts. Its length is read from the ends
/// of the queue, without a scan.
async fn healthy(events: Inject<Client>, request: Request) -> Response {
    let (clickhouse, database, ingest_writer) = tokio::join!(
        health::passes(async { events.ping().await.map(|()| true) }),
        health::passes(async {
            laravel::db::query!("SELECT 1")
                .scalar::<i64>()
                .await
                .map(|one| one == Some(1))
        }),
        health::passes(async { ingestion::queue_length().await.map(|n| n < 50_000) }),
    );
    let checks = [
        ("clickhouse", clickhouse),
        ("database", database),
        ("ingest_writer", ingest_writer),
    ];
    health::respond(&request, checks.into()).await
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

/// The API reads the keys that identity stores.
struct IdentityKeys;

impl ApiKeys for IdentityKeys {
    fn key_for<'a>(&'a self, token: &'a str) -> FoundKey<'a> {
        Box::pin(async move {
            let Some(key) = identity::keys::find(token).await? else {
                return Ok(None);
            };
            Ok(Some(Key {
                owner_allowed: identity::keys::owner_may(&key).await?,
                id: key.id.to_string(),
                scopes: key.scopes,
                site_ids: key.site_ids,
            }))
        })
    }
}
