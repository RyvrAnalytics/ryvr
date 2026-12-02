//! What a request must prove before it reaches a page.

use laravel::cookie::Cookie;
use laravel::http::{Method, Next, middleware};
use laravel::prelude::*;
use url::Url;

use super::{User, now};
use crate::platform::lang::t;

const INTENDED: &str = "url.intended";
const INTENDED_COOKIE: &str = "ryvr_intended";
const CONFIRMED_FOR: i64 = 3 * 3600;

/// Refuses forms from other sites. Guests have no stored session to keep a token in, so this goes by
/// what the browser says about where the form came from.
#[middleware]
pub async fn same_origin(request: Request, next: Next) -> laravel::Result<Response> {
    let reads = matches!(*request.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !reads && !from_here(&request) {
        return Err(laravel::abort_with(403, t("You do not have access to this.")));
    }
    Ok(next.run(request).await)
}

fn from_here(request: &Request) -> bool {
    let origin = request.header("origin").filter(|origin| !origin.is_empty());
    let ours = laravel::config().app.url.trim_end_matches('/').to_owned();
    match request.header("sec-fetch-site").filter(|site| !site.is_empty()) {
        Some("same-origin" | "none") => return true,
        Some(_) => return origin == Some(ours.as_str()),
        None => {}
    }
    // Without either header, it was not a browser.
    let Some(origin) = origin else { return true };
    let host = |origin: &str| origin.split_once("://").map(|(_, host)| host.to_owned());
    origin == ours || host(origin).is_some_and(|from| host(&request.origin()) == Some(from))
}

/// Keeps where a visitor was going in a cookie, so that visits without an account store nothing.
#[middleware]
pub async fn intended(request: Request, next: Next) -> laravel::Result<Response> {
    let session = request.session()?.clone();
    let before = request.cookie(INTENDED_COOKIE).filter(|path| is_local(path));
    if let Some(path) = &before {
        session.put(INTENDED, path);
    }
    let response = next.run(request).await;
    let after = session.pull::<String>(INTENDED).and_then(|url| local(&url));
    Ok(match after {
        Some(path) if Some(&path) == before.as_ref() => response,
        Some(path) => response.with_cookie(Cookie::new(INTENDED_COOKIE, path).max_age(1.hour())),
        None if before.is_some() => response.without_cookie(INTENDED_COOKIE),
        None => response,
    })
}

/// Where to go after signing in or confirming, for pages that answer with JSON.
pub(super) fn intended_path(session: &Session, fallback: &str) -> String {
    session
        .pull::<String>(INTENDED)
        .and_then(|url| local(&url))
        .unwrap_or_else(|| fallback.to_owned())
}

fn local(url: &str) -> Option<String> {
    let path = match Url::parse(url) {
        Ok(url) => match url.query() {
            Some(query) => format!("{}?{query}", url.path()),
            None => url.path().to_owned(),
        },
        Err(_) => url.to_owned(),
    };
    (path.len() <= 2000 && is_local(&path)).then_some(path)
}

/// Refuses anything a browser could read as another host.
fn is_local(path: &str) -> bool {
    path.starts_with('/') && !path.starts_with("//") && !path.contains(['\\', '\r', '\n'])
}

/// Asks for the password again before sensitive pages.
#[middleware]
pub async fn confirmed(
    Authenticated(_user): Authenticated<User>,
    session: Session,
    request: Request,
    next: Next,
) -> laravel::Result<Response> {
    let at = session.get::<i64>("confirmed").unwrap_or_default();
    if now() - at <= CONFIRMED_FOR {
        return Ok(next.run(request).await);
    }
    if request.expects_json() {
        return Err(laravel::abort_with(423, t("Confirm your password first.")));
    }
    if *request.method() == Method::GET {
        session.put(INTENDED, request.full_url());
    }
    Ok(Redirect::to("/user/confirm-password").status(303).into_response())
}

#[cfg(test)]
mod tests {
    use super::local;

    #[test]
    fn only_this_apps_pages_are_returned_to() {
        assert_eq!(
            local("http://localhost:8000/sites/new?a=b").as_deref(),
            Some("/sites/new?a=b")
        );
        assert_eq!(local("/sites").as_deref(), Some("/sites"));
        for bad in ["//evil.example", "/\\evil.example", "/\r\nX: y", "evil"] {
            assert_eq!(local(bad), None, "{bad}");
        }
    }
}
