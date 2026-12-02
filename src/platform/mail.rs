//! Email over SMTP, for the framework's mailer. A password only travels over TLS.

use std::fmt;
use std::time::Duration;

use laravel::config::mail::MailerConfig;
use laravel::config::{Config, Env};
use laravel::mail::{Address, Email, SentMessage, Transport};
use lettre::message::header::{HeaderName, HeaderValue};
use lettre::message::{Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use percent_encoding::percent_decode_str;
use url::Url;

/// The name of the mailer and of its driver.
pub const DRIVER: &str = "smtp";

/// Why RYVR_SMTP_URL was not used. The address is left out: it holds a password.
pub struct Problem(pub &'static str);

/// A mail server, read from an address such as `smtp://user:password@host:587`.
#[derive(Clone, PartialEq, Eq)]
pub struct Server {
    host: String,
    port: u16,
    /// `smtps://`: TLS from the start. Otherwise STARTTLS.
    wrapped: bool,
    credentials: Option<(String, String)>,
}

/// Leaves the password out of logs.
impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("wrapped", &self.wrapped)
            .field("credentials", &self.credentials.as_ref().map(|_| "…"))
            .finish()
    }
}

impl Server {
    pub fn parse(address: &str) -> Option<Self> {
        let url = Url::parse(address.trim()).ok()?;
        let wrapped = match url.scheme() {
            "smtps" => true,
            "smtp" => false,
            _ => return None,
        };
        let host = url.host_str()?.trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() {
            return None;
        }
        let decode = |part: &str| {
            percent_decode_str(part)
                .decode_utf8()
                .ok()
                .map(|text| text.into_owned())
        };
        let user = decode(url.username())?;
        let password = decode(url.password().unwrap_or_default())?;
        Some(Self {
            host: host.to_owned(),
            port: url.port().unwrap_or(if wrapped { 465 } else { 587 }),
            wrapped,
            credentials: (!user.is_empty()).then_some((user, password)),
        })
    }
}

/// Makes SMTP the default mailer when RYVR_SMTP_URL and RYVR_MAIL_FROM are usable. Otherwise the
/// mailers stay as they were, and the problem is kept to be logged.
pub fn configure(config: &mut Config, env: &Env) {
    let Some(address) = env
        .get::<String>("RYVR_SMTP_URL")
        .filter(|value| !value.trim().is_empty())
    else {
        return;
    };
    let Some(server) = Server::parse(&address) else {
        config.set(Problem("RYVR_SMTP_URL must look like smtp://user:password@host:587"));
        return;
    };
    let from = env.get::<String>("RYVR_MAIL_FROM").unwrap_or_default();
    let Ok(from) = from.trim().parse::<Mailbox>() else {
        config.set(Problem(
            "RYVR_MAIL_FROM must be an address such as RYVR <analytics@example.com>",
        ));
        return;
    };
    let sender = Address::new(from.email.to_string());
    config.mail.from = match from.name {
        Some(name) => sender.with_name(name),
        None => sender,
    };
    config
        .mail
        .add_mailer(DRIVER, MailerConfig::custom(DRIVER).settings(server));
    config.mail.default = DRIVER.into();
}

pub struct Smtp {
    transport: AsyncSmtpTransport<Tokio1Executor>,
}

impl Smtp {
    pub fn new(server: &Server) -> laravel::Result<Self> {
        let tls = TlsParameters::new(server.host.clone())
            .map_err(|_| laravel::Error::msg("The mail server's name cannot be checked over TLS."))?;
        let tls = match (server.wrapped, &server.credentials) {
            (true, _) => Tls::Wrapper(tls),
            // Without STARTTLS, nothing is sent rather than the password in the clear.
            (false, Some(_)) => Tls::Required(tls),
            (false, None) => Tls::Opportunistic(tls),
        };
        let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&server.host)
            .port(server.port)
            .tls(tls)
            .timeout(Some(Duration::from_secs(30)));
        if let Some((user, password)) = &server.credentials {
            builder = builder.credentials(Credentials::new(user.clone(), password.clone()));
        }
        Ok(Self {
            transport: builder.build(),
        })
    }
}

impl Transport for Smtp {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        let (message, id) = message(email)?;
        // The server's answer may repeat an address, so only its kind is passed on.
        self.transport.send(message).await.map_err(|error| {
            let why = if error.is_permanent() {
                "refused the email"
            } else if error.is_transient() {
                "asked to try again later"
            } else if error.is_timeout() {
                "did not answer in time"
            } else if error.is_tls() {
                "could not be reached over TLS"
            } else {
                "could not be reached"
            };
            laravel::Error::msg(format!("The mail server {why}."))
        })?;
        Ok(SentMessage::new(id))
    }
}

fn mailbox(address: &Address) -> laravel::Result<Mailbox> {
    let email = address
        .email()
        .parse()
        .map_err(|_| laravel::Error::msg("An email address cannot be used over SMTP."))?;
    Ok(Mailbox::new(address.name().map(str::to_owned), email))
}

/// The message, and its id.
fn message(email: &Email) -> laravel::Result<(lettre::Message, String)> {
    if !email.attachments().is_empty() {
        return Err(laravel::Error::msg("Attachments are not sent over SMTP."));
    }
    let from = mailbox(email.from())?;
    let id = format!("<{}@{}>", email.id(), from.email.domain());
    let mut builder = lettre::Message::builder()
        .from(from)
        .subject(email.subject())
        .message_id(Some(id.clone()));
    for to in email.to() {
        builder = builder.to(mailbox(to)?);
    }
    for cc in email.cc() {
        builder = builder.cc(mailbox(cc)?);
    }
    for bcc in email.bcc() {
        builder = builder.bcc(mailbox(bcc)?);
    }
    for reply_to in email.reply_to() {
        builder = builder.reply_to(mailbox(reply_to)?);
    }
    for (name, value) in email.headers() {
        let name = HeaderName::new_from_ascii(name.clone())
            .map_err(|_| laravel::Error::msg("A header cannot be sent over SMTP."))?;
        builder = builder.raw_header(HeaderValue::new(name, value.clone()));
    }
    let built = match (email.text(), email.html()) {
        (Some(text), Some(html)) => {
            builder.multipart(MultiPart::alternative_plain_html(text.to_owned(), html.to_owned()))
        }
        (None, Some(html)) => builder.singlepart(SinglePart::html(html.to_owned())),
        (text, None) => builder.singlepart(SinglePart::plain(text.unwrap_or_default().to_owned())),
    };
    let message = built.map_err(|_| laravel::Error::msg("The email could not be put together."))?;
    Ok((message, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_and_passwords_kept_out_of_logs() {
        let server = Server::parse("smtp://user%40example.com:p%40ss@mail.example.com").unwrap();
        assert_eq!(server.port, 587);
        assert!(!server.wrapped);
        assert_eq!(
            server.credentials,
            Some(("user@example.com".to_owned(), "p@ss".to_owned()))
        );
        assert!(!format!("{server:?}").contains("p@ss"));

        let server = Server::parse("smtps://mail.example.com").unwrap();
        assert_eq!((server.port, server.wrapped, server.credentials), (465, true, None));
        assert_eq!(Server::parse("smtp://[::1]:2525").unwrap().host, "::1");
        for bad in [
            "",
            "mail.example.com",
            "http://mail.example.com",
            "smtp://",
            "smtp:///x",
        ] {
            assert_eq!(Server::parse(bad), None, "{bad}");
        }
    }
}
