use laravel::auth::Auth;
use laravel::db;
use laravel::hash::Password;
use laravel::inertia::{self, Page, props};
use laravel::model::create;
use laravel::prelude::*;
use laravel::validation::invalid;

use super::{Role, User};

#[laravel::input]
#[validate(anyone)]
pub struct NewAccount {
    #[validate(required, max_length(100))]
    name: String,
    #[transform(lowercase)]
    #[validate(required, email, max_length(255))]
    email: String,
    #[validate(required, min_length(12), confirmed)]
    password: Password,
}

pub async fn create() -> laravel::Result<Page> {
    let open = !User::query().exists().await?;

    Ok(inertia::render(
        "auth/Register",
        props! {
            "passwordRules" => "minlength: 12; maxlength: 72;",
            "registrationOpen" => open,
            "invitedEmail" => inertia::null(),
        },
    ))
}

/// Makes the first account, which owns the install. Everyone else needs an invitation.
pub async fn store(auth: Auth<User>, Valid(form): Valid<NewAccount>) -> laravel::Result<Redirect> {
    // Checked inside the transaction, so two people cannot both claim an empty install.
    let user = db::transaction(async |_tx| {
        if User::query().exists().await? {
            return Ok(None);
        }

        let user = create!(User {
            name: &form.name,
            email: &form.email,
            role: Role::Owner,
            password: &form.password,
        })
        .await?;

        Ok(Some(user))
    })
    .await?;

    let Some(user) = user else {
        invalid!(email => "Sign-ups are closed. Ask an admin for an invitation.");
    };
    auth.login(&user).await?;

    Ok(redirect!(super::home))
}
