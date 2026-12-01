use laravel::foundation::ApplicationBuilder;
use laravel::{Application, inertia, model};

use crate::domains::identity::User;
use crate::domains::{identity, ingestion};
use crate::shell::{HandleInertiaRequests, content_security_policy};

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(laravel::db::migrations!("database/migrations"))
        .with_services(ingestion::services)
        .with_ticks(|ticks, _| ingestion::ticks(ticks))
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_routing(|routing, config| {
            // Hits come from other sites, without cookies, so they are outside the web group.
            routing
                .web(identity::routes)
                .routes(ingestion::tracker_routes)
                .health("/up");
            if config.section::<crate::config::Ryvr>().collector_enabled {
                routing.routes(ingestion::routes);
            }
        })
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.append(content_security_policy)
                    .append(inertia::middleware(HandleInertiaRequests));
            });
        })
}

pub fn create() -> Application {
    configure().create()
}
