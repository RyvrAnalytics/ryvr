//! Browser sessions: kept on the server, ended with the password they were opened with.

use std::time::Duration;

use laravel::auth::Auth;
use laravel::config::session::{Driver, Session as SessionConfig};
use laravel::config::{self, Env};
use laravel::hash::PasswordHash;
use laravel::http::{HeaderValue, Next, header, middleware};
use laravel::lottery::Lottery;
use laravel::prelude::*;
use laravel::session::{Identity, SessionStore, Write};
use laravel::{crypt, db};
use serde_json::{Map, Value};

use super::{User, device, digest, now, password};
use crate::platform::lang::t;

pub(super) const DRIVER: &str = "ryvr";
const COOKIE: &str = "ryvr_session";
const IDLE: i64 = 12 * 3600;
const REMEMBERED: i64 = 60 * 24 * 3600;
const GUEST: i64 = 3600;
const MAX_BYTES: usize = 32 << 10;

/// What a session needs to work. The rest is messages.
const NEEDED: [&str; 8] = [
    "_auth",
    "proof",
    "remember",
    "confirmed",
    "challenge",
    "invitation",
    "passkey_registration",
    "passkey_challenge",
];

/// Sessions are always kept on the server, so that ending one ends it.
#[config::section]
fn session(env: &Env) -> SessionConfig {
    SessionConfig {
        driver: Driver::Custom(DRIVER.into()),
        lifetime: 60.days().into(),
        expire_on_close: true,
        lottery: Lottery::odds(0, 1),
        cookie: COOKIE.into(),
        encrypt: false,
        ..SessionConfig::from_env(env)
    }
}

/// A browser is only stored once it holds something, and only a digest of its token is kept.
pub(super) struct Logins;

impl SessionStore for Logins {
    async fn read(&self, id: &str, _lifetime: Duration) -> laravel::Result<Option<String>> {
        let (id, now) = (digest(id), now());
        let sealed: Option<String> = db::query!("SELECT data FROM logins WHERE id = {id} AND expires_at > {now}")
            .scalar()
            .await?;
        // A session sealed with another key is as good as none.
        Ok(sealed.and_then(|data| crypt::decrypt_string(&data).ok()))
    }

    async fn write(
        &self,
        id: &str,
        payload: String,
        _lifetime: Duration,
        identity: &Identity,
        write: Write,
    ) -> laravel::Result<()> {
        let user = identity.user_id().and_then(Value::as_i64);
        let mut values: Map<String, Value> = serde_json::from_str(&payload)?;
        tidy(&mut values);
        let lifetime = match user {
            Some(_) if values.get("remember") == Some(&Value::Bool(true)) => REMEMBERED,
            Some(_) => IDLE,
            None => GUEST,
        };
        let login = Login {
            id: digest(id),
            user,
            lifetime,
            empty: values.is_empty(),
            proof: values.get("proof").and_then(Value::as_str).unwrap_or_default().into(),
            data: serde_json::to_string(&values)?,
        };
        match write {
            Write::New => login.create().await,
            Write::Existing => login.update().await,
        }
    }

    async fn destroy(&self, id: &str) -> laravel::Result<()> {
        let id = digest(id);
        db::query!("DELETE FROM logins WHERE id = {id}").delete().await?;
        Ok(())
    }
}

struct Login {
    id: String,
    user: Option<i64>,
    lifetime: i64,
    empty: bool,
    proof: String,
    data: String,
}

impl Login {
    /// Refuses a sign-in whose password changed while it was running.
    async fn create(self) -> laravel::Result<()> {
        if self.user.is_none() && self.empty {
            return Ok(());
        }
        let (data, expires) = (crypt::encrypt_string(&self.data)?, now() + self.lifetime);
        db::transaction(async |tx| {
            if let Some(user) = self.user {
                let hash: Option<String> = db::query!(tx, "SELECT password FROM users WHERE id = {user}")
                    .scalar()
                    .await?;
                if hash.is_none_or(|hash| password::fingerprint(&PasswordHash::from(hash)) != self.proof) {
                    return Err(laravel::abort_with(401, t("Your password changed. Sign in again.")));
                }
            }
            db::query!(
                tx,
                "INSERT INTO logins (id, user_id, data, expires_at) VALUES ({self.id}, {self.user}, {data}, {expires})
                ON CONFLICT (id) DO UPDATE SET user_id = excluded.user_id, data = excluded.data, expires_at = excluded.expires_at"
            )
            .insert()
            .await?;
            Ok(())
        })
        .await
    }

