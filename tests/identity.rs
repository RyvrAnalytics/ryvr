use std::time::Duration;

use app::domains::identity::{
    self, Limiter, PasswordSlots, Role, User,
    invitations::{self, Invitation},
    keys::{self, ApiKey, SCOPE_EMBED, SCOPE_READ, with_key},
    members, network, reset, two_factor,
};
use app::domains::sites::store as sites;
use laravel::auth::Auth;
use laravel::axum::Extension;
use laravel::http::Method;
use laravel::mail::{self, Message};
use laravel::prelude::{Redirect, Request, Response, Session};
use laravel::testing::{TestRequest, TestResponse, prelude::*};
use laravel::{OrAbort, db, task};
use serde_json::Value;
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const PASSWORD: &str = "a long enough password";
const NEXT: &str = "a brand new password";

fn mailing() -> Application {
    app::testing::configure()
        .with_envs([
            ("MAIL_MAILER", "resend"),
            ("RESEND_API_KEY", "unused"),
            ("APP_URL", "https://analytics.example.com"),
        ])
        .create()
}

/// Pages that act between the steps of a request.
fn with_hooks() -> Application {
    app::testing::configure()
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.post("/test/late-sign-in", late_sign_in);
                route.post("/test/ended", ended);
            });
            routing.routes(|route| {
                route.get("/test/read", key_name).middleware(with_key(SCOPE_READ, 120));
                route.get("/test/embed", key_name).middleware(with_key(SCOPE_EMBED, 2));
            });
        })
        .create()
}

/// The password changes after it was checked and before the session is stored.
async fn late_sign_in(auth: Auth<User>, session: Session) -> laravel::Result<Response> {
    let user = User::query().first_or_fail().await?;
    let response = identity::sign_in(&auth, &session, &user, false).await?;
    db::query!("UPDATE users SET password = 'changed'").update().await?;
    Ok(response)
}

/// The session ends while its request is running.
async fn ended(request: Request) -> laravel::Result<Redirect> {
    db::query!("DELETE FROM logins").delete().await?;
    request.session()?.put("note", "kept");
    Ok(Redirect::to("/"))
}

async fn key_name(Extension(key): Extension<ApiKey>) -> String {
    key.name
}

async fn member(role: Role, email: &str) -> laravel::Result<User> {
    let (name, email) = (email.split('@').next().unwrap_or_default().to_owned(), email.to_owned());
    User::factory()
        .state(move |user, _| user.role(role).name(name.clone()).email(email.clone()))
        .create()
        .await
}

async fn count(sql: &'static str) -> laravel::Result<i64> {
    let found: Option<i64> = db::default_connection()?.query(sql).scalar().await?;
    Ok(found.unwrap_or_default())
}

async fn logins() -> laravel::Result<i64> {
    count("SELECT count(*) FROM logins").await
}

/// Keeps cookies.
struct Browser {
    app: Application,
    seen: Vec<TestResponse>,
}

impl Browser {
    fn new(app: &Application) -> Self {
        Self {
            app: app.clone(),
            seen: Vec::new(),
        }
    }

    async fn signed_in(app: &Application, user: &User) -> Self {
        let mut browser = Self::new(app);
        browser.login(&user.email, PASSWORD).await.assert_redirect_to("/sites");
        browser
    }

    fn request(&self, method: Method, path: &str) -> TestRequest {
        let request = self.app.request(method, path).from("/workspace");
        self.seen
            .iter()
            .fold(request, |request, response| request.with_cookies_from(response))
    }

    async fn keep(&mut self, request: TestRequest) -> &TestResponse {
        let response = request.await;
        self.seen.push(response);
        self.seen.last().unwrap()
    }

    async fn get(&mut self, path: &str) -> &TestResponse {
        let request = self.request(Method::GET, path);
        self.keep(request).await
    }

    async fn send(&mut self, method: Method, path: &str, body: Value) -> &TestResponse {
        let request = self
            .request(method, path)
            .header("content-type", "application/json")
            .body(body.to_string());
        self.keep(request).await
    }

    async fn post(&mut self, path: &str, body: Value) -> &TestResponse {
        self.send(Method::POST, path, body).await
    }

    async fn login(&mut self, email: &str, password: &str) -> &TestResponse {
        self.post("/login", json!({"email": email, "password": password})).await
    }

    async fn page(&mut self, path: &str) -> Value {
        page_of(self.get(path).await)
    }

    async fn is_signed_in(&mut self) -> bool {
        self.get("/settings/profile").await.status() == 200
    }
}

fn page_of(response: &TestResponse) -> Value {
    serde_json::to_value(response.assert_inertia().page()).unwrap()
}

/// Turns the second factor on and returns its secret.
async fn secure(user: &User) -> laravel::Result<String> {
    two_factor::enable(user.id).await?;
    let two = two_factor::find(user.id).await?.or_abort(500)?;
    assert!(two_factor::confirm(user.id, &two).await?);
    Ok(two.secret)
}

async fn recovery_codes(user: &User) -> laravel::Result<Vec<String>> {
    Ok(two_factor::find(user.id).await?.or_abort(500)?.codes)
}

fn code(secret: &str) -> String {
    two_factor::totp(secret, laravel::now().timestamp().as_second() / 30).unwrap()
}

fn account(email: &str) -> Value {
    json!({"name": "Ada", "email": email, "password": PASSWORD, "password_confirmation": PASSWORD})
}

fn change(current: &str, next: &str) -> Value {
    json!({"current_password": current, "password": next, "password_confirmation": next})
}

// 1. Sign-in limits.

#[laravel::test]
async fn guesses_at_one_account_are_counted_before_they_are_checked(app: Application) -> laravel::Result<()> {
    app.freeze_time();
    member(Role::Owner, "ada@example.com").await?;
    let mut guesses = Vec::new();
    for n in 0..60 {
        let request = app
            .post("/login")
            .with_ip([203, 0, 113, n])
            .json(json!({"email": "Ada@Example.com", "password": "wrong"}));
        guesses.push(task::spawn(request.into_future()));
    }
    let mut checked = 0;
    for guess in guesses {
        let answer = guess.await?.text();
        assert!(answer.contains("do not match") || answer.contains("Too many sign-in attempts"));
        checked += usize::from(answer.contains("do not match"));
    }
    assert_eq!(checked, 20);
    Ok(())
}

#[laravel::test]
async fn guesses_are_limited_by_network(app: Application) -> laravel::Result<()> {
    app.freeze_time();
    member(Role::Owner, "ada@example.com").await?;
    let guess = |email: String, last: u16| {
        app.post("/login")
            .with_ip([0x2001, 0xdb8, 1, 2, 3, 0, 0, last])
            .form([("email", email), ("password", "wrong".into())])
    };
    for n in 0..5 {
        guess("ada@example.com".into(), n)
            .await
            .assert_invalid_messages(&[("email", "do not match")]);
    }
    guess("ada@example.com".into(), 9)
        .await
        .assert_invalid_messages(&[("email", "Too many sign-in attempts. Try again in a minute.")]);
    for n in 0..24 {
        guess(format!("{n}@example.com"), n).await.assert_invalid(&["email"]);
    }
    guess("other@example.com".into(), 99).await.assert_too_many_requests();
    app.post("/login")
        .with_ip([0x2001, 0xdb8, 1, 3, 0, 0, 0, 1])
        .form([("email", "other@example.com"), ("password", "wrong")])
        .await
        .assert_invalid(&["email"]);

    assert_eq!(network("2001:db8:1:2:ffff::1".parse()?), "2001:db8:1:2::/64");
    assert_eq!(network("::ffff:203.0.113.9".parse()?), "203.0.113.9");
    let limiter = app.resolve::<Limiter>().await;
    for n in 0..200_100 {
        limiter.allow(&n.to_string(), 1);
    }
    assert!(limiter.allow("0", 1), "the limiter remembers without bound");
    Ok(())
}

#[laravel::test]
async fn strangers_cannot_lock_an_owner_out(app: Application) -> laravel::Result<()> {
    app.freeze_time();
    let ada = member(Role::Owner, "ada@example.com").await?;
    let mut known = Browser::signed_in(&app, &ada).await;
    known.post("/logout", json!({})).await.assert_redirect_to("/login");
    let mut other = Browser::signed_in(&app, &ada).await;
    other.post("/logout", json!({})).await;
    let guess = async || {
        for n in 0..30 {
            app.post("/login")
                .with_ip([203, 0, 113, n])
                .form([("email", "ada@example.com"), ("password", "wrong")])
                .await;
        }
    };
    guess().await;
    // A browser that never signed in is held back.
    Browser::new(&app)
        .login("ada@example.com", PASSWORD)
        .await
        .assert_invalid_messages(&[("email", "Too many")]);
    // One that signed in before is not, but it has a limit too.
    for _ in 0..4 {
        known
            .login("ada@example.com", "wrong")
            .await
            .assert_invalid_messages(&[("email", "do not match")]);
    }
    known
        .login("ada@example.com", PASSWORD)
        .await
        .assert_redirect_to("/sites");
    known.post("/logout", json!({})).await;
    for _ in 0..5 {
        known.login("ada@example.com", "wrong").await;
    }
    known
        .login("ada@example.com", PASSWORD)
        .await
        .assert_invalid_messages(&[("email", "Too many")]);
    // A mark from before a password change means nothing.
    app.travel(1.minutes());
    let mut settings = Browser::signed_in(&app, &ada).await;
    settings
        .send(Method::PUT, "/settings/password", change(PASSWORD, NEXT))
        .await
        .assert_valid(&["current_password", "password"]);
    guess().await;
    other
        .login("ada@example.com", NEXT)
        .await
        .assert_invalid_messages(&[("email", "Too many")]);
    // The browser that changed it has a new one.
    settings.post("/logout", json!({})).await;
    settings
        .login("ada@example.com", NEXT)
        .await
        .assert_redirect_to("/sites");
    Ok(())
}

#[laravel::test]
async fn unknown_and_wrong_look_the_same(app: Application) -> laravel::Result<()> {
    member(Role::Owner, "ada@example.com").await?;
    for email in ["ada@example.com", "nobody@example.com"] {
        Browser::new(&app)
            .login(email, "wrong")
            .await
            .assert_invalid_messages(&[("email", "These credentials do not match our records.")]);
    }
    Ok(())
}

