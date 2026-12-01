use std::{future::Future, pin::Pin};

use serde::Serialize;

pub type KeyResult<'a, T> = Pin<Box<dyn Future<Output = laravel::Result<T>> + Send + 'a>>;

#[derive(Serialize)]
pub struct SecretKey {
    pub id: String,
    pub preview: String,
}

pub trait SecretKeys: Send + Sync {
    fn secret_keys<'a>(&'a self, site_id: &'a str) -> KeyResult<'a, Vec<SecretKey>>;
    fn add_secret_key<'a>(&'a self, site_id: &'a str, replace: &'a str) -> KeyResult<'a, String>;
    fn delete_secret_key<'a>(&'a self, site_id: &'a str, id: &'a str) -> KeyResult<'a, ()>;
}

/// Ingestion integration stub. Never report that a key was issued or revoked until it was persisted.
pub struct PendingSecretKeys;

impl SecretKeys for PendingSecretKeys {
    fn secret_keys<'a>(&'a self, _: &'a str) -> KeyResult<'a, Vec<SecretKey>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn add_secret_key<'a>(&'a self, _: &'a str, _: &'a str) -> KeyResult<'a, String> {
        Box::pin(async { laravel::abort!(503, "Secret ingest keys are unavailable.") })
    }

    fn delete_secret_key<'a>(&'a self, _: &'a str, _: &'a str) -> KeyResult<'a, ()> {
        Box::pin(async { laravel::abort!(503, "Secret ingest keys are unavailable.") })
    }
}
