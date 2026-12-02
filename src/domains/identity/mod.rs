//! Accounts, roles, sign-in, and the keys people issue.

mod access;
mod device;
mod form;
pub mod invitations;
pub mod keys;
mod limits;
mod login;
mod mail;
pub mod members;
mod model;
pub mod passkeys;
mod password;
mod profile;
mod registration;
pub mod reset;
mod security;
mod session;
pub mod two_factor;

use laravel::auth::{Authenticate, RedirectIfAuthenticated};
use laravel::container::Registrar;
use laravel::task::Ticks;
use laravel::{db, inertia, prelude::*};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::domains::gate::{Capability::*, require};
use access::confirmed;

use crate::domains::reporting::index as home;
use crate::platform::lang::t;

pub use access::{intended, same_origin};
pub use limits::{Limiter, network};
pub use model::{Role, User, UserFactory};
pub use password::PasswordSlots;
pub use session::{remember_cookie, sign_in};

pub fn services(app: &mut Registrar) {
    app.sessions().extend(session::DRIVER, async |_app| Ok(session::Logins));
    app.instance(Limiter::default());
    app.instance(PasswordSlots::default());
}

pub fn ticks(ticks: &mut Ticks) {
    ticks
        .every(1.hours(), session::purge)
        .immediately()
        .name("identity.purge")
        .when(|host| host.is_server());
}

pub fn routes(route: &mut Router) {
    route.get("/", async || Redirect::to("/sites"));
    route.get("/invitations/{token}", invitations::show);
    route.post("/logout", login::destroy);

    route.middleware(RedirectIfAuthenticated).group(|route| {
        route.get("/login", login::create);
        route.post("/login", login::store);
        route.get("/register", registration::create);
        route.post("/register", registration::store);
        route.get("/two-factor-challenge", login::challenge);
        route.post("/two-factor-challenge", login::answer);
        route.get("/forgot-password", reset::forgot);
        route.post("/forgot-password", reset::send);
        route.get("/reset-password/{token}", reset::edit);
        route.post("/reset-password", reset::update);
        route.get("/passkeys/login/options", passkeys::challenge);
        route.post("/passkeys/login", passkeys::sign_in);
    });

    route.middleware(Authenticate).group(|route| {
        route.get("/user/confirm-password", security::confirm_password);
        route.post("/user/confirm-password", security::check_password);
        route.get("/passkeys/confirm/options", passkeys::challenge);
        route.post("/passkeys/confirm", passkeys::confirm);
        route.get("/settings/profile", profile::edit);
        route.patch("/settings/profile", profile::update);
        route.delete("/settings/profile", profile::destroy);
        route.get("/settings/appearance", profile::appearance);
        route.put("/settings/password", profile::save_password);
        route.get("/workspace/members", members::index);
        // Who may remove whom, or revoke which key, depends on the one that is named.
        route.delete("/workspace/members/{id}", members::destroy);
        route.delete("/workspace/api-keys/{id}", keys::destroy);
    });

    route.middleware(require(ManageMembers)).group(|route| {
        route.post("/workspace/members/invite", invitations::store);
        route.put("/workspace/members/{id}", members::update);
        route.delete("/workspace/invitations/{id}", invitations::destroy);
    });

    route.middleware(require(UseApi)).group(|route| {
        route.get("/workspace/api-keys", keys::index);
        route.post("/workspace/api-keys", keys::store);
    });

    route.middleware(confirmed).group(|route| {
        route.get("/settings/security", security::edit);
        route.get("/user/passkeys/options", passkeys::options);
        route.post("/user/passkeys", passkeys::store);
        route.delete("/user/passkeys/{id}", passkeys::destroy);
        route.prefix("/user").group(|route| {
            route.post("/two-factor-authentication", security::enable);
            route.delete("/two-factor-authentication", security::disable);
            route.post("/confirmed-two-factor-authentication", security::confirm);
            route.get("/two-factor-qr-code", security::qr_code);
            route.get("/two-factor-secret-key", security::secret_key);
            route.get("/two-factor-recovery-codes", security::recovery_codes);
            route.post("/two-factor-recovery-codes", security::new_recovery_codes);
        });
    });
}

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

/// How random tokens are stored. They have over 190 bits of entropy, so a plain hash is enough.
fn digest(token: &str) -> String {
    hex::encode(Sha256::digest(token))
}

/// Someone's role changed while the request was running, or was never enough.
fn changed() -> laravel::Error {
    laravel::abort_with(403, t("You do not have access to this."))
}

/// Says whether someone still has the role a decision was based on.
async fn has_role(user: &User) -> laravel::Result<bool> {
    let found: Option<i64> = db::query!("SELECT 1 FROM users WHERE id = {user.id} AND role = {user.role}")
        .scalar()
        .await?;
    Ok(found.is_some())
}

fn toast_error(message: &str) -> laravel::Result<()> {
    inertia::flash("toast", json!({"type": "error", "message": message}))
}
