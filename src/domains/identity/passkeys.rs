//! Passkeys: registering, removing, signing in and confirming the password with one.

use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use laravel::auth::Auth;
use laravel::prelude::*;
use laravel::validation::invalid;
use laravel::{OrAbort, db};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;
use webauthn_rs::prelude::{
    DiscoverableAuthentication, Passkey, PasskeyRegistration, PublicKeyCredential, RegisterPublicKeyCredential, Url,
    Webauthn, WebauthnBuilder,
};

use super::limits::Limiter;
use super::{User, access, device, now, session};
use crate::platform::lang::{t, tr, translatable};
use crate::shell::toast;

const REGISTRATION: &str = "passkey_registration";
const CHALLENGE: &str = "passkey_challenge";
/// How long the browser has to answer, as the options tell it.
const ANSWER_WITHIN: i64 = 300;
const MAX_BODY: usize = 64 << 10;

/// A stored passkey, as the security page lists it.
pub struct Listed {
    pub id: i64,
    pub name: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

pub async fn list(user: i64) -> laravel::Result<Vec<Listed>> {
    let rows: Vec<(i64, String, i64, Option<i64>)> =
        db::query!("SELECT id, name, created_at, last_used_at FROM passkeys WHERE user_id = {user} ORDER BY id DESC")
            .select_as()
            .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, created_at, last_used_at)| Listed {
            id,
            name,
            created_at,
            last_used_at,
        })
        .collect())
}

/// What the security page shows of each passkey.
pub async fn props(user: i64) -> laravel::Result<Vec<Value>> {
    let now = now();
    Ok(list(user)
        .await?
        .into_iter()
        .map(|key| {
            json!({
                "id": key.id, "name": key.name, "authenticator": null,
                "created_at_diff": ago(now - key.created_at),
                "last_used_at_diff": key.last_used_at.map(|at| ago(now - at)),
            })
        })
        .collect())
}

fn ago(seconds: i64) -> String {
    for (size, one, several) in [
        (
            365 * 86400,
            translatable("1 year ago"),
            translatable(":count years ago"),
        ),
        (
            30 * 86400,
            translatable("1 month ago"),
            translatable(":count months ago"),
        ),
        (86400, translatable("1 day ago"), translatable(":count days ago")),
        (3600, translatable("1 hour ago"), translatable(":count hours ago")),
        (60, translatable("1 minute ago"), translatable(":count minutes ago")),
    ] {
        match seconds / size {
            1 => return t(one),
            n if n > 1 => return tr(several, &[("count", &n.to_string())]),
            _ => {}
        }
    }
    t("just now")
}

/// This install as a relying party: its address decides which passkeys work here. An address such
/// as an IP cannot have passkeys.
pub fn relying_party() -> Option<Webauthn> {
    let origin = Url::parse(&laravel::config().app.url).ok()?;
    let id = origin.domain()?.to_owned();
    WebauthnBuilder::new(&id, &origin).ok()?.rp_name("RYVR").build().ok()
}

fn party() -> laravel::Result<Webauthn> {
    relying_party().or_abort(404)
}

/// What an authenticator stores to name the account. It reveals no more than the account's number.
fn handle(user: i64) -> Uuid {
    Uuid::new_v5(&Uuid::NAMESPACE_OID, format!("ryvr user {user}").as_bytes())
}

fn credential_id(passkey: &Passkey) -> String {
    URL_SAFE_NO_PAD.encode(passkey.cred_id())
}

/// A ceremony's state, kept in the session for one answer.
#[derive(Serialize, Deserialize)]
struct Ceremony<T> {
    state: T,
    until: i64,
}

fn keep<T: Serialize>(session: &Session, key: &str, state: T) {
    session.put(
        key,
        Ceremony {
            state,
            until: now() + ANSWER_WITHIN,
        },
    );
}

/// The state, once: a challenge cannot be answered twice.
fn take<T: DeserializeOwned>(session: &Session, key: &str) -> laravel::Result<T> {
    match session.pull::<Ceremony<T>>(key) {
        Some(ceremony) if now() <= ceremony.until => Ok(ceremony.state),
        _ => Err(laravel::abort_with(422, t("The passkey request expired. Try again."))),
    }
}

/// The name a person gave, and what the browser answered.
fn read<T: DeserializeOwned>(request: &Request) -> laravel::Result<(String, T)> {
    let unreadable = || laravel::abort_with(400, t("The request could not be read."));
    let mut fields: BTreeMap<String, Value> = request.parse().map_err(|_| unreadable())?;
    let credential = fields
        .remove("credential")
        .filter(Value::is_object)
        .ok_or_else(unreadable)?;
    if serde_json::to_vec(&credential).map_or(true, |raw| raw.len() > MAX_BODY) {
        return Err(unreadable());
    }
    let name = match fields.remove("name") {
        Some(Value::String(name)) => name,
        _ => String::new(),
    };
    let credential = serde_json::from_value(credential).map_err(|_| unverified())?;
    Ok((name, credential))
}

fn unverified() -> laravel::Error {
    laravel::abort_with(422, t("The passkey could not be verified."))
}

async fn stored(user: i64) -> laravel::Result<Vec<Passkey>> {
    let rows: Vec<(i64, String)> = db::query!("SELECT id, credential FROM passkeys WHERE user_id = {user}")
        .select_as()
        .await?;
    rows.iter().map(|(_, raw)| Ok(serde_json::from_str(raw)?)).collect()
}

