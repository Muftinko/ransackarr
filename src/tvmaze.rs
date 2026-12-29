//! TVmaze as the second source of episodes. For some series its numbering is closer to TVDB than that of TMDB.

use crate::tmdb::EpisodeInfo;
use anyhow::{Result, ensure};
use serde_json::Value;
use std::time::Duration;

#[derive(Clone)]
pub struct Tvmaze {
    http: reqwest::Client,
    base: String,
}

impl Tvmaze {
    pub fn new(base: &str) -> Result<Self> {
        Ok(Self { http: reqwest::Client::builder().timeout(Duration::from_secs(12)).user_agent(crate::AGENT).build()?, base: base.trim_end_matches('/').into() })
    }

    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Option<Value>> {
        let res = self.http.get(format!("{}/{path}", self.base)).query(query).send().await?;
        if res.status().as_u16() == 404 {
            return Ok(None);
        }
        ensure!(res.status().is_success(), "TVmaze returned status {}", res.status().as_u16());
        Ok(Some(res.json().await?))
    }

    /// The episodes of a series by its TVDB number. An unknown series is an empty list.
    pub async fn episodes(&self, tvdb: i64) -> Result<Vec<EpisodeInfo>> {
        let Some(id) = self.get("lookup/shows", &[("thetvdb", tvdb.to_string())]).await?.and_then(|s| s["id"].as_i64()) else { return Ok(vec![]) };
        let list = self.get(&format!("shows/{id}/episodes"), &[]).await?.unwrap_or_default();
        Ok(list.as_array().into_iter().flatten().filter_map(|e| Some(EpisodeInfo {
            season: e["season"].as_i64()?,
            number: e["number"].as_i64()?,
            title: e["name"].as_str().map(String::from),
            date: e["airdate"].as_str().filter(|d| d.len() == 10).map(|d| format!("{d}T00:00:00Z")),
        })).collect())
    }
}
