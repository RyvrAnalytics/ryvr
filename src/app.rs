use laravel::foundation::ApplicationBuilder;
use laravel::{Application, inertia, model};

use crate::domains::identity::User;
use crate::domains::{identity, ingestion};
use crate::platform::web::{HandleInertiaRequests, content_security_policy};

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(laravel::db::migrations!("database/migrations"))
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_routing(|routing, _| {
            // Hits come from other sites, without cookies, so they are outside the web group.
            routing
                .web(identity::routes)
                .routes(ingestion::routes)
                .health("/up");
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