pub async fn options(Authenticated(user): Authenticated<User>, session: Session) -> laravel::Result<Json<Value>> {
    let party = party()?;
    let exclude = stored(user.id).await?.iter().map(|key| key.cred_id().clone()).collect();
    let (creation, state) = party
        .start_passkey_registration(handle(user.id), &user.email, &user.name, Some(exclude))
        .map_err(|_| laravel::Error::msg("A passkey registration could not be started"))?;
    let mut options = serde_json::to_value(creation.public_key)?;
    // Discoverable, so that signing in needs no address first.
    options["authenticatorSelection"]["residentKey"] = json!("required");
    options["authenticatorSelection"]["requireResidentKey"] = json!(true);
    keep::<PasskeyRegistration>(&session, REGISTRATION, state);
    Ok(Json(json!({ "options": options })))
}

pub async fn store(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Json<Value>> {
    let (name, credential) = read::<RegisterPublicKeyCredential>(&request)?;
    let session = request.session()?;
    let state: PasskeyRegistration = take(session, REGISTRATION)?;
    let passkey = party()?
        .finish_passkey_registration(&credential, &state)
        .map_err(|_| unverified())?;
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        invalid!(name => t("Give the passkey a name of at most 100 characters."));
    }
    let (id, raw, created) = (credential_id(&passkey), serde_json::to_string(&passkey)?, now());
    let added = db::query!(
        "INSERT INTO passkeys (user_id, name, credential_id, credential, created_at)
        VALUES ({user.id}, {name}, {id}, {raw}, {created})"
    )
    .insert()
    .await;
    match added {
        Err(error) if db::is_unique_violation(&error) => {
            invalid!(name => t("This passkey is already registered."));
        }
        added => added?,
    };
    toast(&t("Passkey added."))?;
    Ok(Json(json!({"ok": true})))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    let id = request
        .route("id")
        .and_then(|id| id.parse::<i64>().ok())
        .or_abort(404)?;
    let removed = db::query!("DELETE FROM passkeys WHERE id = {id} AND user_id = {user.id}")
        .delete()
        .await?;
    laravel::abort_if(removed == 0, 404)?;
    toast(&t("Passkey removed."))?;
    Ok(Redirect::back().status(303))
}

/// A challenge that any of this install's passkeys can answer.
pub async fn challenge(limits: Inject<Limiter>, request: Request) -> laravel::Result<Json<Value>> {
    limits.check(&request, "passkey options", 30)?;
    let (request_options, state) = party()?
        .start_discoverable_authentication()
        .map_err(|_| laravel::Error::msg("A passkey sign-in could not be started"))?;
    keep::<DiscoverableAuthentication>(request.session()?, CHALLENGE, state);
    Ok(Json(json!({"options": request_options.public_key})))
}

/// The account whose passkey answered the challenge. A counter that went backwards means the key
/// may have been copied, so it is refused.
async fn verify(limits: &Limiter, request: &Request) -> laravel::Result<User> {
    if !limits.allow(&format!("passkey|{}", super::network(request.ip())), 10) {
        return Err(laravel::abort_with(429, t("Too many attempts. Try again in a minute.")));
    }
    let (_, credential) = read::<PublicKeyCredential>(request)?;
    let state: DiscoverableAuthentication = take(request.session()?, CHALLENGE)?;
    let party = party()?;
    let (handle_given, id) = party
        .identify_discoverable_authentication(&credential)
        .map_err(|_| unverified())?;
    let id = URL_SAFE_NO_PAD.encode(id);
    let row: Option<(i64, i64, String)> =
        db::query!("SELECT id, user_id, credential FROM passkeys WHERE credential_id = {id}")
            .select_one_as()
            .await?;
    let Some((key, user, raw)) = row.filter(|(_, user, _)| handle(*user) == handle_given) else {
        return Err(unverified());
    };
    let mut passkey: Passkey = serde_json::from_str(&raw)?;
    let result = party
        .finish_discoverable_authentication_v2(&credential, state, &passkey)
        .map_err(|_| unverified())?;
    passkey.update_credential(&result);
    let (updated, used) = (serde_json::to_string(&passkey)?, now());
    // Only over what was read, so two answers at once cannot both pass with one counter.
    let changed = db::query!(
        "UPDATE passkeys SET credential = {updated}, last_used_at = {used} WHERE id = {key} AND credential = {raw}"
    )
    .update()
    .await?;
    laravel::abort_if(changed == 0, 422)?;
    User::find(user).await?.ok_or_else(unverified)
}

/// A passkey proves both possession and the person, so it needs no second factor.
pub async fn sign_in(auth: Auth<User>, limits: Inject<Limiter>, request: Request) -> laravel::Result<Response> {
    let user = verify(&limits, &request).await?;
    let session = request.session()?;
    let to = access::intended_path(session, "/sites");
    session::open(&auth, session, &user, false).await?;
    Ok(Json(json!({"redirect": to}))
        .into_response()
        .with_cookie(device::remember(&user)))
}

pub async fn confirm(
    Authenticated(user): Authenticated<User>,
    limits: Inject<Limiter>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    let found = verify(&limits, &request).await?;
    if found.id != user.id {
        return Err(unverified());
    }
    let session = request.session()?;
    session::confirm(session);
    Ok(Json(
        json!({"redirect": access::intended_path(session, "/settings/security")}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_people_say_them() {
        assert_eq!(ago(30), "just now");
        assert_eq!(ago(60), "1 minute ago");
        assert_eq!(ago(7200), "2 hours ago");
        assert_eq!(ago(40 * 86400), "1 month ago");
        assert_eq!(ago(800 * 86400), "2 years ago");
    }

    #[test]
    fn handles_are_stable_and_differ() {
        assert_eq!(handle(1), handle(1));
        assert_ne!(handle(1), handle(2));
    }
}
