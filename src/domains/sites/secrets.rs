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
