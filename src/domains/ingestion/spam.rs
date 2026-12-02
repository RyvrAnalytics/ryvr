//! Referrers that only ever send spam. The list that ships is data (`referrer-spam.txt`); an install
//! may add its own file, and keep it up to date from an address of its choice.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::SystemTime;

use chrono::{DateTime, Duration, Utc};
use laravel::http::client;
use laravel::stream::TryStreamExt;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// Far more than any list of domains needs.
const MAX_BYTES: u64 = 4 << 20;

static BUILT_IN: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| domains(include_str!("referrer-spam.txt")).collect());

/// The domains in a list: one a line, `#` starts a comment, `*.` and case are ignored. Anything
/// that is not a plain ASCII hostname is skipped, so a broken file cannot match everything.
fn domains(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(|line| line.split('#').next().unwrap_or_default().trim())
        .map(|line| line.trim_start_matches("*.").trim_matches('.'))
        .filter(|domain| {
            domain.contains('.')
                && domain.len() <= 253
                && domain
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        })
}

/// Whether the domain or one it belongs to is in the list that ships.
pub fn is_spam_referrer(domain: &str) -> bool {
    listed(&domain.to_ascii_lowercase(), |d| BUILT_IN.contains(d))
}

fn listed(domain: &str, contains: impl Fn(&str) -> bool) -> bool {
    !domain.is_empty()
        && std::iter::once(domain)
            .chain(domain.match_indices('.').map(|(i, _)| &domain[i + 1..]))
            .any(contains)
}

struct Loaded {
    stamp: (SystemTime, u64),
    domains: Arc<HashSet<String>>,
}

/// The list that ships, and the install's own file, read again when it changes.
pub struct Spam {
    path: Option<PathBuf>,
    loaded: RwLock<Option<Loaded>>,
}

impl Spam {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            loaded: RwLock::default(),
        }
    }

    pub fn is_spam(&self, domain: &str) -> bool {
        let domain = domain.to_ascii_lowercase();
        let extra = self
            .loaded
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|l| l.domains.clone());
        listed(&domain, |d| {
            BUILT_IN.contains(d) || extra.as_ref().is_some_and(|extra| extra.contains(d))
        })
    }

    pub async fn reload(&self) -> laravel::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        let file = match tokio::fs::File::open(path).await {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                *self.loaded.write().unwrap_or_else(|e| e.into_inner()) = None;
                return Ok(());
            }
            opened => opened?,
        };
        let info = file.metadata().await?;
        let stamp = (info.modified()?, info.len());
        if self
            .loaded
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|l| l.stamp == stamp)
        {
            return Ok(());
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes).await?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(too_large());
        }
        let text = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
        let domains = Arc::new(domains(&text).map(str::to_owned).collect());
        *self.loaded.write().unwrap_or_else(|e| e.into_inner()) = Some(Loaded { stamp, domains });
        Ok(())
    }
}

fn too_large() -> laravel::Error {
    laravel::Error::msg("The referrer spam list is larger than 4 MiB.")
}

/// Downloads the list again when the file is missing or over a week old.
pub async fn keep_fresh(url: &str, path: &Path, now: DateTime<Utc>) -> laravel::Result<()> {
    let modified = tokio::fs::metadata(path).await.and_then(|info| info.modified());
    if modified.is_ok_and(|at| DateTime::<Utc>::from(at) > now - Duration::days(7)) {
        return Ok(());
    }
    update(url, path).await.map(|_| ())
}

/// Downloads the list and returns how many domains it has. The file it replaces stays unless the
/// new one has at least one domain.
pub async fn update(url: &str, path: &Path) -> laravel::Result<usize> {
    let mut name = OsString::from(path.as_os_str());
    name.push(".download");
    let fresh = PathBuf::from(name);
    let result = download(url, &fresh, path).await;
    let _ = tokio::fs::remove_file(&fresh).await;
    result
}

async fn download(url: &str, fresh: &Path, path: &Path) -> laravel::Result<usize> {
    if !url.starts_with("https://") {
        return Err(laravel::Error::msg("RYVR_REFERRER_SPAM_URL must start with https://."));
    }
    let response = client::get(url).stream().await?;
    if !response.successful() {
        return Err(laravel::Error::msg(format!(
            "The referrer spam list could not be downloaded: HTTP {}.",
            response.status().as_u16()
        )));
    }
    let (mut chunks, mut bytes) = (response.chunks(), Vec::new());
    while let Some(chunk) = chunks.try_next().await? {
        if bytes.len() as u64 + chunk.len() as u64 > MAX_BYTES {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    let count = domains(&String::from_utf8_lossy(&bytes).to_ascii_lowercase()).count();
    if count == 0 {
        return Err(laravel::Error::msg("The referrer spam list has no domains."));
    }
    let mut file = tokio::fs::File::create(fresh).await?;
    file.write_all(&bytes).await?;
    file.sync_all().await?;
    tokio::fs::rename(fresh, path).await?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_that_ships_covers_subdomains_only() {
        assert!(BUILT_IN.len() > 2000);
        assert!(is_spam_referrer("semalt.com"));
        assert!(is_spam_referrer("x.Semalt.com"));
        assert!(!is_spam_referrer("notsemalt.com"));
        assert!(!is_spam_referrer("com"));
        assert!(!is_spam_referrer(""));
    }

    #[test]
    fn lists_skip_what_is_not_a_hostname() {
        let found: Vec<_> =
            domains("# spam\n*.one.example\n two.example # note\n\nexample\n*\n.\nbad host.example\n").collect();
        assert_eq!(found, ["one.example", "two.example"]);
    }

    #[tokio::test]
    async fn an_install_adds_its_own_list_and_it_is_read_again_when_it_changes() {
        let path = std::env::temp_dir().join(format!("ryvr-spam-{}.txt", rand::random::<u64>()));
        let spam = Spam::new(Some(path.clone()));
        spam.reload().await.unwrap();
        assert!(!spam.is_spam("own.example"));
        std::fs::write(&path, "own.example\n").unwrap();
        spam.reload().await.unwrap();
        assert!(spam.is_spam("www.own.example"));
        assert!(spam.is_spam("semalt.com"));
        std::fs::write(&path, "other.example\nmore.example\n").unwrap();
        spam.reload().await.unwrap();
        assert!(!spam.is_spam("own.example"));
        std::fs::remove_file(&path).unwrap();
        spam.reload().await.unwrap();
        assert!(!spam.is_spam("other.example"));
    }
}
