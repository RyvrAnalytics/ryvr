use laravel::axum::Extension;
use laravel::config::Section;
use laravel::http::{Next, middleware};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::json;

use super::forms::{Form, timezones};
use super::goals::{self, Goal};
use super::secrets::SecretKeys;
use super::{Site, store};
use crate::config::Ryvr;
use crate::domains::exclusions::{self, translated_fields};
use crate::domains::gate::{Capability::*, require};
use crate::domains::identity::User;
use crate::platform::clickhouse::Client;
use crate::platform::lang::{t, tr};
use crate::shell::{once, toast};

pub fn routes(route: &mut Router) {
    route.middleware(require(ManageSites)).group(|route| {
        route.get("/sites/new", create);
        route.post("/sites", add);
        route.middleware(active_site).group(|route| {
            route.put("/sites/{site}/settings", update);
            route.post("/sites/{site}/rotate-key", rotate);
            route.post("/sites/{site}/archive", archive);
            route.delete("/sites/{site}", remove);
            route.post("/sites/{site}/secret-keys", add_secret);
            route.post("/sites/{site}/secret-keys/{id}/rotate", add_secret);
            route.delete("/sites/{site}/secret-keys/{id}", delete_secret);
        });
    });
    route
        .get("/sites/{site}/settings", edit)
        .middleware((require(ViewAnalytics), active_site));
    route.middleware((require(ManageGoals), active_site)).group(|route| {
        route.post("/sites/{site}/goals", add_goal);
        route.delete("/sites/{site}/goals/{id}", delete_goal);
    });
}

#[middleware]
pub(crate) async fn active_site(mut request: Request, next: Next) -> laravel::Result<Response> {
    let site = store::find(request.route("site").or_abort(404)?).await?;
    request.extensions_mut().insert(site);
    Ok(next.run(request).await)
}

async fn create() -> Page {
    inertia::render("sites/Create", props! { timezone => "UTC", timezones => timezones() })
}

async fn add(request: Request) -> laravel::Result<Redirect> {
    let mut form = Form::read(&request)?;
    let name = form.required("name", 100);
    let domain = form.domain();
    let zone = form.timezone();
    form.finish()?;
    let site = store::add(&name, &domain, &zone).await?;
    toast(&t("Site added."))?;
    Ok(Redirect::to(format!("/sites/{}", site.id)).status(303))
}

/// The line that people paste into their site.
pub fn snippet(site: &Site, config: &Ryvr, request: &Request) -> String {
    let origin = request.origin();
    let tracker = config
        .tracker_url
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&origin)
        .trim_end_matches('/');
    let hash = if site.hash_routing { " data-hash" } else { "" };
    format!(
        r#"<script defer src="{tracker}/r.js" data-key="{}"{hash}></script>"#,
        site.ingest_key
    )
}

async fn edit(
    Authenticated(user): Authenticated<User>,
    Extension(site): Extension<Site>,
    config: Section<Ryvr>,
    keys: Inject<dyn SecretKeys>,
    request: Request,
) -> laravel::Result<Page> {
    let manage = user.role.can(ManageSites);
    let snippet = manage.then(|| snippet(&site, &config, &request));
    let rules = exclusions::store::own(&site.id).await?;
    let org_rules = exclusions::store::own("").await?;
    let goals = goals::goals(&site.id).await?;
    let secret_keys = if manage {
        keys.secret_keys(&site.id).await?
    } else {
        Vec::new()
    };
    Ok(inertia::render(
        "sites/Settings",
        props! {
            site => json!({"id": site.id, "name": site.name, "domain": site.domain, "allowed_hostnames": site.allowed_hostnames,
                "timezone": site.timezone, "environment": site.environment, "hash_routing": site.hash_routing,
                "ingest_key": manage.then_some(&site.ingest_key)}),
            snippet, timezones => timezones(), rules => exclusions::store::show(&rules),
            orgRules => exclusions::store::show(&org_rules), goals, fields => translated_fields(),
            canManage => manage, canManageGoals => user.role.can(ManageGoals), canManageExclusions => user.role.can(ManageExclusions),
            clientIp => request.ip().to_string(), secretKeys => secret_keys,
        },
    ))
}

async fn update(Extension(mut site): Extension<Site>, request: Request) -> laravel::Result<Redirect> {
    let mut form = Form::read(&request)?;
    site.name = form.required("name", 100);
    site.domain = form.domain();
    site.allowed_hostnames = form.hostnames();
    site.timezone = form.timezone();
    site.environment = form.one_of("environment", &["production", "staging", "development"]);
    site.hash_routing = form.boolean("hash_routing");
    form.finish()?;
    store::update(&site).await?;
    toast(&t("Site settings saved."))?;
    Ok(Redirect::back().status(303))
}

async fn rotate(Extension(site): Extension<Site>) -> laravel::Result<Redirect> {
    store::rotate_key(&site.id).await?;
    toast(&t(
        "New tracking key created. Update the snippet on your site; the old key no longer works.",
    ))?;
    Ok(Redirect::back().status(303))
}

async fn archive(Extension(site): Extension<Site>) -> laravel::Result<Redirect> {
    store::archive(&site.id).await?;
    toast(&tr(
        ":name archived. Its data is kept; tracking stopped.",
        &[("name", &site.name)],
    ))?;
    Ok(Redirect::to("/sites").status(303))
}

async fn remove(
    Extension(site): Extension<Site>,
    events: Inject<Client>,
    request: Request,
) -> laravel::Result<Redirect> {
    if Form::read(&request)?.text("confirm") != site.domain {
        laravel::validation::invalid!(confirm => t("Type the domain exactly to confirm."));
    }
    store::delete(&site.id).await?;
    if events.erase_site(&site.id).await.is_err() {
        toast(&t(
            "Site deleted. Its data is erased as soon as the event store answers.",
        ))?;
    } else {
        toast(&t("Site and all of its data deleted."))?;
    }
    Ok(Redirect::to("/sites").status(303))
}

async fn add_goal(Extension(site): Extension<Site>, request: Request) -> laravel::Result<Redirect> {
    let mut form = Form::read(&request)?;
    let goal = Goal {
        id: String::new(),
        site: site.id,
        name: form.required("name", 100),
        kind: form.one_of("type", &["pageview", "event"]),
        value: form.required("value", 500),
    };
    if goal.kind == "pageview" && !goal.value.starts_with('/') {
        form.fail("value", t("Start the path with a slash."));
    }
    form.finish()?;
    goals::add_goal(&goal).await?;
    toast(&t("Goal added."))?;
    Ok(Redirect::back().status(303))
}

async fn delete_goal(Extension(site): Extension<Site>, request: Request) -> laravel::Result<Redirect> {
    goals::delete_goal(&site.id, request.route("id").or_abort(404)?).await?;
    toast(&t("Goal removed."))?;
    Ok(Redirect::back().status(303))
}

async fn add_secret(
    Extension(site): Extension<Site>,
    keys: Inject<dyn SecretKeys>,
    request: Request,
) -> laravel::Result<Redirect> {
    let key = keys
        .add_secret_key(&site.id, request.route("id").unwrap_or_default())
        .await?;
    once(request.session()?, "newIngestKey", key);
    Ok(Redirect::back().status(303))
}

async fn delete_secret(
    Extension(site): Extension<Site>,
    keys: Inject<dyn SecretKeys>,
    request: Request,
) -> laravel::Result<Redirect> {
    keys.delete_secret_key(&site.id, request.route("id").or_abort(404)?)
        .await?;
    toast(&t("Secret ingest key revoked."))?;
    Ok(Redirect::back().status(303))
}
