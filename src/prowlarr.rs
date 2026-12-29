//! Searching trackers through Prowlarr.

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::time::Duration;

/// Categories that guarantee the origin: the number is 100000 + the tracker category.
const CAT_DUBBED: i64 = 100_001;
const CAT_CAMERA: i64 = 100_014;

#[derive(Debug, Clone, Default)]
pub struct Found {
    /// Our own tracker, without a value Prowlarr found the release.
    pub tracker: Option<i64>,
    pub priority: i64,
    /// The tracker's own limit, otherwise the common one applies.
    pub min_seeders: Option<i64>,
    pub guid: String,
    pub title: String,
    pub indexer: String,
    pub size: i64,
    pub seeders: i64,
    pub leechers: i64,
    pub published: Option<String>,
    pub info_url: Option<String>,
    /// It can contain a Prowlarr or tracker key, so it must not leave the server.
    pub download_url: Option<String>,
    pub dubbed: bool,
    pub cam: bool,
}

pub enum Torrent {
    File(Vec<u8>),
    Magnet(String),
}

#[derive(Clone)]
pub struct Prowlarr {
    http: reqwest::Client,
    base: String,
    key: String,
}

impl Prowlarr {
    pub fn new(base: &str, key: &str) -> Result<Self> {
        // We handle redirects ourselves, they can lead to a magnet link.
        let http = reqwest::Client::builder().timeout(Duration::from_secs(60)).redirect(reqwest::redirect::Policy::none()).build()?;
        Ok(Self { http, base: base.trim_end_matches('/').into(), key: key.trim().into() })
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let res = self.http.get(format!("{}/api/v1/{path}", self.base)).header("X-Api-Key", &self.key).query(query).send().await;
        let res = res.map_err(|e| e.without_url()).context("Prowlarr does not answer")?;
        match res.status().as_u16() {
            200 => res.json().await.map_err(|e| anyhow::Error::from(e.without_url())).context("Prowlarr returned an invalid answer"),
            401 => bail!("Prowlarr refused the API key"),
            s => bail!("Prowlarr returned status {s}"),
        }
    }

    pub async fn indexers(&self) -> Result<Vec<Value>> {
        let v = self.get("indexer", &[]).await?;
        Ok(v.as_array().into_iter().flatten().map(|i| serde_json::json!({"name": i["name"], "enabled": i["enable"], "privacy": i["privacy"]})).collect())
    }

    /// An empty text returns the latest releases.
    pub async fn search(&self, text: &str, category: &str) -> Result<Vec<Found>> {
        let v = self.get("search", &[("query", text), ("type", "search"), ("categories", category), ("limit", "100")]).await?;
        let s = |x: &Value| x.as_str().filter(|s| !s.is_empty()).map(String::from);
        Ok(v.as_array()
            .context("Prowlarr returned an invalid answer")?
            .iter()
            .filter(|r| r["protocol"] == "torrent")
            .filter_map(|r| {
                let cats: Vec<i64> = r["categories"].as_array().into_iter().flatten().filter_map(|c| c["id"].as_i64()).collect();
                Some(Found {
                    tracker: None,
                    priority: 25,
                    min_seeders: None,
                    guid: s(&r["guid"])?,
                    title: s(&r["title"])?,
                    indexer: s(&r["indexer"]).unwrap_or_default(),
                    size: r["size"].as_i64().unwrap_or(0),
                    seeders: r["seeders"].as_i64().unwrap_or(0),
                    leechers: r["leechers"].as_i64().unwrap_or(0),
                    published: s(&r["publishDate"]),
                    info_url: s(&r["infoUrl"]).filter(|u| u.starts_with("https://") || u.starts_with("http://")),
                    download_url: s(&r["downloadUrl"]).or_else(|| s(&r["magnetUrl"])),
                    dubbed: cats.contains(&CAT_DUBBED),
                    cam: cats.contains(&CAT_CAMERA),
                })
            })
            .collect())
    }

    pub async fn torrent(&self, found: &Found) -> Result<Torrent> {
        let url = found.download_url.as_deref().context("The release has no download link")?;
        if url.starts_with("magnet:") {
            return Ok(Torrent::Magnet(url.into()));
        }
        if !url.starts_with(&format!("{}/", self.base)) {
            bail!("The download link does not go through Prowlarr");
        }
        let res = self.http.get(url).send().await.map_err(|e| e.without_url()).context("Prowlarr does not answer")?;
        if res.status().is_redirection() {
            let to = res.headers().get("location").and_then(|l| l.to_str().ok()).unwrap_or_default();
            if to.starts_with("magnet:") {
                return Ok(Torrent::Magnet(to.into()));
            }
            bail!("The indexer redirected to an unknown address");
        }
        if !res.status().is_success() {
            bail!("The torrent could not be downloaded (status {})", res.status().as_u16());
        }
        Ok(Torrent::File(res.bytes().await.map_err(|e| e.without_url())?.to_vec()))
    }
}
