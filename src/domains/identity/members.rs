use laravel::db;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::validation::invalid;
use serde_json::{Value, json};

use super::form::Form;
use super::{Role, User, changed, has_role, invitations, toast_error};
use crate::domains::gate::Capability::{ManageMembers, ManageOwners};
use crate::platform::lang::{t, tr};
use crate::shell::toast;

/// Keeps admins from changing owners.
pub fn may_manage(actor: Role, role: Role) -> bool {
    actor.can(ManageMembers) && (role != Role::Owner || actor.can(ManageOwners))
}

/// The submitted role, when the reader may hand it out.
pub(super) fn read_role(form: &mut Form, actor: &User) -> Option<Role> {
    let allowed: Vec<_> = Role::ALL
        .into_iter()
        .filter(|&role| may_manage(actor.role, role))
        .collect();
    let names: Vec<_> = allowed.iter().map(|role| role.name()).collect();
    let chosen = form.one_of("role", &names);
    allowed.into_iter().find(|role| role.name() == chosen)
}

#[derive(db::FromRow)]
struct Member {
    id: i64,
    name: String,
    email: String,
    role: Role,
    totp_confirmed: bool,
}

pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let members: Vec<Member> =
        db::query!("SELECT id, name, email, role, totp_confirmed FROM users ORDER BY name COLLATE NOCASE, id")
            .select_as()
            .await?;
    let can_manage = user.role.can(ManageMembers);
    let members: Vec<Value> = members
        .into_iter()
        .map(|m| {
            json!({
                "id": m.id, "name": m.name, "email": m.email, "role": m.role, "role_label": m.role.label(),
                "two_factor": (can_manage || m.id == user.id).then_some(m.totp_confirmed), "is_you": m.id == user.id,
                "manageable": m.id != user.id && may_manage(user.role, m.role),
            })
        })
        .collect();
    let pending = if can_manage {
        invitations::pending().await?
    } else {
        Vec::new()
    };
    let roles: Vec<Value> = Role::ALL
        .into_iter()
        .filter(|&role| may_manage(user.role, role))
        .map(|role| json!({"value": role, "label": role.label()}))
        .collect();
    Ok(inertia::render(
        "workspace/Members",
        props! { members, invitations => invitations::shown(&pending, &user), roles, canManage => can_manage },
    ))
}

async fn member(request: &Request) -> laravel::Result<User> {
    let id: i64 = request.route("id").and_then(|id| id.parse().ok()).or_abort(404)?;
    User::find(id).await?.or_abort(404)
}

pub async fn update(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    let target = member(&request).await?;
    let mut form = Form::read(&request)?;
    let role = read_role(&mut form, &user);
    form.finish()?;
    let Some(role) = role.filter(|_| may_manage(user.role, target.role)) else {
        return Err(changed());
    };
    if !set_role(&user, &target, role).await? {
        invalid!(role => t("There must be at least one owner."));
    }
    toast(&t("Role updated."))?;
    Ok(Redirect::back().status(303))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    let target = member(&request).await?;
    // Leaving is deleting your own account, which asks for the password.
    if target.id == user.id || !may_manage(user.role, target.role) {
        return Err(changed());
    }
    if remove(&user, &target).await? {
        toast(&tr(":name was removed.", &[("name", &target.name)]))?;
    } else {
        toast_error(&t("There must be at least one owner."))?;
    }
    Ok(Redirect::back().status(303))
}

/// Changes a role only while nothing the decision rested on has changed. Says no for the last owner.
pub async fn set_role(actor: &User, target: &User, role: Role) -> laravel::Result<bool> {
    db::transaction(async |tx| {
        if !has_role(actor).await? || !has_role(target).await? {
            return Err(changed());
        }
        let changed = db::query!(
            tx,
            "UPDATE users SET role = {role} WHERE id = {target.id}
            AND ({role} = 'owner' OR role != 'owner' OR (SELECT count(*) FROM users WHERE role = 'owner') > 1)"
        )
        .update()
        .await?;
        Ok(changed > 0)
    })
    .await
}

/// Removes someone only while nothing the decision rested on has changed. Says no for the last owner.
pub async fn remove(actor: &User, target: &User) -> laravel::Result<bool> {
    db::transaction(async |_tx| {
        if !has_role(actor).await? || !has_role(target).await? {
            return Err(changed());
        }
        delete(target.id).await
    })
    .await
}

/// Deletes an account unless it is the last owner's.
pub async fn delete(id: i64) -> laravel::Result<bool> {
    let removed = db::query!(
        "DELETE FROM users WHERE id = {id}
        AND (role != 'owner' OR (SELECT count(*) FROM users WHERE role = 'owner') > 1)"
    )
    .delete()
    .await?;
    Ok(removed > 0)
}
