use laravel::inertia::{self, Page, props};
use laravel::prelude::*;

use super::{Rule, store, translated_fields};
use crate::domains::gate::{Capability::*, require};
use crate::domains::identity::User;
use crate::domains::sites::{active_site, forms::Form};
use crate::platform::lang::t;
use crate::shell::toast;

pub fn routes(route: &mut Router) {
    route
        .get("/workspace/exclusions", index)
        .middleware(require(ViewAnalytics));
    route.middleware(require(ManageExclusions)).group(|route| {
        route.prefix("/workspace/exclusions").group(writes);
        route
            .prefix("/sites/{site}/exclusions")
            .middleware(active_site)
            .group(writes);
    });
}

fn writes(route: &mut Router) {
    route.post("/", add);
    route.patch("/{id}", enable);
    route.delete("/{id}", remove);
}

async fn index(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Page> {
    Ok(inertia::render(
        "workspace/Exclusions",
        props! {
            rules => store::show(&store::own("").await?), fields => translated_fields(),
            canManage => user.role.can(ManageExclusions), clientIp => request.ip().to_string(),
        },
    ))
}

async fn add(request: Request) -> laravel::Result<Redirect> {
    let form = Form::read(&request)?;
    let rule = Rule {
        field: form.text("field"),
        operator: form.text("operator"),
        value: form.text("value"),
        note: form.text("note"),
        ..Rule::default()
    };
    store::add(request.route("site").unwrap_or_default(), rule).await?;
    toast(&t("Exclusion rule added. It applies to new traffic now."))?;
    Ok(Redirect::back().status(303))
}

async fn enable(request: Request) -> laravel::Result<Redirect> {
    let enabled = Form::read(&request)?.boolean("enabled");
    store::enable(
        request.route("site").unwrap_or_default(),
        request.route("id").or_abort(404)?,
        enabled,
    )
    .await?;
    Ok(Redirect::back().status(303))
}

async fn remove(request: Request) -> laravel::Result<Redirect> {
    store::delete(
        request.route("site").unwrap_or_default(),
        request.route("id").or_abort(404)?,
    )
    .await?;
    toast(&t("Exclusion rule removed."))?;
    Ok(Redirect::back().status(303))
}
