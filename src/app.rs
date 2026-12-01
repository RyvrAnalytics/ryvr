use laravel::foundation::ApplicationBuilder;
use laravel::{Application, inertia, model};

use crate::config::Ryvr;
use crate::domains::identity::User;
use crate::domains::{exclusions, identity, ingestion, installation, reporting::Analytics, sites};
use crate::platform::clickhouse::Client;
use crate::shell::{HandleInertiaRequests, content_security_policy, read_form};
use std::sync::Arc;

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(laravel::db::migrations!("database/migrations"))
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_services(|app| {
            app.instance_as::<dyn sites::secrets::SecretKeys>(Arc::new(sites::secrets::PendingSecretKeys));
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
        .with_routing(|routing, _| {
            // Hits come from other sites, without cookies, so they are outside the web group.
            routing
                .web(identity::routes)
                .web(installation::routes)
                .web(exclusions::routes)
                .web(sites::routes)
                .routes(ingestion::routes)
                .health("/up");
        })
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.prepend(read_form)
                    .append(content_security_policy)
                    .append(inertia::middleware(HandleInertiaRequests));
            });
        })
}

pub fn create() -> Application {
    configure().create()
}
