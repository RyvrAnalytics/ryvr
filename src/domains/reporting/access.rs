//! What the API needs to know about keys. The identity domain stores them.

use std::collections::HashMap;
use std::pin::Pin;

use laravel::prelude::*;
use serde_json::json;

use super::{Limiter, server_error};

pub const SCOPE_READ: &str = "analytics:read";
pub const SCOPE_EMBED: &str = "embed:mint";

/// A key that exists and has not expired.
#[derive(Clone)]
pub struct Key {
    pub id: String,
    pub scopes: Vec<String>,
    /// Without a list, the key covers every site.
    pub site_ids: Option<Vec<String>>,
    /// Whether its owner may do now what the key does: use the API and, for a key that mints embed
    /// tokens, manage embeds. Always true for a key of the install itself.
    pub owner_allowed: bool,
}

impl Key {
    pub fn has(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }

    pub fn covers(&self, site: &str) -> bool {
        self.site_ids.as_ref().is_none_or(|ids| ids.iter().any(|id| id == site))
    }
}

pub type FoundKey<'a> = Pin<Box<dyn Future<Output = laravel::Result<Option<Key>>> + Send + 'a>>;

pub trait ApiKeys: Send + Sync {
    /// The key a token opens, read again for every request.
    fn key_for<'a>(&'a self, token: &'a str) -> FoundKey<'a>;
}

/// Stands in until keys are stored: none exist.
pub struct NoKeys;

impl ApiKeys for NoKeys {
    fn key_for<'a>(&'a self, _token: &'a str) -> FoundKey<'a> {
        Box::pin(async { Ok(None) })
    }
}

/// Keys held in memory, for tests.
#[derive(Default)]
pub struct MemoryKeys(pub HashMap<String, Key>);

impl ApiKeys for MemoryKeys {
    fn key_for<'a>(&'a self, token: &'a str) -> FoundKey<'a> {
        Box::pin(async move { Ok(self.0.get(token).cloned()) })
    }
}

fn deny(status: u16, message: &str) -> Response {
    Json(json!({"message": message})).with_status(status)
}

/// The key of a request that may use `scope` now. Otherwise, the answer that says why not.
pub(crate) async fn authorize(
    request: &Request,
    scope: &str,
    limiter: &Limiter,
    per_minute: u32,
) -> std::result::Result<Key, Box<Response>> {
    let found = match request.bearer_token() {
        None => Ok(None),
        Some(token) => match laravel::resolve::<dyn ApiKeys>().await {
            Ok(keys) => keys.key_for(token).await,
            Err(error) => Err(error),
        },
    };
    let refused = match found {
        Err(error) => server_error(error),
        Ok(None) => deny(
            401,
            r#"A valid API key is required. Send it as "Authorization: Bearer <key>"."#,
        )
        .with_header("www-authenticate", r#"Bearer realm="ryvr""#),
        Ok(Some(key)) if !key.has(scope) => deny(403, &format!("This key is missing the {scope} permission.")),
        Ok(Some(key)) if !key.owner_allowed => deny(403, "The owner of this key may no longer use the API."),
        Ok(Some(key)) if !limiter.allow(key.id.clone(), per_minute) => {
            deny(429, "Too many requests. Slow down and retry in a minute.").with_header("retry-after", "60")
        }
        Ok(Some(key)) => return Ok(key),
    };
    Err(Box::new(refused))
}
