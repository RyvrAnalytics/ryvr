//! The second factor: time-based codes (RFC 6238, with the settings every authenticator app
//! supports: SHA-1, six digits, 30 seconds) and recovery codes.

use hmac::{Hmac, KeyInit, Mac};
use laravel::{crypt, db};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use qrcode::{Color, EcLevel, QrCode};
use sha1::Sha1;

use super::{User, now};

const PERIOD: i64 = 30;
const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// How many wrong codes in a row are allowed before each one costs a growing wait.
pub const LOCK_AFTER: i64 = 10;

pub struct TwoFactor {
    pub secret: String,
    pub confirmed: bool,
    pub codes: Vec<String>,
    pub locked_until: i64,
    /// The stored form of the secret, to notice that it changed.
    sealed: String,
}

pub async fn find(user: i64) -> laravel::Result<Option<TwoFactor>> {
    let row: Option<(String, String, bool, i64)> = db::query!(
        "SELECT totp_secret, recovery_codes, totp_confirmed, totp_locked_until FROM users WHERE id = {user}"
    )
    .select_one_as()
    .await?;
    let Some((sealed, codes, confirmed, locked_until)) = row else {
        return Ok(None);
    };
    let codes = unseal(&codes)?;
    Ok(Some(TwoFactor {
        secret: unseal(&sealed)?,
        confirmed,
        codes: if codes.is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(&codes)?
        },
        locked_until,
        sealed,
    }))
}

fn seal(plain: &str) -> laravel::Result<String> {
    if plain.is_empty() {
        return Ok(String::new());
    }
    crypt::encrypt_string(plain)
}

fn unseal(sealed: &str) -> laravel::Result<String> {
    if sealed.is_empty() {
        return Ok(String::new());
    }
    crypt::decrypt_string(sealed)
}

/// Starts setup. Starting again must not disable a working second factor.
pub async fn enable(user: i64) -> laravel::Result<()> {
    let (secret, codes) = (seal(&new_secret())?, seal(&serde_json::to_string(&new_codes())?)?);
    db::query!(
        "UPDATE users SET totp_secret = {secret}, recovery_codes = {codes} WHERE id = {user} AND totp_confirmed = 0"
    )
    .update()
    .await?;
    Ok(())
}

/// Turns the second factor on, for the secret that the code was for.
pub async fn confirm(user: i64, two: &TwoFactor) -> laravel::Result<bool> {
    let changed = db::query!(
        "UPDATE users SET totp_confirmed = 1 WHERE id = {user} AND totp_secret = {two.sealed} AND totp_secret != ''"
    )
    .update()
    .await?;
    Ok(changed > 0)
}

pub async fn disable(user: i64) -> laravel::Result<()> {
    db::query!("UPDATE users SET totp_secret = '', totp_confirmed = 0, recovery_codes = '' WHERE id = {user}")
        .update()
        .await?;
    Ok(())
}

/// Says whether the second factor is on, without which there are no codes to replace.
pub async fn replace_codes(user: i64) -> laravel::Result<bool> {
    let codes = seal(&serde_json::to_string(&new_codes())?)?;
    let changed = db::query!("UPDATE users SET recovery_codes = {codes} WHERE id = {user} AND totp_confirmed = 1")
        .update()
        .await?;
    Ok(changed > 0)
}

/// Accepts the current code and its neighbours, each only once.
pub async fn check_code(user: i64, two: &TwoFactor, code: &str) -> laravel::Result<bool> {
    let code = code.trim().replace(' ', "");
    if two.secret.is_empty() || code.len() != 6 {
        return Ok(false);
    }
    for step in [0, -1, 1].map(|near| now() / PERIOD + near) {
        if totp(&two.secret, step).is_some_and(|right| same(&right, &code)) {
            let changed = db::query!("UPDATE users SET totp_last = {step} WHERE id = {user} AND totp_last < {step}")
                .update()
                .await?;
            return Ok(changed > 0);
        }
    }
    Ok(false)
}

/// Codes from a setup that was not confirmed do nothing.
pub async fn sign_in_code(user: i64, code: &str) -> laravel::Result<bool> {
    match find(user).await? {
        Some(two) if two.confirmed => check_code(user, &two, code).await,
        _ => Ok(false),
    }
}

/// Accepts an unused recovery code and replaces it with a new one.
pub async fn use_recovery_code(user: i64, code: &str) -> laravel::Result<bool> {
    let sealed: Option<String> =
        db::query!("SELECT recovery_codes FROM users WHERE id = {user} AND totp_confirmed = 1")
            .scalar()
            .await?;
    let Some(sealed) = sealed.filter(|sealed| !sealed.is_empty()) else {
        return Ok(false);
    };
    let mut codes: Vec<String> = serde_json::from_str(&unseal(&sealed)?)?;
    let Some(used) = codes.iter_mut().find(|known| same(known, code.trim())) else {
        return Ok(false);
    };
    *used = new_code();
    let replaced = seal(&serde_json::to_string(&codes)?)?;
    // Only if the list is still the one that was read, so a code works once.
    let changed = db::query!(
        "UPDATE users SET recovery_codes = {replaced} WHERE id = {user} AND recovery_codes = {sealed} AND totp_confirmed = 1"
    )
    .update()
    .await?;
    Ok(changed > 0)
}

