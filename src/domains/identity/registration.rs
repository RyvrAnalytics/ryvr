use laravel::auth::Auth;
use laravel::db;
use laravel::hash::PasswordHash;
use laravel::inertia::{self, Page, props};
use laravel::model::create;
use laravel::prelude::*;
use laravel::validation::invalid;

use super::form::Form;
use super::invitations::{self, Invitation};
use super::limits::Limiter;
use super::{Role, User, password, session};
use crate::platform::lang::t;

/// The invitation the visitor opened before creating an account.
async fn pending(session: &Session) -> laravel::Result<Option<Invitation>> {
    match session.get::<String>("invitation") {
        Some(token) => invitations::find(&token).await,
        None => Ok(None),
    }
}

pub async fn create(session: Session) -> laravel::Result<Page> {
    let open = !User::query().exists().await?;
    let invited = pending(&session).await?;

    Ok(inertia::render(
        "auth/Register",
        props! {
            "passwordRules" => password::RULES,
            "registrationOpen" => open || invited.is_some(),
            "invitedEmail" => invited.map(|invitation| invitation.email),
        },
    ))
}

/// Makes the first account, which owns the install. Everyone else needs an invitation.
pub async fn store(auth: Auth<User>, limits: Inject<Limiter>, request: Request) -> laravel::Result<Response> {
    limits.check(&request, "register", 20)?;
    let mut form = Form::read(&request)?;
    let (name, email, chosen) = (form.required("name", 100), form.email(), form.new_password());
    form.finish()?;

    let session = request.session()?;
    let invited = pending(session).await?;
    let added = match invited {
        Some(invitation) => {
            if invitation.email != email {
                invalid!(email => t("Use the address the invitation was sent to."));
            }
            let Some(added) = invitations::accept(&invitation, &name, chosen).await? else {
                invalid!(email => t("This invitation is no longer valid."));
            };
            added
        }
        None => {
            // Checked again when the account is added; this only avoids hashing for nothing.
            if User::query().exists().await? {
                invalid!(email => t("Sign-ups are closed. Ask an admin for an invitation."));
            }
            let Some(added) = add_first_owner(&name, &email, chosen).await? else {
                invalid!(email => t("Sign-ups are closed. Ask an admin for an invitation."));
            };
            added
        }
    };
    let Some(user) = added else {
        invalid!(email => t("This address already has an account. Sign in instead."));
    };
    session::sign_in(&auth, session, &user, false).await
}

/// Only succeeds on an empty install, so two people cannot both claim it.
async fn add_first_owner(name: &str, email: &str, chosen: String) -> laravel::Result<Option<Option<User>>> {
    let hash = password::make(chosen).await?;
    db::transaction(async |_tx| {
        if User::query().exists().await? {
            return Ok(None);
        }
        Ok(Some(add(name, email, Role::Owner, hash).await?))
    })
    .await
}

/// Adds an account, or nothing when the address already has one.
pub(super) async fn add(name: &str, email: &str, role: Role, password: PasswordHash) -> laravel::Result<Option<User>> {
    match create!(User {
        name,
        email,
        role,
        password
    })
    .await
    {
        Ok(user) => Ok(Some(user)),
        Err(error) if db::is_unique_violation(&error) => Ok(None),
        Err(error) => Err(error),
    }
}
