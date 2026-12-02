use std::sync::Arc;

use laravel::hash::{self, PasswordHash};
use laravel::task;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use super::User;
use crate::platform::lang::t;

/// Bounds how many passwords are hashed at once, so that sign-ins leave a processor to the rest.
pub struct PasswordSlots(pub Arc<Semaphore>);

impl Default for PasswordSlots {
    fn default() -> Self {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        Self(Arc::new(Semaphore::new(cores.saturating_sub(1).max(1))))
    }
}

impl PasswordSlots {
    /// The work keeps its slot until it ends, even when the visitor hangs up.
    async fn run<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static) -> laravel::Result<T> {
        let slot = self.0.clone().acquire_owned().await?;
        Ok(task::spawn(async move {
            let _slot = slot;
            work.await
        })
        .await?)
    }
}

/// Takes the same time for an unknown address, which has no user.
pub(super) async fn check(user: Option<&User>, password: String) -> laravel::Result<bool> {
    let hash = user.map(|user| user.password.clone());
    let slots = laravel::resolve::<PasswordSlots>().await?;
    slots
        .run(async move {
            match hash {
                Some(hash) => Ok(hash::check(password, hash).await),
                None => hash::make("ryvr").await.map(|_| false),
            }
        })
        .await?
}

pub(super) async fn make(password: String) -> laravel::Result<PasswordHash> {
    let slots = laravel::resolve::<PasswordSlots>().await?;
    slots.run(hash::make(password)).await?
}

/// Changes when the password does, without revealing it.
pub(super) fn fingerprint(hash: &PasswordHash) -> String {
    let mut digest = hex::encode(Sha256::digest(format!("password:{}", hash.as_str())));
    digest.truncate(16);
    digest
}

pub(super) const RULES: &str = "minlength: 12; maxlength: 72;";

/// Explains why a password is not acceptable.
pub(super) fn problem(password: &str) -> Option<String> {
    if password.chars().count() < 12 {
        Some(t("The password must be at least 12 characters."))
    } else if password.len() > hash::MAX_PASSWORD_BYTES {
        Some(t("The password must not be longer than 72 bytes."))
    } else {
        None
    }
}
