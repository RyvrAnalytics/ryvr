use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use chrono::{DateTime, Datelike, Duration, Months, Utc};
use flate2::read::GzDecoder;
use laravel::http::client;
use laravel::stream::TryStreamExt;
use maxminddb::{Reader, geoip2};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const MAX_BYTES: u64 = 512 << 20;

/// Where DB-IP publishes its free city database, licensed CC BY 4.0, once a month.
const SOURCE: &str = "https://download.db-ip.com/free/dbip-city-lite-";

#[derive(Default, Serialize, Debug, PartialEq, Eq)]
pub struct Place {
    pub country: String,
    pub region: String,
    pub city: String,
}

struct Loaded {
    stamp: (SystemTime, u64),
    reader: Arc<Reader<Vec<u8>>>,
}

pub struct Geo {
    path: Option<PathBuf>,
    loaded: RwLock<Option<Loaded>>,
}

impl Geo {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            loaded: RwLock::default(),
        }
    }

    pub async fn reload(&self) -> laravel::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        let file = match tokio::fs::File::open(path).await {
            // Not downloaded yet.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            opened => opened?,
        };
        let info = file.metadata().await?;
        let stamp = (info.modified()?, info.len());
        if self
            .loaded
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|db| db.stamp == stamp)
        {
            return Ok(());
        }
        if info.len() > MAX_BYTES {
            return Err(laravel::Error::msg("Location database is too large"));
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes).await?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(laravel::Error::msg("Location database is too large"));
        }
        let reader = Arc::new(Reader::from_source(bytes)?);
        *self.loaded.write().unwrap_or_else(|e| e.into_inner()) = Some(Loaded { stamp, reader });
        Ok(())
    }

    pub fn locate(&self, ip: IpAddr) -> Place {
        let reader = self
            .loaded
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|l| l.reader.clone());
        let Some(reader) = reader else { return Place::default() };
        let Ok(Some(city)) = reader.lookup::<geoip2::City>(ip) else {
            return Place::default();
        };
        let english = |names: Option<std::collections::BTreeMap<&str, &str>>| {
            names
                .and_then(|n| n.get("en").map(|v| (*v).to_owned()))
                .unwrap_or_default()
        };
        Place {
            country: city.country.and_then(|v| v.iso_code).unwrap_or_default().to_owned(),
            region: english(city.subdivisions.and_then(|mut v| v.pop()).and_then(|v| v.names)),
            city: english(city.city.and_then(|v| v.names)),
        }
    }
}

/// Downloads the free city database when the file is missing or over a month old.
pub async fn keep_fresh(path: &Path, now: DateTime<Utc>) -> laravel::Result<()> {
    let modified = tokio::fs::metadata(path).await.and_then(|info| info.modified());
    if modified.is_ok_and(|at| DateTime::<Utc>::from(at) > now - Duration::days(31)) {
        return Ok(());
    }
    update(path, now).await.map(|_| ())
}

/// Downloads this month's free city database, or last month's while this month's is not out yet,
/// and returns its name. The file it replaces stays until the new one proves to be a database.
pub async fn update(path: &Path, now: DateTime<Utc>) -> laravel::Result<String> {
    let this = now.date_naive().with_day(1).unwrap_or_default();
    let last = this.checked_sub_months(Months::new(1)).unwrap_or(this);
    let packed = beside(path, "download");
    let mut found = None;
    for month in [this, last] {
        let month = month.format("%Y-%m").to_string();
        if download(&month, &packed).await? {
            found = Some(month);
            break;
        }
    }
    let Some(month) = found else {
        return Err(laravel::Error::msg(
            "The location database of this month and the last is not published yet.",
        ));
    };
    let (from, to) = (packed.clone(), path.to_owned());
    let installed = tokio::task::spawn_blocking(move || install(&from, &to, MAX_BYTES)).await;
    let _ = tokio::fs::remove_file(&packed).await;
    installed.map_err(|_| laravel::Error::msg("The location database was not installed."))??;
    Ok(format!("dbip-city-lite-{month}"))
}

/// A file next to the database, on the same disk, so that moving it in place is atomic.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(".");
    name.push(suffix);
    PathBuf::from(name)
}

/// Stores one month's packed file. A month that is not published yet answers 404.
async fn download(month: &str, to: &Path) -> laravel::Result<bool> {
    let response = client::get(format!("{SOURCE}{month}.mmdb.gz")).stream().await?;
    if response.status() == 404 {
        return Ok(false);
    }
    if !response.successful() {
        return Err(laravel::Error::msg(format!(
            "The location database could not be downloaded: HTTP {}.",
            response.status().as_u16()
        )));
    }
    let mut file = tokio::fs::File::create(to).await?;
    let (mut chunks, mut size) = (response.chunks(), 0_u64);
    while let Some(chunk) = chunks.try_next().await? {
        size += chunk.len() as u64;
        if size > MAX_BYTES {
            return Err(too_large());
        }
        file.write_all(&chunk).await?;
    }
    file.sync_all().await?;
    Ok(true)
}

fn too_large() -> laravel::Error {
    laravel::Error::msg("The location database is larger than 512 MiB.")
}

/// Unpacks a download and moves it in place, only once it reads as a database. Nothing half written
/// is left behind.
fn install(packed: &Path, path: &Path, limit: u64) -> laravel::Result<()> {
    let fresh = beside(path, "new");
    let outcome = unpack(packed, &fresh, limit).and_then(|()| Ok(std::fs::rename(&fresh, path)?));
    if outcome.is_err() {
        let _ = std::fs::remove_file(&fresh);
    }
    outcome
}

fn unpack(packed: &Path, fresh: &Path, limit: u64) -> laravel::Result<()> {
    let broken = || laravel::Error::msg("The download is not a location database.");
    let mut bytes = Vec::new();
    GzDecoder::new(std::fs::File::open(packed)?)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| broken())?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    Reader::from_source(bytes.as_slice()).map_err(|_| broken())?;
    let mut file = std::fs::File::create(fresh)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};

    fn packed(dir: &Path, bytes: &[u8]) -> PathBuf {
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(bytes).unwrap();
        let path = dir.join("city.mmdb.download");
        std::fs::write(&path, gz.finish().unwrap()).unwrap();
        path
    }

    #[test]
    fn a_large_or_broken_download_leaves_the_working_file() {
        let dir = std::env::temp_dir().join(format!("ryvr-geo-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("city.mmdb");
        std::fs::write(&path, "the working file").unwrap();
        for (download, limit) in [(&b"not a database"[..], MAX_BYTES), (&[0; 2048][..], 1024)] {
            let from = packed(&dir, download);
            assert!(install(&from, &path, limit).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "the working file");
            assert!(!beside(&path, "new").exists());
        }
        std::fs::write(dir.join("not packed"), "plain").unwrap();
        assert!(install(&dir.join("not packed"), &path, MAX_BYTES).is_err());
        assert!(install(&dir.join("missing"), &path, MAX_BYTES).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "the working file");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
