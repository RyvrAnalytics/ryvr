//! What people change about their own account.

use laravel::auth::Auth;
use laravel::db;
use laravel::inertia::{self, Inertia, Page, props};
use laravel::prelude::*;
use laravel::validation::InvalidInput;

use super::form::Form;
use super::limits::Limiter;
use super::{User, device, mail, members, password, session};
use crate::shell::toast;

pub async fn edit() -> Page {
    inertia::render(
        "settings/Profile",
        props! { mustVerifyEmail => false, status => inertia::null() },
    )
}

pub async fn appearance() -> Page {
    inertia::render("settings/Appearance", props! {})
}

/// Checks the user's own password again, with a limit on guesses.
pub(super) async fn verify(limits: &Limiter, user: &User, password: String, field: &str) -> laravel::Result<()> {
    let problem = if !limits.allow(&format!("verify|{}", user.id), 6) {
        "Too many attempts. Try again in a minute."
    } else if !password::check(Some(user), password).await? {
        "The password is not correct."
    } else {
        return Ok(());
    };
    Err(InvalidInput::new().with(field, problem).into())
}

fn invalid(field: &str, message: &str) -> laravel::Error {
    InvalidInput::new().with(field, message).into()
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    limits: Inject<Limiter>,
    request: Request,
) -> laravel::Result<Redirect> {
    let mut form = Form::read(&request)?;
    let (name, email, current) = (form.required("name", 100), form.email(), form.raw("current_password"));
    form.finish()?;
    // The address can reset the password, so changing it asks for the password.
    let moved = email != user.email.to_lowercase();
    if moved {
        verify(&limits, &user, current, "current_password").await?;
    }
    if !save(user.id, &name, &email, moved).await? {
        return Err(invalid("email", "This address already has an account."));
    }
    if moved && mail::enabled() {
        let body = format!(
            "The email address of your RYVR account was changed to {email}. If this was not you, ask an owner for help now.\n"
        );
        mail::notify(user.email, "Your RYVR email address was changed", body)?;
    }
    toast("Profile updated.")?;
    Ok(Redirect::to("/settings/profile").status(303))
}

/// Also ends open password resets when the address changes. Says no when it is taken.
async fn save(id: i64, name: &str, email: &str, moved: bool) -> laravel::Result<bool> {
    let saved = db::transaction(async |tx| {
        if moved {
            db::query!(tx, "DELETE FROM password_resets WHERE user_id = {id}")
                .delete()
                .await?;
        }
        db::query!(tx, "UPDATE users SET name = {name}, email = {email} WHERE id = {id}")
            .update()
            .await
    })
    .await;
    match saved {
        Ok(_) => Ok(true),
        Err(error) if db::is_unique_violation(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    limits: Inject<Limiter>,
    inertia: Inertia,
    request: Request,
) -> laravel::Result<Redirect> {
    let form = Form::read(&request)?;
    verify(&limits, &user, form.raw("password"), "password").await?;
    if !members::delete(user.id).await? {
        return Err(invalid(
            "password",
            "You are the only owner. Make someone else an owner first.",
        ));
    }
    request.session()?.invalidate()?;
    inertia.clear_history();
    Ok(Redirect::to("/login").status(303))
}

pub async fn save_password(
    auth: Auth<User>,
    Authenticated(user): Authenticated<User>,
    limits: Inject<Limiter>,
    request: Request,
) -> laravel::Result<Redirect> {
    let mut form = Form::read(&request)?;
    verify(&limits, &user, form.raw("current_password"), "current_password").await?;
    let chosen = form.new_password();
    form.finish()?;
    let Some(user) = set_password(&user, chosen, async || Ok(true)).await? else {
        laravel::abort!(401, "Your password changed. Sign in again.");
    };
    session::renew(&auth, request.session()?, &user).await?;
    toast("Password updated. Other devices were signed out.")?;
    Ok(Redirect::to("/settings/security")
        .status(303)
        .with_cookie(device::remember(&user)))
}

/// Changes a password while it is still the one the decision was based on and `allowed` agrees, and
/// ends what the old one opened: sessions and reset links.
pub(super) async fn set_password(
    user: &User,
    chosen: String,
    allowed: impl AsyncFnOnce() -> laravel::Result<bool> + Send,
) -> laravel::Result<Option<User>> {
    let (id, old, new) = (user.id, user.password.clone(), password::make(chosen).await?);
    db::transaction(async |tx| {
        if !allowed().await? {
            return Ok(None);
        }
        let changed = db::query!(
            tx,
            "UPDATE users SET password = {new} WHERE id = {id} AND password = {old}"
        )
        .update()
        .await?;
        if changed == 0 {
            return Ok(None);
        }
        db::query!(tx, "DELETE FROM password_resets WHERE user_id = {id}")
            .delete()
            .await?;
        db::query!(tx, "DELETE FROM logins WHERE user_id = {id}")
            .delete()
            .await?;
        User::find(id).await
    })
    .await
}
