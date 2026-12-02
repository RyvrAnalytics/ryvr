use laravel::db;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde::Serialize;
use serde_json::json;

use crate::domains::gate::{Capability::*, require};
use crate::domains::identity::User;
use crate::domains::sites::{
    forms::{Form, timezones},
    store as sites,
};
use crate::platform::lang::t;
use crate::shell::toast;

#[derive(Debug, Serialize)]
pub struct Settings {
    pub name: String,
    pub timezone: String,
    pub mcp_enabled: bool,
}

impl Settings {
    pub fn zone(&self) -> chrono_tz::Tz {
        self.timezone.parse().unwrap_or(chrono_tz::UTC)
    }
}

pub async fn settings() -> laravel::Result<Settings> {
    let mut settings = Settings {
        name: "RYVR".into(),
        timezone: "UTC".into(),
        mcp_enabled: true,
    };
    for (key, value) in db::query!("SELECT name, value FROM settings WHERE name IN ('name', 'timezone', 'mcp')")
        .select_as::<(String, String)>()
        .await?
    {
        match key.as_str() {
            "name" => settings.name = value,
            "timezone" => settings.timezone = value,
            "mcp" => settings.mcp_enabled = value == "on",
            _ => {}
        }
    }
    Ok(settings)
}

pub async fn save(settings: &Settings) -> laravel::Result<()> {
    let mcp = if settings.mcp_enabled { "on" } else { "off" };
    db::query!("INSERT INTO settings (name, value) VALUES ('name', {settings.name}), ('timezone', {settings.timezone}), ('mcp', {mcp})
        ON CONFLICT(name) DO UPDATE SET value = excluded.value").insert().await?;
    Ok(())
}

pub fn routes(route: &mut Router) {
    route
        .get("/dashboard", async || Redirect::to("/sites").status(303))
        .middleware(require(ViewAnalytics));
    route.get("/workspace", edit).middleware(require(ViewAnalytics));
    route.middleware(require(ManageInstall)).group(|route| {
        route.get("/start", start);
        route.post("/start", finish);
        route.put("/workspace", update);
    });
    route
        .post("/workspace/sites/{id}/restore", restore)
        .middleware(require(ManageSites));
}

async fn start() -> Page {
    inertia::render("onboarding/Start", props! { timezones => timezones() })
}

async fn finish(request: Request) -> laravel::Result<Redirect> {
    let mut form = Form::read(&request)?;
    let workspace = form.required("workspace", 100);
    let timezone = form.timezone();
    let name = form.required("site_name", 100);
    let domain = form.domain();
    form.finish()?;
    let site = db::transaction(async |_| {
        let mut settings = settings().await?;
        settings.name = workspace;
        settings.timezone = timezone;
        save(&settings).await?;
        sites::add(&name, &domain, &settings.timezone).await
    })
    .await?;
    Ok(Redirect::to(format!("/sites/{}", site.id)).status(303))
}

async fn edit(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let settings = settings().await?;
    let archived: Vec<_> = sites::archived()
        .await?
        .iter()
        .map(|site| {
            json!({
                "id": site.id, "name": site.name, "domain": site.domain,
                "archived_at": site.archived_at.map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
            })
        })
        .collect();
    Ok(inertia::render(
        "workspace/General",
        props! { settings, timezones => timezones(), archived,
        canManage => user.role.can(ManageInstall), canManageSites => user.role.can(ManageSites) },
    ))
}

async fn update(request: Request) -> laravel::Result<Redirect> {
    let mut form = Form::read(&request)?;
    let settings = Settings {
        name: form.required("name", 100),
        timezone: form.timezone(),
        mcp_enabled: form.boolean("mcp_enabled"),
    };
    form.finish()?;
    save(&settings).await?;
    toast(&t("Settings saved."))?;
    Ok(Redirect::back().status(303))
}

async fn restore(Params(id): Params<String>) -> laravel::Result<Redirect> {
    sites::restore(&id).await?;
    toast(&t("Site restored. It is collecting again."))?;
    Ok(Redirect::back().status(303))
}
