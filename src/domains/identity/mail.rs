use laravel::config::mail::MailerConfig;
use laravel::mail::{self, Message};
use laravel::task;

use super::User;
use crate::platform::lang;

/// Without a mailer, links are shown instead. The log is not a mailer: addresses and tokens do not
/// belong in it.
pub(super) fn enabled() -> bool {
    let config = &laravel::config().mail;
    !matches!(config.mailers.get(&config.default), None | Some(MailerConfig::Log))
}

pub(super) async fn send(to: &str, subject: &str, body: String) -> laravel::Result<()> {
    let subject = subject.split_whitespace().collect::<Vec<_>>().join(" ");
    // A provider's answer may repeat the address, so it is not passed on.
    mail::to(to)
        .send(Message::new().subject(subject).text(body))
        .await
        .map_err(|_| laravel::Error::msg("An account email was not sent"))?;
    Ok(())
}

/// Sends in the background, so the answer does not wait for the mail server.
pub(super) fn notify(to: String, subject: String, body: String) -> laravel::Result<()> {
    task::background(async move { send(&to, &subject, body).await })
}

/// The language of mail to someone: their own choice, or the request's.
pub(super) fn locale_of(user: &User) -> &'static str {
    user.locale
        .as_deref()
        .and_then(lang::supported)
        .unwrap_or_else(lang::current)
}

/// Links in email do not depend on what a request claims.
pub(super) fn base_url() -> String {
    laravel::config().app.url.trim_end_matches('/').to_owned()
}
