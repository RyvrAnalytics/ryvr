//! Keys moved from ryvr-php keep working. It stored them as HMAC-SHA256 with its app key, which
//! the import keeps here, sealed.

use hmac::{Hmac, Mac};
use laravel::{crypt, db};
use sha2::Sha256;

/// The setting that holds the sealed key, until the old keys are all replaced.
pub(crate) const SETTING: &str = "legacy_tokens";

/// How ryvr-php would have stored a token, if this install came from it.
pub(crate) async fn digest(token: &str) -> laravel::Result<Option<String>> {
    let sealed: Option<String> = db::query!("SELECT value FROM settings WHERE name = {SETTING}")
        .scalar()
        .await?;
    // A key sealed with an APP_KEY that is gone cannot help any more; the current form still works.
    let Some(key) = sealed.and_then(|sealed| crypt::decrypt_string(&sealed).ok()) else {
        return Ok(None);
    };
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes())?;
    mac.update(token.as_bytes());
    Ok(Some(hex::encode(mac.finalize().into_bytes())))
}