// 2. Password hashing.

fn slow_hashes() -> Application {
    app::testing::configure().with_env("BCRYPT_ROUNDS", "12").create()
}

#[laravel::test]
async fn password_checks_wait_their_turn(app: Application) -> laravel::Result<()> {
    member(Role::Owner, "ada@example.com").await?;
    let slots = app.resolve::<PasswordSlots>().await.0.clone();
    let cores = std::thread::available_parallelism()?.get();
    assert_eq!(slots.available_permits(), cores.saturating_sub(1).max(1));
    let all = slots
        .clone()
        .acquire_many_owned(slots.available_permits() as u32)
        .await?;
    let login = app
        .post("/login")
        .form([("email", "ada@example.com"), ("password", PASSWORD)]);
    let mut login = task::spawn(login.into_future());
    let early = tokio::time::timeout(Duration::from_millis(1500), &mut login).await;
    assert!(early.is_err(), "a check did not wait");
    drop(all);
    login.await?.assert_redirect_to("/sites");
    Ok(())
}

#[laravel::test(app = slow_hashes)]
async fn hanging_up_does_not_free_a_slot(app: Application) -> laravel::Result<()> {
    let slots = app.resolve::<PasswordSlots>().await.0.clone();
    let free = slots.available_permits();
    let login = app
        .post("/login")
        .form([("email", "nobody@example.com"), ("password", "wrong")])
        .into_future();
    assert!(tokio::time::timeout(Duration::from_millis(60), login).await.is_err());
    assert_eq!(slots.available_permits(), free - 1, "the hash runs on without a slot");
    Ok(())
}

// 3. Sessions end with the password.

#[laravel::test(app = with_hooks)]
async fn a_sign_in_ends_with_the_password_it_used(app: Application) -> laravel::Result<()> {
    member(Role::Owner, "ada@example.com").await?;
    app.post("/test/late-sign-in").await.assert_unauthorized();
    assert_eq!(logins().await?, 0);
    Ok(())
}

#[laravel::test(app = with_hooks)]
async fn an_ended_session_is_not_saved_again(app: Application) -> laravel::Result<()> {
    let ada = member(Role::Owner, "ada@example.com").await?;
    let mut browser = Browser::signed_in(&app, &ada).await;
    assert_eq!(logins().await?, 1);
    browser.post("/test/ended", json!({})).await.assert_unauthorized();
    assert_eq!(logins().await?, 0);
    assert!(!browser.is_signed_in().await);
    Ok(())
}

#[laravel::test(app = mailing)]
async fn a_password_change_ends_what_the_old_one_opened(app: Application) -> laravel::Result<()> {
    let ada = member(Role::Owner, "ada@example.com").await?;
    let mut browser = Browser::signed_in(&app, &ada).await;
    let mut other = Browser::signed_in(&app, &ada).await;
    let link = reset::add(ada.id).await?;
    browser
        .send(Method::PUT, "/settings/password", change("no", NEXT))
        .await
        .assert_invalid_messages(&[("current_password", "The password is not correct.")]);
    browser
        .send(Method::PUT, "/settings/password", change(PASSWORD, "short"))
        .await
        .assert_invalid_messages(&[("password", "at least 12 characters")]);
    browser
        .send(
            Method::PUT,
            "/settings/password",
            json!({"current_password": PASSWORD, "password": NEXT, "password_confirmation": "x"}),
        )
        .await
        .assert_invalid_messages(&[("password", "The passwords do not match.")]);
    browser
        .send(Method::PUT, "/settings/password", change(PASSWORD, NEXT))
        .await
        .assert_redirect_to("/settings/security");
    assert_eq!(count("SELECT count(*) FROM logins WHERE user_id IS NOT NULL").await?, 1);
    assert!(browser.is_signed_in().await, "this device was signed out");
    assert!(!other.is_signed_in().await, "another device stayed signed in");
    assert!(reset::find(&link).await?.is_none(), "a reset link still works");
    Ok(())
}

#[laravel::test]
async fn a_password_change_ends_an_open_challenge(app: Application) -> laravel::Result<()> {
    let ada = member(Role::Owner, "ada@example.com").await?;
    let mut settings = Browser::signed_in(&app, &ada).await;
    secure(&ada).await?;
    let codes = recovery_codes(&ada).await?;
    let mut browser = Browser::new(&app);
    browser
        .login("ada@example.com", PASSWORD)
        .await
        .assert_redirect_to("/two-factor-challenge");
    assert!(!browser.is_signed_in().await, "half signed in");
    settings
        .send(Method::PUT, "/settings/password", change(PASSWORD, NEXT))
        .await
        .assert_redirect_to("/settings/security");
    browser
        .post("/two-factor-challenge", json!({"recovery_code": codes[0]}))
        .await
        .assert_redirect_to("/login");
    assert!(!browser.is_signed_in().await);
    Ok(())
}

#[laravel::test]
async fn sessions_last_as_long_as_their_kind(app: Application) -> laravel::Result<()> {
    app.freeze_time();
    let ada = member(Role::Owner, "ada@example.com").await?;
    let mut short = Browser::signed_in(&app, &ada).await;
    let mut long = Browser::new(&app);
    long.post(
        "/login",
        json!({"email": ada.email, "password": PASSWORD, "remember": true}),
    )
    .await;
    app.travel(11.hours());
    assert!(short.is_signed_in().await && long.is_signed_in().await);
    app.travel(11.hours());
    assert!(short.is_signed_in().await, "an active session ended");
    app.travel(13.hours());
    assert!(!short.is_signed_in().await, "an idle session lasted");
    assert!(long.is_signed_in().await);
    app.travel(1500.hours());
    assert!(!long.is_signed_in().await);
    Ok(())
}

// 4. Roles at the end of a request.

struct Wire {
    stream: TcpStream,
    last: String,
}

/// Sends everything but the last byte of a request.
async fn hold(address: &str, method: &str, path: &str, cookie: &str, body: &str) -> Wire {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let (first, last) = body.split_at(body.len() - 1);
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nSec-Fetch-Site: same-origin\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{first}",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    Wire {
        stream,
        last: last.into(),
    }
}

impl Wire {
    async fn finish(mut self) -> String {
        self.stream.write_all(self.last.as_bytes()).await.unwrap();
        let mut answer = String::new();
        self.stream.read_to_string(&mut answer).await.unwrap();
        answer
    }
}

async fn serve(app: &Application) -> String {
    app.boot().await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let router = app.clone().into_router();
    tokio::spawn(async move { laravel::axum::serve(listener, router).await.unwrap() });
    address
}

async fn cookie_line(address: &str, email: &str, remember: bool) -> String {
    let body = json!({"email": email, "password": PASSWORD, "remember": remember}).to_string();
    let answer = hold(address, "POST", "/login", "", &body).await.finish().await;
    let line = answer
        .lines()
        .find(|line| line.starts_with("set-cookie: ryvr_session="));
    line.unwrap_or_else(|| panic!("{answer}")).to_owned()
}

async fn cookie(address: &str, email: &str) -> String {
    let line = cookie_line(address, email, false).await;
    let pair = line.split(';').next().unwrap();
    pair.trim_start_matches("set-cookie: ").to_owned()
}

#[laravel::test]
async fn only_remembered_cookies_outlast_the_browser(app: Application) -> laravel::Result<()> {
    let ada = member(Role::Owner, "ada@example.com").await?;
    let address = serve(&app).await;
    let line = cookie_line(&address, &ada.email, false).await;
    assert!(!line.contains("Max-Age") && line.contains("HttpOnly"), "{line}");
    let line = cookie_line(&address, &ada.email, true).await;
    assert!(line.contains("Max-Age=5184000"), "{line}");
    Ok(())
}

