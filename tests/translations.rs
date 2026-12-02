//! Every text in the code has an English entry, every language has the same texts with the same
//! placeholders, and pages come in the language a person chose or their browser asks for.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use app::domains::identity::User;
use app::platform::lang;
use laravel::db;
use laravel::http::Method;
use laravel::testing::{TestResponse, prelude::*};
use regex::Regex;
use serde_json::Value;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn files(dir: &str, extensions: &[&str]) -> Vec<PathBuf> {
    fn walk(dir: &Path, extensions: &[&str], found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, extensions, found);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| extensions.contains(&e))
            {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(&Path::new(ROOT).join(dir), extensions, &mut found);
    found
}

/// Undoes the escapes of a string literal.
fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, c == '\\') {
            (_, true) => match chars.next() {
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            },
            (c, false) => out.push(c),
        }
    }
    out
}

/// The texts the code translates: the first argument of `t`, `tr`, `t_in` and `translatable`, and
/// both texts of `plural`. Tests are left out.
fn keys_in_code() -> BTreeSet<String> {
    let js = r#"('(?:\\.|[^'\\])*'|"(?:\\.|[^"\\])*")"#;
    let call = Regex::new(&format!(r"(?:^|[^\w.$])(?:t|translatable)\(\s*{js}")).unwrap();
    let plural = Regex::new(&format!(r#"(?:^|[^\w.$])plural\([^'"]*?{js}\s*,\s*{js}"#)).unwrap();
    let rust = Regex::new(r#"(?:^|[^\w.])(?:(?:t|tr|translatable)\(|t_in\(\s*\w+\s*,)\s*"((?:\\.|[^"\\])*)""#).unwrap();
    let mut keys = BTreeSet::new();
    for path in files("resources/js", &["vue", "ts"]) {
        if path.to_string_lossy().ends_with(".test.ts") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let literal = |quoted: &str| unescape(&quoted[1..quoted.len() - 1]);
        keys.extend(call.captures_iter(&source).map(|c| literal(&c[1])));
        for c in plural.captures_iter(&source) {
            keys.extend([literal(&c[1]), literal(&c[2])]);
        }
    }
    for path in files("src", &["rs"]) {
        let source = std::fs::read_to_string(&path).unwrap();
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        keys.extend(rust.captures_iter(code).map(|c| unescape(&c[1])));
    }
    keys
}

fn shipped(locale: &str) -> BTreeMap<String, String> {
    let path = Path::new(ROOT).join("lang").join(format!("{locale}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn placeholders(text: &str) -> Vec<String> {
    let found = Regex::new(r":[A-Za-z_]+").unwrap();
    let mut names: Vec<_> = found.find_iter(text).map(|m| m.as_str().to_owned()).collect();
    names.sort();
    names
}

#[test]
fn every_text_in_the_code_is_in_english() {
    let english = shipped("en");
    let used = keys_in_code();
    assert!(used.len() > 300, "the scan found only {} texts", used.len());
    let missing: Vec<_> = used.iter().filter(|key| !english.contains_key(*key)).collect();
    assert!(missing.is_empty(), "missing from lang/en.json: {missing:#?}");
    let unused: Vec<_> = english.keys().filter(|key| !used.contains(*key)).collect();
    assert!(unused.is_empty(), "not used in the code: {unused:#?}");
    for (key, value) in &english {
        assert_eq!(key, value, "English is the key itself");
    }
}

#[test]
fn every_language_has_the_same_texts_and_placeholders() {
    let english = shipped("en");
    let locales: Vec<_> = lang::locales().collect();
    assert_eq!(locales, ["en", "fr", "de", "es"]);
    for locale in &locales[1..] {
        let translated = shipped(locale);
        let keys = |map: &BTreeMap<String, String>| map.keys().cloned().collect::<Vec<_>>();
        assert_eq!(
            keys(&translated),
            keys(&english),
            "{locale} has other texts than English"
        );
        for (key, value) in &translated {
            assert!(!value.trim().is_empty(), "{locale}: {key} is empty");
            assert_eq!(placeholders(value), placeholders(key), "{locale}: {key}");
        }
    }
    // The files are compiled in, so the shipped strings are these.
    assert_eq!(lang::strings("fr").len(), english.len());
}

fn page(response: &TestResponse) -> Value {
    serde_json::to_value(response.assert_inertia().page()).unwrap()
}

async fn owner() -> laravel::Result<User> {
    User::factory().create().await
}

#[laravel::test]
async fn a_page_follows_the_browser(app: Application) -> laravel::Result<()> {
    owner().await?;
    let french = app
        .get("/login")
        .header("accept-language", "pt-BR, fr-CA;q=0.9, en;q=0.5")
        .await;
    french.assert_ok().assert_see_html(r#"<html lang="fr">"#);
    let props = &page(&french)["props"];
    assert_eq!(props["locale"], "fr");
    assert_eq!(props["strings"]["Log in"], "Se connecter");

    let unknown = app.get("/login").header("accept-language", "pt-BR").await;
    assert_eq!(page(&unknown)["props"]["locale"], "en");

    // Messages from the server follow it too.
    app.post("/login")
        .header("accept-language", "fr")
        .form([("email", "nobody@example.com"), ("password", "wrong password")])
        .await
        .assert_invalid_messages(&[("email", "Ces identifiants ne correspondent à aucun compte.")]);
    Ok(())
}

#[laravel::test]
async fn a_person_who_picked_french_gets_french(app: Application) -> laravel::Result<()> {
    let user = owner().await?;
    db::query!("UPDATE users SET locale = 'fr' WHERE id = {user.id}")
        .update()
        .await?;
    let user = User::find_or_fail(user.id).await?;
    let response = app
        .get("/settings/profile")
        .acting_as(&user)
        .header("accept-language", "de")
        .await;
    response.assert_ok().assert_see_html(r#"<html lang="fr">"#);
    let props = &page(&response)["props"];
    assert_eq!(props["locale"], "fr");
    assert_eq!(props["auth"]["user"]["locale"], "fr");
    assert_eq!(props["locales"], serde_json::json!(["en", "fr", "de", "es"]));
    assert_eq!(props["strings"]["Profile settings"], "Paramètres du profil");
    Ok(())
}

fn german_install() -> Application {
    app::testing::configure().with_env("APP_LOCALE", "de").create()
}

#[laravel::test(app = german_install)]
async fn the_install_default_comes_last(app: Application) -> laravel::Result<()> {
    owner().await?;
    assert_eq!(page(&app.get("/login").await)["props"]["locale"], "de");
    let spanish = app.get("/login").header("accept-language", "es").await;
    assert_eq!(page(&spanish)["props"]["locale"], "es");
    Ok(())
}

#[laravel::test]
async fn the_language_setting_is_one_of_the_shipped(app: Application) -> laravel::Result<()> {
    let user = owner().await?;
    let save = |locale: &'static str| {
        app.request(Method::PATCH, "/settings/profile")
            .acting_as(&user)
            .from("/settings/profile")
            .json(serde_json::json!({"name": user.name, "email": user.email, "locale": locale}))
    };
    for wrong in ["xx", "FR", "fr-CA", "english"] {
        save(wrong).await.assert_invalid(&["locale"]);
    }
    assert_eq!(User::find_or_fail(user.id).await?.locale, None);

    save("es").await.assert_redirect_to("/settings/profile");
    assert_eq!(User::find_or_fail(user.id).await?.locale.as_deref(), Some("es"));

    save("").await.assert_redirect_to("/settings/profile");
    assert_eq!(User::find_or_fail(user.id).await?.locale, None);
    Ok(())
}
