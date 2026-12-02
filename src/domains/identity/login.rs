use laravel::auth::Auth;
use laravel::inertia::{self, Inertia, props};
use laravel::prelude::*;
use laravel::validation::invalid;
use serde::{Deserialize, Serialize};

use super::form::Form;
use super::limits::{Limiter, network};
use super::two_factor::{self, LOCK_AFTER};
use super::{User, device, mail, now, password, session};
use crate::platform::lang::{t, t_in, tr};

#[laravel::auth::page(login)]
pub async fn create(request: Request) -> laravel::Result<Response> {
    // The first visitor of an empty install makes the owner's account.
    if !User::query().exists().await? {
        return Ok(Redirect::to("/register").status(303).into_response());
    }
    let expired = request
        .uri()
        .query()
        .is_some_and(|query| url::form_urlencoded::parse(query.as_bytes()).any(|(key, _)| key == "expired"));
    let status = request
        .session()?
        .pull::<String>("status")
        .or_else(|| expired.then(|| t("That reset link has expired. Ask for a new one.")));

    Ok(inertia::render(
        "auth/Login",
        props! { "canResetPassword" => mail::enabled(), "status" => status },
    )
    .into_response())
}

pub async fn store(auth: Auth<User>, limits: Inject<Limiter>, request: Request) -> laravel::Result<Response> {
    let form = Form::read(&request)?;
    let email = form.text("email").to_lowercase();
    limits.check(&request, "login", 30)?;
    let user = User::by_email(&email).await?;

    // Attempts are counted before the slow password check, so parallel guesses count too. The
    // account limit holds across addresses, except for browsers that signed in before.
    let pair = format!("pair|{email}|{}", network(request.ip()));
    let account = format!("account|{email}");
    let allowed = match device::recognise(&request, user.as_ref()) {
        Some(device) => limits.allow(&format!("device|{device}"), 5),
        None => limits.allow(&pair, 5) && limits.allow(&account, 20),
    };
    if !allowed {
        invalid!(email => t("Too many sign-in attempts. Try again in a minute."));
    }
    let right = password::check(user.as_ref(), form.raw("password")).await?;
    let Some(user) = user.filter(|_| right) else {
        invalid!(email => t("These credentials do not match our records."));
    };
    limits.reset(&pair);
    limits.reset(&account);

    let (session, remember) = (request.session()?, form.boolean("remember"));
    if two_factor::find(user.id).await?.is_some_and(|two| two.confirmed) {
        session.regenerate()?;
        session.put("challenge", Challenge::new(&user, remember));
        return Ok(Redirect::to("/two-factor-challenge").status(303).into_response());
    }
    session::sign_in(&auth, session, &user, remember).await
}

pub async fn destroy(auth: Auth<User>, inertia: Inertia) -> laravel::Result<Redirect> {
    auth.logout().await?;
    inertia.clear_history();

    Ok(Redirect::to("/login").status(303))
}

/// Someone who gave a correct password and still owes a code.
#[derive(Serialize, Deserialize)]
struct Challenge {
    user: i64,
    remember: bool,
    until: i64,
    proof: String,
}

impl Challenge {
    fn new(user: &User, remember: bool) -> Self {
        Self {
            user: user.id,
            remember,
            until: now() + 600,
            proof: password::fingerprint(&user.password),
        }
    }

    /// Ends with its time, its user, and the password it was opened with.
    async fn open(session: &Session) -> laravel::Result<Option<(User, bool)>> {
        let Some(challenge) = session.get::<Self>("challenge").filter(|c| now() <= c.until) else {
            return Ok(None);
        };
        let user = User::find(challenge.user).await?;
        Ok(user
            .filter(|user| password::fingerprint(&user.password) == challenge.proof)
            .map(|user| (user, challenge.remember)))
    }
}

pub async fn challenge(session: Session) -> laravel::Result<Response> {
    if Challenge::open(&session).await?.is_none() {
        return Ok(Redirect::to("/login").status(303).into_response());
    }
    Ok(inertia::render("auth/TwoFactorChallenge", props! {}).into_response())
}

pub async fn answer(auth: Auth<User>, limits: Inject<Limiter>, request: Request) -> laravel::Result<Response> {
    let session = request.session()?;
    let Some((user, remember)) = Challenge::open(session).await? else {
        return Ok(Redirect::to("/login").status(303).into_response());
    };
    let form = Form::read(&request)?;
    if !limits.allow(&format!("totp|{}", user.id), 5) {
        invalid!(code => t("Too many attempts. Try again in a minute."));
    }
    let wait = two_factor::find(user.id).await?.map_or(0, |two| two.locked_until) - now();
    if wait > 0 {
        let minutes = (wait / 60 + 1).to_string();
        invalid!(code => tr("Too many wrong codes. Try again in :minutes minutes.", &[("minutes", &minutes)]));
    }
    let recovery = form.text("recovery_code");
    let right = if recovery.is_empty() {
        two_factor::sign_in_code(user.id, &form.text("code")).await?
    } else {
        two_factor::use_recovery_code(user.id, &recovery).await?
    };
    let failures = two_factor::record(user.id, right).await?;
    if failures == LOCK_AFTER && mail::enabled() {
        let locale = mail::locale_of(&user);
        mail::notify(
            user.email.clone(),
            t_in(locale, "Wrong two-factor codes on your RYVR account", &[]),
            t_in(
                locale,
                "Someone who knows your password entered several wrong two-factor codes. If this was not you, change your password now.",
                &[],
            ) + "\n",
        )?;
    }
    if !right && recovery.is_empty() {
        invalid!(code => t("The code was not correct."));
    }
    if !right {
        invalid!(recovery_code => t("The code was not correct."));
    }
    session::sign_in(&auth, session, &user, remember).await
}