#[laravel::test]
async fn a_held_request_uses_the_role_at_its_end(app: Application) -> laravel::Result<()> {
    member(Role::Owner, "other@example.com").await?;
    let owner = member(Role::Owner, "owner@example.com").await?;
    let bo = member(Role::Viewer, "bo@example.com").await?;
    let address = serve(&app).await;
    let session = cookie(&address, &owner.email).await;
    let path = format!("/workspace/members/{}", bo.id);
    // The same request works while the role lasts.
    let answer = hold(&address, "PUT", &path, &session, r#"{"role":"analyst"}"#)
        .await
        .finish()
        .await;
    assert!(answer.starts_with("HTTP/1.1 303"), "{answer}");
    let held = hold(&address, "PUT", &path, &session, r#"{"role":"admin"}"#).await;
    let own = format!("/workspace/members/{}", owner.id);
    let sticky = hold(&address, "PUT", &own, &session, r#"{"role":"owner"}"#).await;
    db::query!("UPDATE users SET role = 'viewer' WHERE id = {owner.id}")
        .update()
        .await?;
    for held in [held, sticky] {
        let answer = held.finish().await;
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
    }
    assert_eq!(User::find_or_fail(bo.id).await?.role, Role::Analyst);
    assert_eq!(User::find_or_fail(owner.id).await?.role, Role::Viewer);
    Ok(())
}

#[laravel::test]
async fn a_held_request_does_not_outlive_its_session(app: Application) -> laravel::Result<()> {
    let ada = member(Role::Owner, "ada@example.com").await?;
    let address = serve(&app).await;
    let session = cookie(&address, &ada.email).await;
    let held = hold(
        &address,
        "PATCH",
        "/settings/profile",
        &session,
        r#"{"name":"Eve","email":"ada@example.com"}"#,
    )
    .await;
    let mut settings = Browser::signed_in(&app, &ada).await;
    settings
        .send(Method::PUT, "/settings/password", change(PASSWORD, NEXT))
        .await
        .assert_redirect_to("/settings/security");
    let answer = held.finish().await;
    assert!(answer.contains("/login"), "{answer}");
    assert_eq!(logins().await?, 1, "the ended session came back");
    assert_eq!(User::find_or_fail(ada.id).await?.name, "ada");
    Ok(())
}

#[laravel::test]
async fn decisions_are_checked_again_when_they_are_written(_app: Application) -> laravel::Result<()> {
    member(Role::Owner, "ada@example.com").await?;
    let admin = member(Role::Admin, "admin@example.com").await?;
    let other = member(Role::Viewer, "bo@example.com").await?;
    invitations::invite("new@example.com", Role::Viewer, &admin).await?;
    let pending = invitations::pending().await?.remove(0);

    // The actor was demoted meanwhile.
    db::query!("UPDATE users SET role = 'viewer' WHERE id = {admin.id}")
        .update()
        .await?;
    assert!(members::set_role(&admin, &other, Role::Admin).await.is_err());
    assert!(members::set_role(&admin, &admin, Role::Admin).await.is_err());
    assert!(members::remove(&admin, &other).await.is_err());
    assert!(invitations::invite("x@example.com", Role::Admin, &admin).await.is_err());
    assert!(invitations::revoke(&admin, &pending).await.is_err());
    assert_eq!(count("SELECT count(*) FROM invitations").await?, 1);

    // The target was promoted meanwhile.
    db::query!("UPDATE users SET role = 'admin' WHERE id = {admin.id}")
        .update()
        .await?;
    db::query!("UPDATE users SET role = 'owner' WHERE id = {other.id}")
        .update()
        .await?;
    assert!(members::set_role(&admin, &other, Role::Analyst).await.is_err());
    assert!(members::remove(&admin, &other).await.is_err());
    assert_eq!(User::find_or_fail(other.id).await?.role, Role::Owner);
    Ok(())
}

#[laravel::test]
async fn the_last_owner_stays(app: Application) -> laravel::Result<()> {
    let ada = member(Role::Owner, "ada@example.com").await?;
    let mut browser = Browser::signed_in(&app, &ada).await;
    let own = format!("/workspace/members/{}", ada.id);
    browser
        .send(Method::PUT, &own, json!({"role": "viewer"}))
        .await
        .assert_invalid_messages(&[("role", "There must be at least one owner.")]);
    browser
        .send(Method::DELETE, "/settings/profile", json!({"password": PASSWORD}))
        .await
        .assert_invalid_messages(&[("password", "You are the only owner. Make someone else an owner first.")]);
    assert!(!members::remove(&ada, &ada).await?);
    assert_eq!(User::find_or_fail(ada.id).await?.role, Role::Owner);

    // Nobody removes themselves through the members page.
    member(Role::Owner, "bo@example.com").await?;
    browser.send(Method::DELETE, &own, json!({})).await.assert_forbidden();
    // Leaving asks for the password.
    browser
        .send(Method::DELETE, "/settings/profile", json!({"password": "no"}))
        .await
        .assert_invalid_messages(&[("password", "The password is not correct.")]);
    browser
        .send(Method::DELETE, "/settings/profile", json!({"password": PASSWORD}))
        .await
        .assert_redirect_to("/login");
    assert!(User::find(ada.id).await?.is_none());
    assert_eq!(count("SELECT count(*) FROM logins WHERE user_id IS NOT NULL").await?, 0);
    Ok(())
}

#[laravel::test]
async fn roles_limit_what_people_can_do(app: Application) -> laravel::Result<()> {
    let owner = member(Role::Owner, "ada@example.com").await?;
    let admin = member(Role::Admin, "bo@example.com").await?;
    let viewer = member(Role::Viewer, "cy@example.com").await?;
    for (who, method, path, body, status) in [
        (&viewer, "GET", "/workspace/members".to_owned(), json!({}), 200),
        (&viewer, "GET", "/workspace/api-keys".to_owned(), json!({}), 403),
        (
            &viewer,
            "POST",
            "/workspace/members/invite".to_owned(),
            json!({"email": "x@example.com", "role": "viewer"}),
            403,
        ),
        (
            &viewer,
            "PUT",
            format!("/workspace/members/{}", viewer.id),
            json!({"role": "owner"}),
            403,
        ),
        (
            &viewer,
            "DELETE",
            format!("/workspace/members/{}", admin.id),
            json!({}),
            403,
        ),
        (
            &admin,
            "DELETE",
            format!("/workspace/members/{}", owner.id),
            json!({}),
            403,
        ),
        (
            &admin,
            "PUT",
            format!("/workspace/members/{}", owner.id),
            json!({"role": "viewer"}),
            403,
        ),
        (&admin, "DELETE", "/workspace/members/nobody".to_owned(), json!({}), 404),
        (&admin, "DELETE", "/workspace/members/999".to_owned(), json!({}), 404),
        (
            &admin,
            "DELETE",
            "/workspace/invitations/999".to_owned(),
            json!({}),
            404,
        ),
    ] {
        let response = app
            .request(method.parse::<Method>().unwrap(), &path)
            .acting_as(who)
            .header("content-type", "application/json")
            .body(body.to_string())
            .await;
        assert_eq!(response.status(), status, "{method} {path}");
    }
    for role in ["owner", "boss"] {
        app.post("/workspace/members/invite")
            .acting_as(&admin)
            .form([("email", "x@example.com"), ("role", role)])
            .await
            .assert_invalid_messages(&[("role", "The selected role is not valid.")]);
        app.put(format!("/workspace/members/{}", viewer.id))
            .acting_as(&admin)
            .form([("role", role)])
            .await
            .assert_invalid(&["role"]);
    }

    let page = page_of(&app.get("/workspace/members").acting_as(&admin).await);
    assert_eq!(page["component"], "workspace/Members");
    let props = &page["props"];
    assert_eq!(
        props["members"],
        json!([
            {"id": owner.id, "name": "ada", "email": "ada@example.com", "role": "owner", "role_label": "Owner", "two_factor": false, "is_you": false, "manageable": false},
            {"id": admin.id, "name": "bo", "email": "bo@example.com", "role": "admin", "role_label": "Admin", "two_factor": false, "is_you": true, "manageable": false},
            {"id": viewer.id, "name": "cy", "email": "cy@example.com", "role": "viewer", "role_label": "Viewer", "two_factor": false, "is_you": false, "manageable": true},
        ])
    );
    assert_eq!(props["roles"][0], json!({"value": "admin", "label": "Admin"}));
    assert_eq!(props["canManage"], true);

    // Removing someone ends their session.
    let mut theirs = Browser::signed_in(&app, &viewer).await;
    app.put(format!("/workspace/members/{}", viewer.id))
        .acting_as(&admin)
        .form([("role", "analyst")])
        .await
        .assert_status(303);
    assert_eq!(User::find_or_fail(viewer.id).await?.role, Role::Analyst);
    app.delete(format!("/workspace/members/{}", viewer.id))
        .acting_as(&admin)
        .await
        .assert_status(303);
    assert!(!theirs.is_signed_in().await);
    assert_eq!(count("SELECT count(*) FROM logins WHERE user_id IS NOT NULL").await?, 0);
    Ok(())
}

// 5. Invitations.

#[laravel::test]
async fn invitations_need_their_inviters_rights(_app: Application) -> laravel::Result<()> {
    let owner = member(Role::Owner, "ada@example.com").await?;
    let admin = member(Role::Admin, "bo@example.com").await?;
    let works = async |token: &str| -> laravel::Result<bool> { Ok(invitations::find(token).await?.is_some()) };

    let top = invitations::invite("new@example.com", Role::Owner, &owner).await?;
    let replaced = invitations::invite("new@example.com", Role::Viewer, &admin).await;
    assert!(replaced.is_err(), "an admin replaced an owner's invitation");
    assert!(works(&top).await?);
    let token = invitations::invite("two@example.com", Role::Admin, &admin).await?;
    let invitation = invitations::find(&token).await?.or_abort(500)?;
    db::query!("UPDATE users SET role = 'analyst' WHERE id = {admin.id}")
        .update()
        .await?;
    assert!(!works(&token).await?, "an invitation outlived its inviter's role");
    assert!(
        invitations::accept(&invitation, "Two", PASSWORD.into())
            .await?
            .is_none(),
        "accepted meanwhile"
    );
    db::query!("DELETE FROM users WHERE id = {admin.id}").delete().await?;
    assert_eq!(
        count("SELECT count(*) FROM invitations").await?,
        1,
        "left by someone removed"
    );

    let invitation = invitations::find(&top).await?.or_abort(500)?;
    let user = invitations::accept(&invitation, "New", PASSWORD.into())
        .await?
        .flatten();
    assert_eq!(user.map(|user| user.role), Some(Role::Owner));
    let again = Invitation {
        email: "again@example.com".into(),
        ..invitation.clone()
    };
    for used in [again, invitation] {
        let twice = invitations::accept(&used, "New", PASSWORD.into()).await?;
        assert!(twice.is_none(), "an invitation worked twice");
    }
    Ok(())
}

#[laravel::test]
async fn an_invitation_works_once_under_concurrency(_app: Application) -> laravel::Result<()> {
    let owner = member(Role::Owner, "ada@example.com").await?;
    let token = invitations::invite("new@example.com", Role::Viewer, &owner).await?;
    let invitation = invitations::find(&token).await?.or_abort(500)?;
    let mut tries = Vec::new();
    for _ in 0..8 {
        let invitation = invitation.clone();
        tries.push(task::spawn(async move {
            invitations::accept(&invitation, "New", PASSWORD.into()).await
        }));
    }
    let mut accepted = 0;
    for attempt in tries {
        accepted += usize::from(attempt.await??.flatten().is_some());
    }
    assert_eq!(accepted, 1);
    // An address that got an account meanwhile does not use the invitation up.
    let token = invitations::invite("late@example.com", Role::Viewer, &owner).await?;
    let invitation = invitations::find(&token).await?.or_abort(500)?;
    member(Role::Viewer, "late@example.com").await?;
    let taken = invitations::accept(&invitation, "Late", PASSWORD.into()).await?;
    assert!(matches!(taken, Some(None)));
    assert!(invitations::find(&token).await?.is_some());
    Ok(())
}

#[laravel::test]
async fn people_join_by_invitation(app: Application) -> laravel::Result<()> {
    let owner = member(Role::Owner, "ada@example.com").await?;
    let mut browser = Browser::signed_in(&app, &owner).await;
    browser
        .post(
            "/workspace/members/invite",
            json!({"email": "ADA@example.com", "role": "viewer"}),
        )
        .await
        .assert_invalid_messages(&[("email", "This person is already a member.")]);
    browser
        .post("/workspace/members/invite", json!({"email": "nope", "role": "viewer"}))
        .await
        .assert_invalid_messages(&[("email", "Enter a valid email address.")]);
    browser
        .post(
            "/workspace/members/invite",
            json!({"email": "Bo@example.com", "role": "analyst"}),
        )
        .await
        .assert_status(303);
    let page = browser.page("/workspace/members").await;
    let link = page["props"]["once"]["invitationLink"].as_str().unwrap().to_owned();
    assert_eq!(page["props"]["invitations"][0]["email"], "bo@example.com");
    assert_eq!(page["props"]["invitations"][0]["revocable"], true);
    let page = browser.page("/workspace/members").await;
    assert!(
        page["props"]["once"].as_object().is_some_and(|once| once.is_empty()),
        "the link is shown twice"
    );

    let mut guest = Browser::new(&app);
    let page = guest.page("/register").await;
    assert_eq!(page["props"]["registrationOpen"], false);
    let path = link.split_once("/invitations/").unwrap().1;
    let path = format!("/invitations/{path}");
    let page = guest.page(&path).await;
    assert_eq!(page["component"], "invitations/Show");
    assert_eq!(page["props"]["workspace"], "RYVR");
    assert_eq!(page["props"]["role"], "analyst");
    assert_eq!(page["props"]["inviter"], "ada");
    assert_eq!(page["props"]["signedInAs"], Value::Null);
    assert_eq!(browser.page(&path).await["props"]["signedInAs"], "ada@example.com");
    let page = guest.page("/register").await;
    assert_eq!(page["props"]["registrationOpen"], true);
    assert_eq!(page["props"]["invitedEmail"], "bo@example.com");
    guest
        .post("/register", account("other@example.com"))
        .await
        .assert_invalid_messages(&[("email", "Use the address the invitation was sent to.")]);
    guest
        .post("/register", account("bo@example.com"))
        .await
        .assert_redirect_to("/sites");
    let bo = User::by_email("bo@example.com").await?.or_abort(500)?;
    assert_eq!(bo.role, Role::Analyst);
    app.get(&path).await.assert_not_found();

    // A revoked invitation is gone.
    browser
        .post(
            "/workspace/members/invite",
            json!({"email": "cy@example.com", "role": "viewer"}),
        )
        .await;
    let page = browser.page("/workspace/members").await;
    let id = page["props"]["invitations"][0]["id"].as_str().unwrap().to_owned();
    browser
        .send(Method::DELETE, &format!("/workspace/invitations/{id}"), json!({}))
        .await
        .assert_status(303);
    assert_eq!(count("SELECT count(*) FROM invitations").await?, 0);

    // An admin cannot revoke what an owner offered.
    invitations::invite("boss@example.com", Role::Owner, &owner).await?;
    let admin = member(Role::Admin, "admin@example.com").await?;
    let id = invitations::pending().await?.remove(0).id;
    app.delete(format!("/workspace/invitations/{id}"))
        .acting_as(&admin)
        .await
        .assert_forbidden();
    app.travel(8.days());
    assert!(invitations::pending().await?.is_empty(), "invitations last too long");
    Ok(())
}

// 6. Changing the address.

#[laravel::test(app = mailing)]
async fn changing_the_address_needs_the_password(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let sam = member(Role::Owner, "sam@example.com").await?;
    member(Role::Viewer, "bo@example.com").await?;
    let mut browser = Browser::signed_in(&app, &sam).await;
    let link = reset::add(sam.id).await?;
    let profile = |email: &str, current: &str| json!({"name": "Sam", "email": email, "current_password": current});
    for email in ["eve@example.com", "ſam@example.com"] {
        browser
            .send(Method::PATCH, "/settings/profile", profile(email, ""))
            .await
            .assert_invalid_messages(&[("current_password", "The password is not correct.")]);
    }
    browser
        .send(Method::PATCH, "/settings/profile", profile("SAM@example.com", ""))
        .await
        .assert_redirect_to("/settings/profile");
    assert!(reset::find(&link).await?.is_some());
    assert_eq!(User::find_or_fail(sam.id).await?.email, "sam@example.com");
    browser
        .send(Method::PATCH, "/settings/profile", profile("bo@example.com", PASSWORD))
        .await
        .assert_invalid_messages(&[("email", "This address already has an account.")]);
    assert!(mail.sent::<Message>().is_empty());
    browser
        .send(Method::PATCH, "/settings/profile", profile("new@example.com", PASSWORD))
        .await
        .assert_redirect_to("/settings/profile");
    assert_eq!(User::find_or_fail(sam.id).await?.email, "new@example.com");
    assert!(
        reset::find(&link).await?.is_none(),
        "an old reset link survived the change"
    );
    settle(&mail, 1).await;
    mail.assert_sent_where::<Message>(|sent| {
        sent.has_to("sam@example.com")
            && sent.subject() == "Your RYVR email address was changed"
            && sent.text().is_some_and(|text| text.contains("new@example.com"))
    });
    Ok(())
}

/// Waits for what is sent in the background.
async fn settle(mail: &mail::MailFake, wanted: usize) {
    for _ in 0..100 {
        if mail.sent::<Message>().len() >= wanted {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
}

// 7. Forgotten passwords.

#[laravel::test(app = mailing)]
async fn reset_requests_answer_the_same(app: Application) -> laravel::Result<()> {
    app.freeze_time();
    let mail = mail::fake();
    let ada = member(Role::Owner, "ada@example.com").await?;
    let mut answers = Vec::new();
    for email in [
        "ada@example.com",
        "ada@example.com",
        "ada@example.com",
        "nobody@example.com",
    ] {
        let mut browser = Browser::new(&app);
        let response = browser.post("/forgot-password", json!({"email": email})).await;
        response.assert_status(303).assert_valid(&["email"]);
        answers.push(browser.page("/forgot-password").await["props"]["status"].clone());
    }
    assert_eq!(
        answers[0],
        "If that address has an account, a reset link is on its way."
    );
    assert!(answers.iter().all(|answer| *answer == answers[0]));
    settle(&mail, 2).await;
    let sent = mail.sent::<Message>();
    assert_eq!(sent.len(), 2, "a third request was sent");

    let text = sent[1].text().unwrap().to_owned();
    let token = text
        .split("https://analytics.example.com/reset-password/")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap()
        .to_owned();
    let hash = count("SELECT count(*) FROM password_resets WHERE length(token_hash) = 64").await?;
    assert_eq!(hash, 2);
    let mut guest = Browser::new(&app);
    let page = guest.page(&format!("/reset-password/{token}")).await;
    assert_eq!(page["component"], "auth/ResetPassword");
    assert_eq!(page["props"]["email"], "ada@example.com");
    let form = json!({"token": token, "email": "ada@example.com", "password": NEXT, "password_confirmation": NEXT});
    let mut open = Browser::signed_in(&app, &ada).await;
    guest
        .post("/reset-password", form.clone())
        .await
        .assert_redirect_to("/login");
    assert_eq!(
        guest.page("/login").await["props"]["status"],
        "Your password was changed. Sign in with the new one."
    );
    assert!(!open.is_signed_in().await, "a session outlived the reset");
    guest
        .post("/reset-password", form)
        .await
        .assert_invalid_messages(&[("email", "That reset link has expired. Ask for a new one.")]);
    guest.login("ada@example.com", NEXT).await.assert_redirect_to("/sites");
    Ok(())
}

#[laravel::test(app = mailing)]
async fn old_reset_links_store_nothing(app: Application) -> laravel::Result<()> {
    let ada = member(Role::Owner, "ada@example.com").await?;
    for _ in 0..20 {
        app.get("/reset-password/x")
            .await
            .assert_redirect_to("/login?expired=1");
    }
    let page = page_of(&app.get("/login?expired=1").await);
    assert_eq!(
        page["props"]["status"],
        "That reset link has expired. Ask for a new one."
    );
    assert_eq!(page["props"]["canResetPassword"], true);
    assert_eq!(logins().await?, 0);
    let token = reset::add(ada.id).await?;
    app.travel(61.minutes());
    assert!(reset::find(&token).await?.is_none());
    Ok(())
}

#[laravel::test]
async fn without_a_mailer_there_are_no_reset_links(app: Application) -> laravel::Result<()> {
    member(Role::Owner, "ada@example.com").await?;
    app.get("/forgot-password").await.assert_not_found();
    app.post("/forgot-password")
        .form([("email", "ada@example.com")])
        .await
        .assert_not_found();
    let page = page_of(&app.get("/login").await);
    assert_eq!(page["props"]["canResetPassword"], false);
    Ok(())
}

// 8. The second factor.

#[laravel::test]
async fn the_second_factor_is_set_up_and_used(app: Application) -> laravel::Result<()> {
    app.freeze_time();
    let ada = member(Role::Owner, "ada@example.com").await?;
    let mut browser = Browser::signed_in(&app, &ada).await;
    let page = browser.page("/settings/security").await;
    assert_eq!(page["component"], "settings/Security");
    assert_eq!(page["props"]["twoFactorEnabled"], false);
    assert_eq!(page["props"]["requiresConfirmation"], true);
    browser
        .post("/user/two-factor-authentication", json!({}))
        .await
        .assert_status(303);
    let secret = browser.get("/user/two-factor-secret-key").await.json()["secretKey"]
        .as_str()
        .unwrap()
        .to_owned();
    let qr = browser.get("/user/two-factor-qr-code").await.json();
    assert!(qr["svg"].as_str().unwrap().starts_with("<svg"));
    assert!(qr["url"].as_str().unwrap().contains(&secret));
    let stored: Option<String> = db::query!("SELECT totp_secret || recovery_codes FROM users")
        .scalar()
        .await?;
    assert!(!stored.unwrap().contains(&secret), "the secret is stored in plain text");
    browser
        .post("/user/confirmed-two-factor-authentication", json!({"code": "000000"}))
        .await
        .assert_invalid_messages(&[("code", "The code was not correct.")]);
    let used = code(&secret);
    browser
        .post("/user/confirmed-two-factor-authentication", json!({"code": used}))
        .await
        .assert_status(303)
        .assert_valid(&["code"]);
    assert_eq!(
        browser.page("/settings/security").await["props"]["twoFactorEnabled"],
        true
    );
    browser.get("/user/two-factor-secret-key").await.assert_not_found();
    // Starting again must not disable it.
    browser.post("/user/two-factor-authentication", json!({})).await;
    assert!(
        two_factor::find(ada.id)
            .await?
            .is_some_and(|two| two.confirmed && two.secret == secret)
    );
    let codes = browser.get("/user/two-factor-recovery-codes").await.json();
    assert_eq!(codes.as_array().unwrap().len(), 8);

    let mut again = Browser::new(&app);
    again
        .login("ada@example.com", PASSWORD)
        .await
        .assert_redirect_to("/two-factor-challenge");
    assert_eq!(
        again.page("/two-factor-challenge").await["component"],
        "auth/TwoFactorChallenge"
    );
    // The code from setup was used, so it must not sign in.
    for wrong in ["000000", &used] {
        again
            .post("/two-factor-challenge", json!({"code": wrong}))
            .await
            .assert_invalid_messages(&[("code", "The code was not correct.")]);
    }
    app.travel(1.minutes());
    again
        .post("/two-factor-challenge", json!({"code": code(&secret)}))
        .await
        .assert_redirect_to("/sites");
    assert!(again.is_signed_in().await);
    assert_eq!(count("SELECT totp_failures FROM users").await?, 0);

    // Fresh recovery codes replace the old ones.
    browser
        .post("/user/two-factor-recovery-codes", json!({}))
        .await
        .assert_status(303);
    assert_ne!(browser.get("/user/two-factor-recovery-codes").await.json(), codes);
    browser
        .send(Method::DELETE, "/user/two-factor-authentication", json!({}))
        .await
        .assert_status(303);
    assert_eq!(browser.get("/user/two-factor-recovery-codes").await.json(), json!([]));
    Browser::signed_in(&app, &ada).await;
    Ok(())
}

#[laravel::test]
async fn a_code_works_once(app: Application) -> laravel::Result<()> {
    app.freeze_time();
    let ada = member(Role::Owner, "ada@example.com").await?;
    let secret = secure(&ada).await?;
    let now = laravel::now().timestamp().as_second() / 30;
    let old = two_factor::totp(&secret, now + 5).unwrap();
    assert!(
        !two_factor::sign_in_code(ada.id, &old).await?,
        "a code from another time"
    );
    let code = code(&secret);
    assert!(two_factor::sign_in_code(ada.id, &format!("{} {}", &code[..3], &code[3..])).await?);
    assert!(!two_factor::sign_in_code(ada.id, &code).await?, "a code worked twice");
    let earlier = two_factor::totp(&secret, now - 1).unwrap();
    assert!(
        !two_factor::sign_in_code(ada.id, &earlier).await?,
        "an earlier code worked later"
    );
    Ok(())
}

#[laravel::test]
async fn a_recovery_code_works_once(_app: Application) -> laravel::Result<()> {
    let ada = member(Role::Owner, "ada@example.com").await?;
    secure(&ada).await?;
    let codes = recovery_codes(&ada).await?;
    let mut tries = Vec::new();
    for _ in 0..30 {
        let code = codes[0].clone();
        tries.push(task::spawn(async move {
            two_factor::use_recovery_code(ada.id, &code).await
        }));
    }
    let mut used = 0;
    for attempt in tries {
        used += usize::from(attempt.await??);
    }
    assert_eq!(used, 1);
    let left = recovery_codes(&ada).await?;
    assert_eq!(left.len(), 8);
    assert!(!left.contains(&codes[0]) && left[1..] == codes[1..]);
    two_factor::disable(ada.id).await?;
    assert!(!two_factor::use_recovery_code(ada.id, &codes[1]).await?);
    // Codes made during setup do nothing until setup is confirmed.
    two_factor::enable(ada.id).await?;
    let two = two_factor::find(ada.id).await?.or_abort(500)?;
    assert!(!two_factor::use_recovery_code(ada.id, &two.codes[0]).await?);
    assert!(!two_factor::sign_in_code(ada.id, &code(&two.secret)).await?);
    Ok(())
}

#[laravel::test(app = mailing)]
async fn wrong_codes_lock_and_warn(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    let mail = mail::fake();
    let ada = member(Role::Owner, "ada@example.com").await?;
    secure(&ada).await?;
    let codes = recovery_codes(&ada).await?;
    for n in 1..=9 {
        assert_eq!(two_factor::record(ada.id, false).await?, n);
        assert_eq!(two_factor::find(ada.id).await?.or_abort(500)?.locked_until, 0);
    }
    let mut browser = Browser::new(&app);
    browser.login("ada@example.com", PASSWORD).await;
    browser
        .post("/two-factor-challenge", json!({"recovery_code": "wrong"}))
        .await
        .assert_invalid_messages(&[("recovery_code", "The code was not correct.")]);
    settle(&mail, 1).await;
    mail.assert_sent_where::<Message>(|sent| {
        sent.has_to("ada@example.com") && sent.subject() == "Wrong two-factor codes on your RYVR account"
    });
    // A right code does not help while locked.
    browser
        .post("/two-factor-challenge", json!({"recovery_code": codes[0]}))
        .await
        .assert_invalid_messages(&[("code", "Too many wrong codes. Try again in 2 minutes.")]);
    let now = laravel::now().timestamp().as_second();
    for minutes in [2, 4, 8, 16, 32, 60, 60] {
        two_factor::record(ada.id, false).await?;
        let until = two_factor::find(ada.id).await?.or_abort(500)?.locked_until;
        assert_eq!(until, now + minutes * 60);
    }
    app.travel(61.minutes());
    let mut browser = Browser::new(&app);
    browser.login("ada@example.com", PASSWORD).await;
    browser
        .post("/two-factor-challenge", json!({"recovery_code": codes[0]}))
        .await
        .assert_redirect_to("/sites");
    assert_eq!(count("SELECT totp_failures + totp_locked_until FROM users").await?, 0);
    assert_eq!(mail.sent::<Message>().len(), 1);
    Ok(())
}

#[laravel::test]
async fn code_guesses_are_limited(app: Application) -> laravel::Result<()> {
    app.freeze_time();
    let ada = member(Role::Owner, "ada@example.com").await?;
    let secret = secure(&ada).await?;
    let mut browser = Browser::new(&app);
    browser.login("ada@example.com", PASSWORD).await;
    for _ in 0..5 {
        browser.post("/two-factor-challenge", json!({"code": "000000"})).await;
    }
    browser
        .post("/two-factor-challenge", json!({"code": code(&secret)}))
        .await
        .assert_invalid_messages(&[("code", "Too many attempts. Try again in a minute.")]);
    // The challenge itself lasts ten minutes.
    app.travel(11.minutes());
    browser
        .post("/two-factor-challenge", json!({"code": code(&secret)}))
        .await
        .assert_redirect_to("/login");
    Ok(())
}

#[laravel::test]
async fn sensitive_pages_ask_for_the_password_again(app: Application) -> laravel::Result<()> {
    app.freeze_time();
    let ada = member(Role::Owner, "ada@example.com").await?;
    let mut browser = Browser::signed_in(&app, &ada).await;
    browser.get("/settings/security").await.assert_ok();
    app.travel(4.hours());
    browser
        .get("/settings/security")
        .await
        .assert_redirect_to("/user/confirm-password");
    let json = browser
        .request(Method::GET, "/user/two-factor-recovery-codes")
        .header("accept", "application/json");
    json.await.assert_status(423);
    assert_eq!(
        browser.page("/user/confirm-password").await["component"],
        "auth/ConfirmPassword"
    );
    browser
        .post("/user/confirm-password", json!({"password": "no"}))
        .await
        .assert_invalid_messages(&[("password", "The password is not correct.")]);
    browser
        .post("/user/confirm-password", json!({"password": PASSWORD}))
        .await
        .assert_redirect_to("/settings/security");
    browser.get("/settings/security").await.assert_ok();
    for _ in 0..4 {
        browser.post("/user/confirm-password", json!({"password": "no"})).await;
    }
    browser
        .post("/user/confirm-password", json!({"password": PASSWORD}))
        .await
        .assert_invalid_messages(&[("password", "Too many attempts. Try again in a minute.")]);
    Ok(())
}

// 9. Guests.

#[laravel::test]
async fn visits_without_a_form_store_nothing(app: Application) -> laravel::Result<()> {
    member(Role::Owner, "ada@example.com").await?;
    for path in [
        "/login",
        "/register",
        "/workspace",
        "/workspace/members",
        "/two-factor-challenge",
        "/reset-password/x",
        "/settings/security",
        "/invitations/x",
    ] {
        let mut browser = Browser::new(&app);
        browser.get(path).await;
        browser.get(path).await;
    }
    assert_eq!(logins().await?, 0);
    // Where the visitor was going survives all the same.
    let mut browser = Browser::new(&app);
    browser.get("/workspace/members?x=1").await.assert_redirect_to("/login");
    browser.login("ada@example.com", "wrong").await;
    browser
        .login("ada@example.com", PASSWORD)
        .await
        .assert_redirect_to("/workspace/members?x=1");
    browser.post("/logout", json!({})).await;
    browser
        .login("ada@example.com", PASSWORD)
        .await
        .assert_redirect_to("/sites");
    Ok(())
}

#[laravel::test]
async fn guest_sessions_are_short(app: Application) -> laravel::Result<()> {
    member(Role::Owner, "ada@example.com").await?;
    let mut browser = Browser::new(&app);
    browser.login("ada@example.com", "wrong").await;
    let now = laravel::now().timestamp().as_second();
    let until = count("SELECT max(expires_at) FROM logins WHERE user_id IS NULL").await?;
    assert!(until > now && until <= now + 3601, "{}", until - now);
    let page = browser.page("/login").await;
    assert_eq!(
        page["props"]["errors"]["email"],
        "These credentials do not match our records."
    );
    // What was shown is forgotten with the session.
    browser.get("/login").await;
    assert_eq!(logins().await?, 0);
    Ok(())
}

#[laravel::test]
async fn anonymous_forms_do_not_fill_the_disk(app: Application) -> laravel::Result<()> {
    app.freeze_time();
    member(Role::Owner, "ada@example.com").await?;
    let (long, some) = ("x".repeat(100_000), "x".repeat(5_000));
    for (ip, value) in [([203, 0, 113, 1], &long), ([203, 0, 113, 2], &some)] {
        for _ in 0..30 {
            app.post("/reset-password")
                .with_ip(ip)
                .header("x-inertia-error-bag", "y".repeat(8_000))
                .header("content-type", "application/json")
                .body(json!({"_form": value, "email": value, "token": value}).to_string())
                .await;
        }
    }
    assert_eq!(logins().await?, 20);
    let largest = count("SELECT max(length(data)) FROM logins").await?;
    assert!(largest < 1000, "a session holds {largest} bytes");
    Ok(())
}

#[laravel::test]
async fn what_has_expired_is_removed(app: Application) -> laravel::Result<()> {
    app.freeze_time();
    let ada = member(Role::Owner, "ada@example.com").await?;
    Browser::signed_in(&app, &ada).await;
    reset::add(ada.id).await?;
    invitations::invite("bo@example.com", Role::Viewer, &ada).await?;
    app.tick("identity.purge").await?;
    let left = "SELECT (SELECT count(*) FROM logins) + (SELECT count(*) FROM password_resets)
        + (SELECT count(*) FROM invitations)";
    assert_eq!(count(left).await?, 3);
    app.travel(8.days());
    app.tick("identity.purge").await?;
    assert_eq!(count(left).await?, 0);
    Ok(())
}

#[laravel::test]
async fn foreign_forms_are_refused(app: Application) -> laravel::Result<()> {
    let ada = member(Role::Owner, "ada@example.com").await?;
    let browser = Browser::signed_in(&app, &ada).await;
    let send = || {
        browser
            .request(Method::PATCH, "/settings/profile")
            .form([("name", "Owned"), ("email", "ada@example.com")])
    };
    for (name, value) in [
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-site", "same-site"),
        ("origin", "https://evil.example"),
        ("origin", "null"),
    ] {
        let request = if name == "origin" {
            send().header("sec-fetch-site", "")
        } else {
            send()
        };
        request.header(name, value).await.assert_forbidden();
    }
    assert_eq!(User::find_or_fail(ada.id).await?.name, "ada");
    send()
        .header("sec-fetch-site", "")
        .header("origin", laravel::config().app.url.clone())
        .await
        .assert_redirect_to("/settings/profile");
    assert_eq!(User::find_or_fail(ada.id).await?.name, "Owned");
    Ok(())
}

#[laravel::test]
async fn tokens_are_not_stored(app: Application) -> laravel::Result<()> {
    let ada = member(Role::Owner, "ada@example.com").await?;
    let mut browser = Browser::signed_in(&app, &ada).await;
    let id = browser.seen.last().unwrap().cookie("ryvr_session").unwrap();
    browser
        .post(
            "/workspace/api-keys",
            json!({"name": "a", "type": "pat", "scopes": ["analytics:read"]}),
        )
        .await
        .assert_status(303);
    let stored: Vec<(String, String)> = db::query!("SELECT id, data FROM logins").select_as().await?;
    assert_eq!(stored.len(), 1);
    assert_ne!(stored[0].0, id);
    assert!(!stored[0].1.contains("ryvr_pat_"), "a key waits in plain text");
    Ok(())
}

// 10. API keys.

#[laravel::test]
async fn keys_are_shown_once(app: Application) -> laravel::Result<()> {
    let analyst = member(Role::Analyst, "bo@example.com").await?;
    let admin = member(Role::Admin, "ada@example.com").await?;
    let site = sites::add("Site", "example.com", "UTC").await?;
    let mut browser = Browser::signed_in(&app, &analyst).await;
    for (change, field, message) in [
        (json!({"name": ""}), "name", "The name field is required."),
        (json!({"type": "other"}), "type", "The selected type is not valid."),
        (json!({"scopes": []}), "scopes", "Choose at least one permission."),
        (
            json!({"scopes": ["embed:mint"]}),
            "scopes",
            "Choose at least one permission.",
        ),
        (
            json!({"project_ids": ["nope"]}),
            "project_ids",
            "One of the chosen sites does not exist.",
        ),
        (
            json!({"expires_in_days": 31}),
            "expires_in_days",
            "Choose when the key expires.",
        ),
    ] {
        let mut body = json!({"name": "a", "type": "pat", "scopes": ["analytics:read"]});
        for (key, value) in change.as_object().unwrap() {
            body[key] = value.clone();
        }
        browser
            .post("/workspace/api-keys", body)
            .await
            .assert_invalid_messages(&[(field, message)]);
    }
    let org = json!({"name": "a", "type": "org", "scopes": ["analytics:read"]});
    browser
        .post("/workspace/api-keys", org.clone())
        .await
        .assert_forbidden();
    browser
        .post(
            "/workspace/api-keys",
            json!({"name": "mine", "type": "pat", "scopes": ["analytics:read"], "project_ids": [site.id, site.id], "expires_in_days": 90}),
        )
        .await
        .assert_status(303);
    let page = browser.page("/workspace/api-keys").await;
    let token = page["props"]["once"]["newToken"].as_str().unwrap().to_owned();
    assert!(token.starts_with("ryvr_pat_") && token.len() == 49);
    let key = &page["props"]["keys"][0];
    assert_eq!(key["preview"], format!("ryvr_pat_…{}", &token[45..]));
    assert_eq!(key["projects"], json!([site.id]));
    assert_eq!(key["owner"], "bo");
    assert_eq!((&key["mine"], &key["revocable"]), (&json!(true), &json!(true)));
    assert_eq!(page["props"]["scopes"], json!(["analytics:read"]));
    assert!(page["props"]["apiUrl"].as_str().unwrap().ends_with("/api/v1"));
    let page = browser.page("/workspace/api-keys").await;
    assert_eq!(page["props"]["once"], json!({}), "the key is shown twice");

    let hash: Option<String> = db::query!("SELECT token_hash FROM api_keys").scalar().await?;
    assert_eq!(hash, Some(hex::encode(sha2::Sha256::digest(&token))));
    let all: Vec<(String, String, String)> = db::query!("SELECT name, last_four, scopes FROM api_keys")
        .select_as()
        .await?;
    assert!(!format!("{all:?}").contains(&token));

    // People see their own keys; admins see every key and make ones for the install.
    let mut boss = Browser::signed_in(&app, &admin).await;
    boss.post("/workspace/api-keys", org).await.assert_status(303);
    assert_eq!(
        browser.page("/workspace/api-keys").await["props"]["keys"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let page = boss.page("/workspace/api-keys").await;
    let listed = page["props"]["keys"].as_array().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!((&listed[0]["type"], &listed[0]["owner"]), (&json!("org"), &json!("")));
    let remove = |key: &Value| format!("/workspace/api-keys/{}", key["id"].as_str().unwrap());
    browser
        .send(Method::DELETE, &remove(&listed[0]), json!({}))
        .await
        .assert_not_found();
    boss.send(Method::DELETE, &remove(&listed[1]), json!({}))
        .await
        .assert_status(303);
    assert!(keys::find(&token).await?.is_none(), "a revoked key works");
    Ok(())
}

#[laravel::test(app = with_hooks)]
async fn keys_do_no_more_than_they_may(app: Application) -> laravel::Result<()> {
    app.freeze_time();
    let ada = member(Role::Owner, "ada@example.com").await?;
    member(Role::Owner, "bo@example.com").await?;
    let key = |user_id: Option<i64>, scope: &str| ApiKey {
        name: "a key".into(),
        user_id,
        scopes: vec![scope.into()],
        ..ApiKey::default()
    };
    let call = async |path: &str, token: &str| app.get(path).token(token).await.status().as_u16();
    let now = laravel::now().timestamp().as_second();

    let install = keys::add(&key(None, SCOPE_READ)).await?;
    let own = keys::add(&key(Some(ada.id), SCOPE_READ)).await?;
    let mint = keys::add(&key(Some(ada.id), SCOPE_EMBED)).await?;
    let expired = keys::add(&ApiKey {
        expires_at: Some(now),
        ..key(None, SCOPE_READ)
    })
    .await?;
    let limited = keys::add(&ApiKey {
        site_ids: Some(vec!["s1".into()]),
        ..key(None, SCOPE_READ)
    })
    .await?;
    let limited = keys::find(&limited).await?.or_abort(500)?;
    assert!(limited.covers("s1") && !limited.covers("s2"));

    app.get("/test/read")
        .token(&install)
        .await
        .assert_ok()
        .assert_see("a key");
    assert_eq!(call("/test/read", &own).await, 200);
    for token in [
        "",
        "ryvr_org_x",
        &expired,
        &format!("{install}x"),
        &install.replace("org", "pat"),
    ] {
        app.get("/test/read")
            .token(token)
            .await
            .assert_unauthorized()
            .assert_header("www-authenticate", "Bearer realm=\"ryvr\"");
    }
    app.get("/test/read").await.assert_unauthorized().assert_see("API key");
    app.get("/test/read")
        .token(&mint)
        .await
        .assert_forbidden()
        .assert_see("This key is missing the analytics:read permission.");
    for status in [200, 200, 429] {
        assert_eq!(call("/test/embed", &mint).await, status);
    }
    let used = count("SELECT max(last_used_at) FROM api_keys").await?;
    assert_eq!(used, now);

    // A personal key follows its owner's role.
    app.travel(2.minutes());
    let roles = [
        (Role::Admin, 200, 200),
        (Role::Analyst, 200, 403),
        (Role::Viewer, 403, 403),
    ];
    for (role, read, embed) in roles {
        db::query!("UPDATE users SET role = {role} WHERE id = {ada.id}")
            .update()
            .await?;
        assert_eq!(call("/test/read", &own).await, read, "{role:?}");
        assert_eq!(call("/test/embed", &mint).await, embed, "{role:?}");
    }
    app.get("/test/read")
        .token(&own)
        .await
        .assert_see("The owner of this key may no longer use the API.");
    db::query!("DELETE FROM users WHERE id = {ada.id}").delete().await?;
    assert_eq!(call("/test/read", &own).await, 401, "a key outlived its owner");
    assert_eq!(call("/test/read", &install).await, 200);
    Ok(())
}

// Registration.

#[laravel::test]
async fn the_first_account_is_checked(app: Application) -> laravel::Result<()> {
    let mut browser = Browser::new(&app);
    assert_eq!(browser.page("/register").await["props"]["registrationOpen"], true);
    browser
        .post(
            "/register",
            json!({"name": "", "email": "nope", "password": "short", "password_confirmation": "x"}),
        )
        .await
        .assert_invalid_messages(&[
            ("name", "The name field is required."),
            ("email", "Enter a valid email address."),
            ("password", "The password must be at least 12 characters."),
        ]);
    let long = "é".repeat(37);
    browser
        .post(
            "/register",
            json!({"name": "Ada", "email": "ada@example.com", "password": long, "password_confirmation": long}),
        )
        .await
        .assert_invalid_messages(&[("password", "The password must not be longer than 72 bytes.")]);
    browser
        .post("/register", account("Ada@Example.com"))
        .await
        .assert_redirect_to("/sites");
    assert!(browser.is_signed_in().await);
    browser.get("/settings/security").await.assert_ok();
    browser.get("/settings/appearance").await.assert_ok();
    browser.get("/login").await.assert_redirect_to("/sites");
    Browser::new(&app)
        .post("/register", account("eve@example.com"))
        .await
        .assert_invalid_messages(&[("email", "Sign-ups are closed. Ask an admin for an invitation.")]);
    Ok(())
}

#[laravel::test(app = mailing)]
async fn invitations_are_mailed(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let owner = member(Role::Owner, "ada@example.com").await?;
    app.post("/workspace/members/invite")
        .acting_as(&owner)
        .form([("email", "bo@example.com"), ("role", "viewer")])
        .await
        .assert_status(303);
    mail.assert_sent_where::<Message>(|sent| {
        sent.has_to("bo@example.com")
            && sent.subject() == "You are invited to RYVR"
            && sent
                .text()
                .is_some_and(|text| text.contains("https://analytics.example.com/invitations/"))
    });
    Ok(())
}

// Email over SMTP.

mod smtp {
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, LazyLock, Mutex};
    use std::time::Duration;

    use app::domains::identity::{Role, User};
    use laravel::mail::{self, Message};
    use laravel::testing::prelude::*;

    /// A mail server without TLS that takes every message, and keeps what it heard.
    struct MailServer {
        port: u16,
        heard: Arc<Mutex<Vec<String>>>,
    }

    impl MailServer {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let heard = Arc::new(Mutex::new(Vec::new()));
            let kept = heard.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let kept = kept.clone();
                    std::thread::spawn(move || {
                        let transcript = converse(stream);
                        kept.lock().unwrap().push(transcript);
                    });
                }
            });
            Self { port, heard }
        }

        /// Waits for a conversation that mentions something.
        async fn heard(&self, needle: &str) -> String {
            for _ in 0..250 {
                let found = self.heard.lock().unwrap().iter().find(|t| t.contains(needle)).cloned();
                if let Some(transcript) = found {
                    return transcript;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("the mail server never heard {needle}");
        }
    }

    fn converse(stream: TcpStream) -> String {
        let mut out = stream.try_clone().unwrap();
        let mut say = move |text: &str| {
            let _ = out.write_all(text.as_bytes());
        };
        let mut lines = BufReader::new(stream);
        let (mut heard, mut line, mut data) = (String::new(), String::new(), false);
        say("220 mail.test ESMTP\r\n");
        while lines.read_line(&mut line).unwrap_or(0) > 0 {
            heard.push_str(&line);
            let command = line.to_ascii_uppercase();
            if data {
                if line == ".\r\n" {
                    data = false;
                    say("250 queued\r\n");
                }
            } else if command.starts_with("EHLO") {
                say("250-mail.test\r\n250 8BITMIME\r\n");
            } else if command.starts_with("DATA") {
                data = true;
                say("354 go on\r\n");
            } else if command.starts_with("QUIT") {
                say("221 bye\r\n");
                break;
            } else if command.starts_with("AUTH") || command.starts_with("STARTTLS") {
                say("502 not here\r\n");
            } else {
                say("250 ok\r\n");
            }
            line.clear();
        }
        heard
    }

    static OPEN: LazyLock<MailServer> = LazyLock::new(MailServer::start);
    static PLAIN: LazyLock<MailServer> = LazyLock::new(MailServer::start);

    fn with_server(address: String, from: &str) -> Application {
        app::testing::configure()
            .with_envs([
                ("RYVR_SMTP_URL", address),
                ("RYVR_MAIL_FROM", from.to_owned()),
                ("APP_URL", "https://analytics.example.com".to_owned()),
            ])
            .create()
    }

    fn sending() -> Application {
        with_server(format!("smtp://127.0.0.1:{}", OPEN.port), "RYVR <ryvr@example.com>")
    }

    fn with_a_password() -> Application {
        with_server(
            format!("smtp://ada:s3cret@127.0.0.1:{}", PLAIN.port),
            "ryvr@example.com",
        )
    }

    fn without_a_sender() -> Application {
        with_server(format!("smtp://127.0.0.1:{}", OPEN.port), "not an address")
    }

    #[laravel::test(app = sending)]
    async fn email_goes_out_over_smtp(app: Application) -> laravel::Result<()> {
        mail::to("ada@smtp.test")
            .send(Message::new().subject("Hello there").text("Line one\nLine two\n"))
            .await?;
        let heard = OPEN.heard("ada@smtp.test").await;
        for part in [
            "MAIL FROM:<ryvr@example.com>",
            "RCPT TO:<ada@smtp.test>",
            "From: RYVR <ryvr@example.com>",
            "Subject: Hello there",
            "Line one\r\nLine two",
        ] {
            assert!(heard.contains(part), "{part} is missing from {heard}");
        }
        assert!(!heard.contains("AUTH"));

        // Reset links go out by email instead of being shown.
        User::factory()
            .state(|user, _| user.role(Role::Viewer).email("bo@smtp.test".to_owned()))
            .create()
            .await?;
        app.get("/forgot-password").await.assert_ok();
        app.post("/forgot-password")
            .form([("email", "bo@smtp.test")])
            .await
            .assert_status(303);
        let heard = OPEN.heard("RCPT TO:<bo@smtp.test>").await;
        assert!(
            heard.contains("Subject: Reset your RYVR password")
                && heard.contains("https://analytics.example.com/reset-password/"),
            "{heard}"
        );
        Ok(())
    }

    #[laravel::test(app = with_a_password)]
    async fn a_password_only_travels_over_tls(_app: Application) -> laravel::Result<()> {
        let sent = mail::to("cy@smtp.test")
            .send(Message::new().subject("Hello").text("Hello"))
            .await;
        let error = sent.err().map(|error| error.to_string()).unwrap_or_default();
        assert!(!error.is_empty(), "the email went out without TLS");
        assert!(!error.contains("s3cret") && !error.contains("cy@smtp.test"), "{error}");
        let heard = PLAIN.heard("EHLO").await;
        // The password, in the form AUTH PLAIN sends it.
        for secret in ["AUTH", "s3cret", "AGFkYQBzM2NyZXQ=", "MAIL FROM"] {
            assert!(!heard.contains(secret), "{secret} in {heard}");
        }
        Ok(())
    }

    #[laravel::test(app = without_a_sender)]
    async fn without_a_sender_links_stay_in_the_app(app: Application) -> laravel::Result<()> {
        assert_ne!(laravel::config().mail.default, "smtp");
        app.get("/forgot-password").await.assert_not_found();
        Ok(())
    }
}

// Passkeys.

mod passkeys {
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use laravel::http::Method;
    use laravel::testing::TestResponse;
    use laravel::testing::prelude::*;
    use p256::ecdsa::signature::Signer;
    use p256::ecdsa::{Signature, SigningKey};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};

    use super::{Browser, member, page_of, secure};
    use app::domains::identity::Role;

    const ORIGIN: &str = "https://analytics.example.com";
    const PARTY: &str = "analytics.example.com";

    fn at_address() -> Application {
        app::testing::configure().with_env("APP_URL", ORIGIN).create()
    }

    fn b64(bytes: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(bytes)
    }

    /// CBOR, as much as an authenticator's answer needs.
    fn text(value: &str) -> Vec<u8> {
        [vec![0x60 | value.len() as u8], value.as_bytes().to_vec()].concat()
    }

    fn bytes(value: &[u8]) -> Vec<u8> {
        let head = match value.len() {
            n if n < 24 => vec![0x40 | n as u8],
            n if n < 256 => vec![0x58, n as u8],
            n => [vec![0x59], (n as u16).to_be_bytes().to_vec()].concat(),
        };
        [head, value.to_vec()].concat()
    }

    fn client_data(kind: &str, options: &Value) -> Vec<u8> {
        let challenge = options["challenge"].as_str().unwrap_or_default();
        json!({"type": kind, "challenge": challenge, "origin": ORIGIN, "crossOrigin": false})
            .to_string()
            .into_bytes()
    }

    /// A software authenticator with one ES256 key, as a browser would drive it.
    struct Authenticator {
        key: SigningKey,
        id: Vec<u8>,
        counter: u32,
        handle: Vec<u8>,
    }

    impl Authenticator {
        fn new(seed: u8) -> Self {
            Self {
                key: SigningKey::from_slice(&[seed; 32]).unwrap(),
                id: vec![seed; 16],
                counter: 0,
                handle: Vec::new(),
            }
        }

        fn register(&mut self, options: &Value) -> Value {
            self.handle = URL_SAFE_NO_PAD
                .decode(options["user"]["id"].as_str().unwrap_or_default())
                .unwrap();
            let point = self.key.verifying_key().to_sec1_point(false);
            let xy = point.as_bytes();
            let mut public = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21];
            public.extend(bytes(&xy[1..33]));
            public.push(0x22);
            public.extend(bytes(&xy[33..65]));
            let mut data = Sha256::digest(PARTY).to_vec();
            // Present, verified, with a credential.
            data.push(0x45);
            data.extend(self.counter.to_be_bytes());
            data.extend([0; 16]);
            data.extend((self.id.len() as u16).to_be_bytes());
            data.extend(&self.id);
            data.extend(public);
            let mut object = vec![0xa3];
            for part in [
                text("fmt"),
                text("none"),
                text("attStmt"),
                vec![0xa0],
                text("authData"),
                bytes(&data),
            ] {
                object.extend(part);
            }
            json!({
                "id": b64(&self.id), "rawId": b64(&self.id), "type": "public-key",
                "response": {"attestationObject": b64(&object), "clientDataJSON": b64(&client_data("webauthn.create", options))},
                "clientExtensionResults": {},
            })
        }

        fn sign(&mut self, options: &Value) -> Value {
            self.counter += 1;
            let mut data = Sha256::digest(PARTY).to_vec();
            data.push(0x05);
            data.extend(self.counter.to_be_bytes());
            let client = client_data("webauthn.get", options);
            let signed = [data.clone(), Sha256::digest(&client).to_vec()].concat();
            let signature: Signature = self.key.sign(&signed);
            json!({
                "id": b64(&self.id), "rawId": b64(&self.id), "type": "public-key",
                "response": {
                    "authenticatorData": b64(&data), "clientDataJSON": b64(&client),
                    "signature": b64(signature.to_der().as_bytes()), "userHandle": b64(&self.handle),
                },
                "clientExtensionResults": {},
            })
        }
    }

    async fn options(browser: &mut Browser, path: &str) -> Value {
        let response = browser.get(path).await;
        response.assert_ok();
        response.json()["options"].clone()
    }

    /// Adds a passkey the way the security page does.
    async fn add<'a>(browser: &'a mut Browser, key: &mut Authenticator, name: &str) -> &'a TestResponse {
        let options = options(browser, "/user/passkeys/options").await;
        let credential = key.register(&options);
        answer(
            browser,
            "/user/passkeys",
            json!({"name": name, "credential": credential}),
        )
        .await
    }

    async fn answer<'a>(browser: &'a mut Browser, path: &str, body: Value) -> &'a TestResponse {
        let request = browser
            .request(Method::POST, path)
            .header("accept", "application/json")
            .header("content-type", "application/json")
            .body(body.to_string());
        browser.keep(request).await
    }

    fn last(browser: &Browser) -> &TestResponse {
        browser.seen.last().unwrap()
    }

    /// Signs in with a passkey, in a browser of its own.
    async fn sign_in(app: &Application, key: &mut Authenticator) -> Browser {
        let mut guest = Browser::new(app);
        let challenge = options(&mut guest, "/passkeys/login/options").await;
        let credential = key.sign(&challenge);
        answer(&mut guest, "/passkeys/login", json!({ "credential": credential })).await;
        guest
    }

    #[laravel::test(app = at_address)]
    async fn passkeys_are_added_listed_and_removed(app: Application) -> laravel::Result<()> {
        let ada = member(Role::Owner, "ada@example.com").await?;
        let mut browser = Browser::signed_in(&app, &ada).await;
        let page = browser.page("/settings/security").await;
        assert_eq!(page["props"]["canManagePasskeys"], true);
        assert_eq!(page["props"]["passkeys"], json!([]));

        let created = options(&mut browser, "/user/passkeys/options").await;
        assert_eq!(created["rp"]["id"], PARTY);
        assert_eq!(created["authenticatorSelection"]["residentKey"], "required");
        assert_eq!(created["authenticatorSelection"]["userVerification"], "required");

        let mut key = Authenticator::new(7);
        let added = add(&mut browser, &mut key, "Laptop").await;
        added.assert_ok();
        assert_eq!(added.json(), json!({"ok": true}));
        let page = browser.page("/settings/security").await;
        let listed = &page["props"]["passkeys"][0];
        assert_eq!(listed["name"], "Laptop");
        assert_eq!(listed["created_at_diff"], "just now");
        assert!(listed["last_used_at_diff"].is_null());

        // The same key again is refused, and the browser is told not to offer it.
        let again = options(&mut browser, "/user/passkeys/options").await;
        assert_eq!(again["excludeCredentials"][0]["id"], b64(&key.id));
        add(&mut browser, &mut key, "Laptop again").await.assert_status(422);
        add(&mut browser, &mut Authenticator::new(8), " ")
            .await
            .assert_invalid(&["name"]);
        // An answer works once.
        let copy = key.register(&created);
        answer(
            &mut browser,
            "/user/passkeys",
            json!({"name": "Copy", "credential": copy}),
        )
        .await
        .assert_status(422);

        let bo = member(Role::Owner, "bo@example.com").await?;
        let mut other = Browser::signed_in(&app, &bo).await;
        let id = listed["id"].as_i64().unwrap_or_default();
        other
            .send(Method::DELETE, &format!("/user/passkeys/{id}"), json!({}))
            .await
            .assert_not_found();
        browser
            .send(Method::DELETE, &format!("/user/passkeys/{id}"), json!({}))
            .await
            .assert_status(303);
        assert_eq!(browser.page("/settings/security").await["props"]["passkeys"], json!([]));
        Ok(())
    }

    #[laravel::test(app = at_address)]
    async fn a_passkey_signs_in_and_confirms(app: Application) -> laravel::Result<()> {
        app.freeze_time();
        let ada = member(Role::Owner, "ada@example.com").await?;
        let mut browser = Browser::signed_in(&app, &ada).await;
        let mut key = Authenticator::new(7);
        add(&mut browser, &mut key, "Laptop").await.assert_ok();
        // A passkey needs no second factor.
        secure(&ada).await?;

        let mut guest = sign_in(&app, &mut key).await;
        last(&guest).assert_ok();
        assert_eq!(last(&guest).json(), json!({"redirect": "/sites"}));
        assert!(guest.is_signed_in().await);
        let page = browser.page("/settings/security").await;
        assert_eq!(page["props"]["passkeys"][0]["last_used_at_diff"], "just now");

        app.travel(4.hours());
        guest
            .get("/settings/security")
            .await
            .assert_redirect_to("/user/confirm-password");
        let challenge = options(&mut guest, "/passkeys/confirm/options").await;
        let credential = key.sign(&challenge);
        let confirmed = answer(&mut guest, "/passkeys/confirm", json!({ "credential": credential })).await;
        confirmed.assert_ok();
        assert_eq!(confirmed.json(), json!({"redirect": "/settings/security"}));
        guest.get("/settings/security").await.assert_ok();

        // Someone else's passkey confirms nothing.
        let bo = member(Role::Owner, "bo@example.com").await?;
        let mut theirs = Browser::signed_in(&app, &bo).await;
        let mut their_key = Authenticator::new(9);
        add(&mut theirs, &mut their_key, "Phone").await.assert_ok();
        app.travel(4.hours());
        let challenge = options(&mut guest, "/passkeys/confirm/options").await;
        let credential = their_key.sign(&challenge);
        answer(&mut guest, "/passkeys/confirm", json!({ "credential": credential }))
            .await
            .assert_status(422);
        guest
            .get("/settings/security")
            .await
            .assert_redirect_to("/user/confirm-password");
        Ok(())
    }

    #[laravel::test(app = at_address)]
    async fn a_counter_that_goes_backwards_is_refused(app: Application) -> laravel::Result<()> {
        let ada = member(Role::Owner, "ada@example.com").await?;
        let mut browser = Browser::signed_in(&app, &ada).await;
        let mut key = Authenticator::new(7);
        add(&mut browser, &mut key, "Laptop").await.assert_ok();
        last(&sign_in(&app, &mut key).await).assert_ok();
        last(&sign_in(&app, &mut key).await).assert_ok();

        // A copy of the key, which has not counted the last two sign-ins.
        key.counter = 0;
        let mut guest = sign_in(&app, &mut key).await;
        last(&guest).assert_status(422);
        assert_eq!(last(&guest).json()["message"], "The passkey could not be verified.");
        assert!(!guest.is_signed_in().await);
        key.counter = 1;
        last(&sign_in(&app, &mut key).await).assert_status(422);
        last(&sign_in(&app, &mut key).await).assert_ok();
        Ok(())
    }

    #[laravel::test(app = at_address)]
    async fn only_a_fresh_answer_from_the_right_key_signs_in(app: Application) -> laravel::Result<()> {
        app.freeze_time();
        let ada = member(Role::Owner, "ada@example.com").await?;
        let mut browser = Browser::signed_in(&app, &ada).await;
        let mut key = Authenticator::new(7);
        add(&mut browser, &mut key, "Laptop").await.assert_ok();

        // Without a challenge, or answering it twice.
        let mut guest = Browser::new(&app);
        let stray = key.sign(&json!({"challenge": "AAAA"}));
        answer(&mut guest, "/passkeys/login", json!({ "credential": stray }))
            .await
            .assert_status(422);
        let challenge = options(&mut guest, "/passkeys/login/options").await;
        let credential = key.sign(&challenge);
        answer(
            &mut guest,
            "/passkeys/login",
            json!({ "credential": credential.clone() }),
        )
        .await
        .assert_ok();
        let mut late = Browser::new(&app);
        options(&mut late, "/passkeys/login/options").await;
        answer(&mut late, "/passkeys/login", json!({ "credential": credential }))
            .await
            .assert_status(422);

        // An answer for another challenge, after its time, or naming another account.
        let mut guest = Browser::new(&app);
        let challenge = options(&mut guest, "/passkeys/login/options").await;
        app.travel(6.minutes());
        let credential = key.sign(&challenge);
        answer(&mut guest, "/passkeys/login", json!({ "credential": credential }))
            .await
            .assert_status(422);
        let challenge = options(&mut guest, "/passkeys/login/options").await;
        let real = key.handle.clone();
        key.handle = b"someone else".to_vec();
        let credential = key.sign(&challenge);
        key.handle = real;
        answer(&mut guest, "/passkeys/login", json!({ "credential": credential }))
            .await
            .assert_status(422);
        // Unreadable answers leave the challenge; an unknown key uses it up.
        let challenge = options(&mut guest, "/passkeys/login/options").await;
        answer(&mut guest, "/passkeys/login", json!({ "credential": {"id": "x"} }))
            .await
            .assert_status(422);
        answer(&mut guest, "/passkeys/login", json!({}))
            .await
            .assert_status(400);
        let mut stranger = Authenticator::new(8);
        stranger.handle = key.handle.clone();
        let credential = stranger.sign(&challenge);
        answer(&mut guest, "/passkeys/login", json!({ "credential": credential }))
            .await
            .assert_status(422);
        assert!(!guest.is_signed_in().await);
        let page = page_of(guest.get("/login").await);
        assert_eq!(page["component"], "auth/Login");
        Ok(())
    }
}
