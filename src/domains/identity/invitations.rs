use chrono::{DateTime, SecondsFormat};
use laravel::auth::Auth;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::validation::invalid;
use laravel::{abort_with, db};
use serde_json::json;

use super::form::Form;
use super::limits::Limiter;
use super::members::{may_manage, read_role};
use super::{Role, User, changed, digest, has_role, mail, now, password, registration};
use crate::domains::installation;
use crate::platform::lang::{t, tr};
use crate::shell::{once, toast};

const LIFETIME: i64 = 7 * 24 * 3600;

#[derive(Clone, db::FromRow)]
pub struct Invitation {
    pub id: i64,
    pub email: String,
    pub role: Role,
    pub inviter: String,
    pub expires_at: i64,
}

/// Invitations that their inviter could make now.
pub async fn pending() -> laravel::Result<Vec<Invitation>> {
    let now = now();
    db::query!(
        "SELECT i.id, i.email, i.role, i.inviter, i.expires_at FROM invitations i
        JOIN users u ON u.id = i.inviter_id AND (u.role = 'owner' OR u.role = 'admin' AND i.role != 'owner')
        WHERE i.expires_at > {now} ORDER BY i.id"
    )
    .select_as()
    .await
}

pub async fn find(token: &str) -> laravel::Result<Option<Invitation>> {
    let (hash, now) = (digest(token), now());
    db::query!(
        "SELECT i.id, i.email, i.role, i.inviter, i.expires_at FROM invitations i
        JOIN users u ON u.id = i.inviter_id AND (u.role = 'owner' OR u.role = 'admin' AND i.role != 'owner')
        WHERE i.token_hash = {hash} AND i.expires_at > {now}"
    )
    .select_one_as()
    .await
}

/// Replaces an earlier invitation to the same address and returns the new token. The inviter must
/// still have the role the decision was based on.
pub async fn invite(email: &str, role: Role, by: &User) -> laravel::Result<String> {
    let token = laravel::str::random(40);
    let (hash, now) = (digest(&token), now());
    let expires = now + LIFETIME;
    db::transaction(async |tx| {
        if !has_role(by).await? {
            return Err(changed());
        }
        // Replacing an invitation is revoking it, so it takes the same right.
        let earlier: Vec<Role> = db::query!(
            tx,
            "SELECT role FROM invitations WHERE email = {email} AND expires_at > {now}"
        )
        .select_as()
        .await?;
        if earlier.into_iter().any(|earlier| !may_manage(by.role, earlier)) {
            return Err(changed());
        }
        db::query!(tx, "DELETE FROM invitations WHERE email = {email}")
            .delete()
            .await?;
        db::query!(
            tx,
            "INSERT INTO invitations (email, role, token_hash, inviter, inviter_id, expires_at)
            VALUES ({email}, {role}, {hash}, {by.name}, {by.id}, {expires})"
        )
        .insert()
        .await?;
        Ok(())
    })
    .await?;
    Ok(token)
}

/// Uses up an invitation and adds the account: nothing when the invitation was used, revoked, or
/// its inviter lost the right to make it, and no user when the address already has an account.
pub async fn accept(invitation: &Invitation, name: &str, chosen: String) -> laravel::Result<Option<Option<User>>> {
    let hash = password::make(chosen).await?;
    let Invitation { id, email, role, .. } = invitation.clone();
    let outcome = db::transaction(async |tx| {
        let now = now();
        let used = db::query!(
            tx,
            "DELETE FROM invitations WHERE id = {id} AND role = {role} AND email = {email} AND expires_at > {now}
            AND EXISTS (SELECT 1 FROM users u WHERE u.id = inviter_id
                AND (u.role = 'owner' OR u.role = 'admin' AND invitations.role != 'owner'))"
        )
        .delete()
        .await?;
        if used == 0 {
            return Ok(None);
        }
        match registration::add(name, &email, role, hash).await? {
            Some(user) => Ok(Some(user)),
            None => Err(Taken.into()),
        }
    })
    .await;
    match outcome {
        Ok(user) => Ok(user.map(Some)),
        Err(error) if error.is::<Taken>() => Ok(Some(None)),
        Err(error) => Err(error),
    }
}

