//! Forgotten passwords.

use laravel::db;
use laravel::inertia::{self, props};
use laravel::prelude::*;
use laravel::validation::invalid;

use super::form::Form;
use super::limits::Limiter;
use super::{User, device, digest, mail, now, password, profile};
use crate::platform::lang::{t, t_in, translatable};

const EXPIRED: &str = translatable("That reset link has expired. Ask for a new one.");
const LIFETIME: i64 = 3600;

/// Returns the plain token, which is not stored.
pub async fn add(user: i64) -> laravel::Result<String> {
    let token = laravel::str::random(40);
    let (hash, expires) = (digest(&token), now() + LIFETIME);
    db::query!("INSERT INTO password_resets (token_hash, user_id, expires_at) VALUES ({hash}, {user}, {expires})")
        .insert()
        .await?;
    Ok(token)
}

/// A link that sets a new password, for one hour.
pub async fn link(user: i64) -> laravel::Result<String> {
    Ok(format!("{}/reset-password/{}", mail::base_url(), add(user).await?))
}

/// The user a reset token belongs to.
pub async fn find(token: &str) -> laravel::Result<Option<User>> {
    let (hash, now) = (digest(token), now());
    let user: Option<i64> =
        db::query!("SELECT user_id FROM password_resets WHERE token_hash = {hash} AND expires_at > {now}")
            .scalar()
            .await?;
    match user {
        Some(user) => User::find(user).await,
        None => Ok(None),
    }
}

pub async fn forgot(session: Session) -> laravel::Result<inertia::Page> {
    laravel::abort_unless(mail::enabled(), 404)?;
    Ok(inertia::render(
        "auth/ForgotPassword",
        props! { status => session.pull::<String>("status") },
    ))
}

pub async fn send(limits: Inject<Limiter>, request: Request) -> laravel::Result<Redirect> {
    laravel::abort_unless(mail::enabled(), 404)?;
    limits.check(&request, "reset", 10)?;
    let mut form = Form::read(&request)?;
    let email = form.email();
    form.finish()?;

    // The answer and the time it takes are the same whether or not the address has an account, and
    // when two links are already on their way to it, whoever asked for them.
    if limits.allow(&format!("reset address|{email}"), 2)
        && let Some(user) = User::by_email(&email).await?
    {
        let locale = mail::locale_of(&user);
        let body = format!(
            "{}\n\n{}\n{}\n\n{}\n",
            t_in(
                locale,
                "Someone asked to reset the password for your RYVR account.",
                &[]
            ),
            t_in(locale, "Choose a new password:", &[]),
            link(user.id).await?,
            t_in(
                locale,
                "The link works for one hour. If this was not you, ignore this message.",
                &[]
            ),
        );
        mail::notify(user.email, t_in(locale, "Reset your RYVR password", &[]), body)?;
    }
    request.session()?.put(
        "status",
        t("If that address has an account, a reset link is on its way."),
    );
    Ok(Redirect::back().status(303))
}

pub async fn edit(request: Request) -> laravel::Result<Response> {
    let token = request.route("token").unwrap_or_default();
    let Some(user) = find(token).await? else {
        // No session: anyone can ask for this page as often as they like.
        return Ok(Redirect::to("/login?expired=1").status(303).into_response());
    };
    Ok(inertia::render(
        "auth/ResetPassword",
        props! { email => user.email, token => token, passwordRules => password::RULES },
    )
    .into_response())
}

pub async fn update(limits: Inject<Limiter>, request: Request) -> laravel::Result<Redirect> {
    limits.check(&request, "save reset", 10)?;
    let mut form = Form::read(&request)?;
    let chosen = form.new_password();
    let token = form.text("token");
    form.finish()?;
    let Some(user) = find(&token).await? else {
        invalid!(email => t(EXPIRED));
    };
    // Only while the link still works, so it changes a password once.
    let hash = digest(&token);
    let user = profile::set_password(&user, chosen, async || {
        let used = db::query!("DELETE FROM password_resets WHERE token_hash = {hash}")
            .delete()
            .await?;
        Ok(used > 0)
    })
    .await?;
    let Some(user) = user else {
        invalid!(email => t(EXPIRED));
    };
    request
        .session()?
        .put("status", t("Your password was changed. Sign in with the new one."));
    Ok(Redirect::to("/login").status(303).with_cookie(device::remember(&user)))
}
