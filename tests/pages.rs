use app::domains::identity::{Role, User};
use laravel::testing::prelude::*;

#[laravel::test]
async fn an_empty_install_asks_for_the_first_account(app: Application) {
    app.get("/login").await.assert_redirect_to("/register");
    app.get("/register")
        .await
        .assert_ok()
        .assert_header_contains("content-security-policy", "frame-ancestors 'none'");
}

#[laravel::test]
async fn pages_carry_the_product_name_before_scripts_run(app: Application) {
    app.get("/register")
        .await
        .assert_ok()
        .assert_see_html(r#"<title data-inertia="title">RYVR</title>"#);
}

#[laravel::test]
async fn only_the_first_visitor_can_claim_an_install(app: Application) -> laravel::Result<()> {
    let account = |email: &'static str| {
        [
            ("name", "Ada"),
            ("email", email),
            ("password", "a long enough password"),
            ("password_confirmation", "a long enough password"),
        ]
    };

    app.post("/register")
        .form(account("Ada@Example.com"))
        .await
        .assert_redirect_to("/sites");
    let owner = User::query().first_or_fail().await?;
    assert_eq!(owner.email, "ada@example.com");
    assert_eq!(owner.role, Role::Owner);

    app.post("/register")
        .form(account("eve@example.com"))
        .await
        .assert_invalid(&["email"]);
    app.assert_database_count("users", 1).await;

    Ok(())
}

#[laravel::test]
async fn guests_must_sign_in(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.get("/sites").await.assert_redirect_to("/login");
    app.post("/login")
        .form([("email", user.email.as_str()), ("password", "wrong")])
        .await
        .assert_invalid(&["email"]);
    app.post("/login")
        .form([("email", user.email.as_str()), ("password", "a long enough password")])
        .await
        .assert_redirect_to("/sites");

    Ok(())
}

#[laravel::test]
async fn guessing_is_limited(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    for _ in 0..5 {
        app.post("/login")
            .form([("email", user.email.as_str()), ("password", "wrong")])
            .await;
    }
    app.post("/login")
        .form([("email", user.email.as_str()), ("password", "a long enough password")])
        .await
        .assert_invalid_messages(&[("email", "Too many sign-in attempts.")]);

    Ok(())
}

#[laravel::test]
async fn the_tracker_is_served_to_any_site(app: Application) {
    app.get("/r.js")
        .await
        .assert_ok()
        .assert_header("access-control-allow-origin", "*");
}
