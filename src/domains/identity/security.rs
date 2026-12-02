//! The second factor's settings, and asking for the password again.

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::validation::invalid;
use serde_json::{Value, json};

use super::form::Form;
use super::limits::Limiter;
use super::two_factor::{self, TwoFactor};
use super::{User, passkeys, password, profile, session};
use crate::platform::lang::t;
use crate::shell::toast;

async fn two_factor(user: &User) -> laravel::Result<TwoFactor> {
    two_factor::find(user.id).await?.or_abort(404)
}

pub async fn edit(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let can_manage_passkeys = passkeys::relying_party().is_some();
    let passkeys = passkeys::props(user.id).await?;
    Ok(inertia::render(
        "settings/Security",
        props! {
            canManageTwoFactor => true, canManagePasskeys => can_manage_passkeys, passkeys, passwordRules => password::RULES,
            twoFactorEnabled => two_factor(&user).await?.confirmed, requiresConfirmation => true,
        },
    ))
}

pub async fn enable(Authenticated(user): Authenticated<User>) -> laravel::Result<Redirect> {
    two_factor::enable(user.id).await?;
    Ok(Redirect::back().status(303))
}

pub async fn disable(Authenticated(user): Authenticated<User>) -> laravel::Result<Redirect> {
    two_factor::disable(user.id).await?;
    toast(&t("Two-factor authentication is off."))?;
    Ok(Redirect::back().status(303))
}

pub async fn confirm(
    Authenticated(user): Authenticated<User>,
    limits: Inject<Limiter>,
    request: Request,
) -> laravel::Result<Redirect> {
    let form = Form::read(&request)?;
    if !limits.allow(&format!("totp|{}", user.id), 5) {
        invalid!(code => t("Too many attempts. Try again in a minute."));
    }
    let two = two_factor(&user).await?;
    if !two_factor::check_code(user.id, &two, &form.text("code")).await? || !two_factor::confirm(user.id, &two).await? {
        invalid!(code => t("The code was not correct."));
    }
    toast(&t("Two-factor authentication is on."))?;
    Ok(Redirect::back().status(303))
}

/// The secret is only shown during setup.
async fn setup(user: &User) -> laravel::Result<String> {
    let two = two_factor(user).await?;
    laravel::abort_if(two.secret.is_empty() || two.confirmed, 404)?;
    Ok(two.secret)
}

pub async fn qr_code(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<Value>> {
    let link = two_factor::link(&user, &setup(&user).await?);
    Ok(Json(json!({"svg": two_factor::qr_svg(&link)?, "url": link})))
}

pub async fn secret_key(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<Value>> {
    Ok(Json(json!({"secretKey": setup(&user).await?})))
}

pub async fn recovery_codes(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<Vec<String>>> {
    Ok(Json(two_factor(&user).await?.codes))
}

pub async fn new_recovery_codes(Authenticated(user): Authenticated<User>) -> laravel::Result<Redirect> {
    laravel::abort_unless(two_factor::replace_codes(user.id).await?, 404)?;
    toast(&t("New recovery codes created."))?;
    Ok(Redirect::back().status(303))
}

pub async fn confirm_password() -> Page {
    inertia::render("auth/ConfirmPassword", props! {})
}

pub async fn check_password(
    Authenticated(user): Authenticated<User>,
    limits: Inject<Limiter>,
    request: Request,
) -> laravel::Result<Redirect> {
    let form = Form::read(&request)?;
    profile::verify(&limits, &user, form.raw("password"), "password").await?;
    session::confirm(request.session()?);
    Ok(Redirect::intended(edit, ()).status(303))
}