    /// Never brings back a session that was ended while the request was running.
    async fn update(self) -> laravel::Result<()> {
        let now = now();
        let stored: Option<(String, i64)> = db::query!("SELECT data, expires_at FROM logins WHERE id = {self.id}")
            .select_one_as()
            .await?;
        let Some((stored, expires)) = stored else {
            return self.ended();
        };
        if self.user.is_none() && self.empty {
            db::query!("DELETE FROM logins WHERE id = {self.id}").delete().await?;
            return Ok(());
        }
        // Keeps an active session alive without writing on every request.
        let fresh = expires - now >= self.lifetime * 3 / 4;
        if fresh && crypt::decrypt_string(&stored).is_ok_and(|stored| stored == self.data) {
            return Ok(());
        }
        let (data, expires) = (crypt::encrypt_string(&self.data)?, now + self.lifetime);
        let changed = db::query!("UPDATE logins SET data = {data}, expires_at = {expires} WHERE id = {self.id}")
            .update()
            .await?;
        if changed == 0 { self.ended() } else { Ok(()) }
    }

    fn ended(&self) -> laravel::Result<()> {
        match self.user {
            Some(_) => Err(laravel::abort_with(401, t("You were signed out."))),
            None => Ok(()),
        }
    }
}

/// Leaves out what every request adds, so that looking at a page stores nothing. Messages are worth
/// less than a bounded table.
fn tidy(values: &mut Map<String, Value>) {
    for key in ["_token", "_previous", "_old_input", "url"] {
        values.remove(key);
    }
    let flash = values.get("_flash").and_then(Value::as_object);
    if flash.is_some_and(|keys| keys.values().all(|v| v.as_array().is_none_or(Vec::is_empty))) {
        values.remove("_flash");
    }
    // A visitor chooses which form the messages are for.
    if let Some(Value::Object(forms)) = values.get_mut("errors") {
        forms.retain(|name, _| name.len() <= 64 && name.bytes().all(|c| c.is_ascii_alphabetic()));
    }
    let bytes = serde_json::to_vec(values).map_or(usize::MAX, |json| json.len());
    if bytes > MAX_BYTES {
        values.retain(|key, _| NEEDED.contains(&key.as_str()));
    }
}

/// The cookie ends with the browser unless its user asked to be remembered.
#[middleware]
pub async fn remember_cookie(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let session = response.extensions().get::<Session>();
    if session.is_some_and(|session| session.get("remember") == Some(true)) {
        for value in response
            .headers_mut()
            .iter_mut()
            .filter(|(name, _)| *name == header::SET_COOKIE)
        {
            let cookie = value.1.to_str().unwrap_or_default();
            if cookie.starts_with(COOKIE)
                && let Ok(lasting) = HeaderValue::from_str(&format!("{cookie}; Max-Age={REMEMBERED}"))
            {
                *value.1 = lasting;
            }
        }
    }
    response
}

pub(super) fn confirm(session: &Session) {
    session.put("confirmed", now());
}

/// Opens a new session, so what was there before signing in is worthless.
pub async fn sign_in(auth: &Auth<User>, session: &Session, user: &User, remember: bool) -> laravel::Result<Response> {
    let to = Redirect::intended(super::home, ()).status(303);
    open(auth, session, user, remember).await?;
    Ok(to.with_cookie(device::remember(user)).into_response())
}

pub(super) async fn open(auth: &Auth<User>, session: &Session, user: &User, remember: bool) -> laravel::Result<()> {
    session.flush();
    auth.login(user).await?;
    session.put("proof", password::fingerprint(&user.password));
    session.put("remember", remember);
    confirm(session);
    Ok(())
}

/// Keeps this browser signed in after its user's password changed.
pub(super) async fn renew(auth: &Auth<User>, session: &Session, user: &User) -> laravel::Result<()> {
    auth.login(user).await?;
    session.put("proof", password::fingerprint(&user.password));
    Ok(())
}

pub(super) async fn purge() -> laravel::Result<()> {
    let now = now();
    db::query!("DELETE FROM logins WHERE expires_at <= {now}")
        .delete()
        .await?;
    db::query!("DELETE FROM invitations WHERE expires_at <= {now}")
        .delete()
        .await?;
    db::query!("DELETE FROM password_resets WHERE expires_at <= {now}")
        .delete()
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tidied(value: Value) -> Value {
        let Value::Object(mut values) = value else {
            return Value::Null;
        };
        tidy(&mut values);
        Value::Object(values)
    }

    #[test]
    fn looking_at_a_page_leaves_nothing() {
        let visit = json!({"_token": "t", "_previous": {"url": "/login"}, "_flash": {"old": [], "new": []}, "url": {"intended": "/x"}});
        assert_eq!(tidied(visit), json!({}));
        let message = json!({"_flash": {"old": ["errors"], "new": []}, "errors": {"default": {}}});
        assert_eq!(tidied(message.clone()), message);
    }

    #[test]
    fn messages_are_bounded() {
        let long = "x".repeat(2 * MAX_BYTES);
        assert_eq!(
            tidied(json!({"challenge": {"user": 1}, "errors": {"default": {"name": [long]}}})),
            json!({"challenge": {"user": 1}})
        );
        let names = json!({"errors": {"updatePassword": 1, "a b": 1, "x".repeat(65): 1, "a1": 1}});
        assert_eq!(tidied(names), json!({"errors": {"updatePassword": 1}}));
    }
}
