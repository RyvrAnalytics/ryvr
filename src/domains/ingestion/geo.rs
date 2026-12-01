use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use maxminddb::{Reader, geoip2};
use serde::Serialize;
use tokio::io::AsyncReadExt;

const MAX_BYTES: u64 = 512 << 20;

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
        let file = tokio::fs::File::open(path).await?;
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