/// Counts wrong codes in a row and returns the count. A right one clears it.
pub async fn record(user: i64, right: bool) -> laravel::Result<i64> {
    if right {
        db::query!("UPDATE users SET totp_failures = 0, totp_locked_until = 0 WHERE id = {user}")
            .update()
            .await?;
        return Ok(0);
    }
    // 1, 2, 4 and so on, up to 60 minutes.
    let now = now();
    let failures: Option<i64> = db::query!(
        "UPDATE users SET totp_failures = totp_failures + 1,
        totp_locked_until = CASE WHEN totp_failures + 1 >= {LOCK_AFTER}
            THEN {now} + 60 * min(60, 1 << min(6, totp_failures + 1 - {LOCK_AFTER})) ELSE 0 END
        WHERE id = {user} RETURNING totp_failures"
    )
    .update_returning_as()
    .await?;
    Ok(failures.unwrap_or_default())
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
}

fn new_code() -> String {
    format!("{}-{}", laravel::str::random(10), laravel::str::random(10))
}

fn new_codes() -> Vec<String> {
    (0..8).map(|_| new_code()).collect()
}

/// 160 bits. Each letter of the alphabet is five of them.
fn new_secret() -> String {
    let random: [u8; 32] = rand::random();
    random
        .iter()
        .map(|byte| char::from(ALPHABET[usize::from(byte % 32)]))
        .collect()
}

fn key(secret: &str) -> Option<Vec<u8>> {
    let (mut bytes, mut bits, mut count) = (Vec::new(), 0u32, 0);
    for letter in secret.bytes() {
        let value = ALPHABET.iter().position(|&known| known == letter)?;
        bits = bits << 5 | u32::try_from(value).ok()?;
        count += 5;
        if count >= 8 {
            count -= 8;
            bytes.push(u8::try_from(bits >> count & 0xff).ok()?);
        }
    }
    Some(bytes)
}

/// The code of a secret at a time step.
pub fn totp(secret: &str, step: i64) -> Option<String> {
    let mut mac = Hmac::<Sha1>::new_from_slice(&key(secret)?).ok()?;
    mac.update(&step.to_be_bytes());
    let sum = mac.finalize().into_bytes();
    let at = usize::from(sum.last()? & 0x0f);
    let word: [u8; 4] = sum.get(at..at + 4)?.try_into().ok()?;
    Some(format!("{:06}", (u32::from_be_bytes(word) & 0x7fff_ffff) % 1_000_000))
}

/// The link an authenticator app reads.
pub fn link(user: &User, secret: &str) -> String {
    let label = utf8_percent_encode(&user.email, NON_ALPHANUMERIC);
    format!("otpauth://totp/RYVR:{label}?algorithm=SHA1&digits=6&issuer=RYVR&period={PERIOD}&secret={secret}")
}

/// Draws one path, so the page needs no inline styles.
pub fn qr_svg(text: &str) -> laravel::Result<String> {
    const QUIET: usize = 4;
    let code = QrCode::with_error_correction_level(text, EcLevel::M)
        .map_err(|error| laravel::Error::msg(format!("The QR code could not be drawn: {error}")))?;
    let (width, size) = (code.width(), code.width() + 2 * QUIET);
    let path: String = code
        .to_colors()
        .iter()
        .enumerate()
        .filter(|(_, color)| **color == Color::Dark)
        .map(|(at, _)| format!("M{} {}h1v1h-1z", at % width + QUIET, at / width + QUIET))
        .collect();
    Ok(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" width="192" height="192" shape-rendering="crispEdges"><rect width="{size}" height="{size}" fill="#fff"/><path fill="#2d3748" d="{path}"/></svg>"##
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_follow_the_standard() {
        // RFC 6238 appendix B, truncated to six digits.
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        for (at, code) in [
            (59, "287082"),
            (1111111109, "081804"),
            (1234567890, "005924"),
            (20000000000, "353130"),
        ] {
            assert_eq!(totp(secret, at / PERIOD).as_deref(), Some(code));
        }
        assert_eq!(totp("not base32", 1), None);
        assert_eq!(new_secret().len(), 32);
        assert_eq!(key(&new_secret()).map(|key| key.len()), Some(20));
    }

    #[test]
    fn the_qr_code_is_an_image() -> laravel::Result<()> {
        let svg = qr_svg("otpauth://totp/RYVR:ada?secret=GEZDGNBVGY3TQOJQ")?;
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"));
        Ok(())
    }
}