/// Keeps the invitation when its address turns out to have an account.
#[derive(Debug, thiserror::Error)]
#[error("the address already has an account")]
struct Taken;

/// Revokes an invitation while nothing the decision rested on has changed.
pub async fn revoke(by: &User, invitation: &Invitation) -> laravel::Result<()> {
    db::transaction(async |tx| {
        if !has_role(by).await? {
            return Err(changed());
        }
        let removed = db::query!(
            tx,
            "DELETE FROM invitations WHERE id = {invitation.id} AND role = {invitation.role}"
        )
        .delete()
        .await?;
        laravel::abort_if(removed == 0, 404)
    })
    .await
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    limits: Inject<Limiter>,
    request: Request,
) -> laravel::Result<Redirect> {
    let mut form = Form::read(&request)?;
    let (email, role) = (form.email(), read_role(&mut form, &user));
    form.finish()?;
    let Some(role) = role else { return Err(changed()) };
    if !limits.allow(&format!("invite|{}", user.id), 20) {
        invalid!(email => t("Too many invitations. Try again in a minute."));
    }
    if User::by_email(&email).await?.is_some() {
        invalid!(email => t("This person is already a member."));
    }
    let token = invite(&email, role, &user).await?;
    once(
        request.session()?,
        "invitationLink",
        format!("{}/invitations/{token}", request.origin()),
    );
    if !mail::enabled() {
        toast(&t("Invitation created. Send the link to them."))?;
        return Ok(Redirect::back().status(303));
    }
    let name = install().await?;
    let body = format!(
        "{}\n\n{}\n{}/invitations/{token}\n\n{}\n",
        tr(
            ":inviter invited you to :workspace on RYVR.",
            &[("inviter", &user.name), ("workspace", &name)]
        ),
        t("Accept the invitation:"),
        mail::base_url(),
        t("The link works for seven days."),
    );
    let subject = tr("You are invited to :workspace", &[("workspace", &name)]);
    match mail::send(&email, &subject, body).await {
        Ok(()) => toast(&t("Invitation sent."))?,
        Err(error) => {
            laravel::report(error);
            super::toast_error(&t("The email could not be sent. Send the link yourself."))?;
        }
    }
    Ok(Redirect::back().status(303))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    let id: i64 = request.route("id").and_then(|id| id.parse().ok()).or_abort(404)?;
    let invitation = pending().await?.into_iter().find(|i| i.id == id).or_abort(404)?;
    if !may_manage(user.role, invitation.role) {
        return Err(changed());
    }
    revoke(&user, &invitation).await?;
    toast(&t("Invitation revoked."))?;
    Ok(Redirect::back().status(303))
}

pub async fn show(auth: Auth<User>, request: Request) -> laravel::Result<Page> {
    let token = request.route("token").unwrap_or_default();
    let Some(invitation) = find(token).await? else {
        return Err(abort_with(404, t("This invitation has expired or was already used.")));
    };
    let user = auth.user().await?;
    if user.is_none() {
        request.session()?.put("invitation", token);
    }
    Ok(inertia::render(
        "invitations/Show",
        props! {
            workspace => install().await?, email => invitation.email, role => invitation.role.name(),
            inviter => invitation.inviter, signedInAs => user.map(|user| user.email),
        },
    ))
}

async fn install() -> laravel::Result<String> {
    let name = installation::settings().await?.name;
    Ok(if name.is_empty() { "RYVR".into() } else { name })
}

pub(super) fn shown(invitations: &[Invitation], viewer: &User) -> Vec<serde_json::Value> {
    invitations
        .iter()
        .map(|i| {
            json!({
                "id": i.id.to_string(), "email": i.email, "role": i.role, "revocable": may_manage(viewer.role, i.role),
                "expires_at": DateTime::from_timestamp(i.expires_at, 0).map(|at| at.to_rfc3339_opts(SecondsFormat::Secs, true)),
            })
        })
        .collect()
}
