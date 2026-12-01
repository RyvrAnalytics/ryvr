use laravel::cookie::Cookie;
use laravel::prelude::*;

use super::{User, digest, password};

const COOKIE: &str = "ryvr_device";

fn mark(user: &User) -> String {
    format!("device|{}|{}|", user.id, password::fingerprint(&user.password))
}

/// Marks a browser that proved who it is. Its sign-ins have a limit of their own, so strangers who
/// guess at the account cannot lock its owner out. The mark ends with the password.
pub(super) fn remember(user: &User) -> Cookie {
    // Cookies are sealed on their way out.
    Cookie::new(COOKIE, mark(user) + &laravel::str::random(16))
        .path("/login")
        .max_age(365.days())
}

/// The mark's id, when this browser has one for the account.
pub(super) fn recognise(request: &Request, user: Option<&User>) -> Option<String> {
    let value = request.cookie(COOKIE)?;
    (value.len() <= 500 && value.starts_with(&mark(user?))).then(|| digest(&value))
}
