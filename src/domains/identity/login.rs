use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::inertia::{self, Inertia, props};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::validation::ValidRequest;

use super::User;

#[laravel::input]
#[validate(anyone)]
pub struct Credentials {
    #[transform(lowercase)]
    #[validate(required, email)]
    email: String,
    #[validate(required)]
    password: Password,
    #[serde(default)]
    remember: bool,
}

#[laravel::auth::page(login)]
pub async fn create() -> laravel::Result<Response> {
    // The first visitor of an empty install makes the owner's account.
    if !User::query().exists().await? {
        return Ok(Redirect::to("/register").into_response());
    }

    Ok(inertia::render(
        "auth/Login",
        props! { "canResetPassword" => false, "status" => inertia::null() },
    )
    .into_response())
}

pub async fn store(auth: Auth<User>, form: ValidRequest<Credentials>) -> laravel::Result<Redirect> {
    let limit = Limit::per_minute(5);
    let key = format!("login:{}|{}", form.email, form.request().ip());
    rate_limit::check(&key, limit).await??;

    // Counted before the slow password check, so parallel guesses count too.
    rate_limit::hit(&key, limit).await?;
    auth.attempt(&form.email, &form.password)
        .remember(form.remember)
        .await?;
    rate_limit::clear(&key).await?;

    Ok(Redirect::intended(super::home, ()))
}

pub async fn destroy(auth: Auth<User>, inertia: Inertia) -> laravel::Result<Redirect> {
    auth.logout().await?;
    inertia.clear_history();

    Ok(Redirect::to("/login"))
}
