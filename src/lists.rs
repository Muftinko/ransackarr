//! Import lists: titles from TMDB and Trakt that are added automatically.

use crate::{events::{Level, doing}, settings::Settings, store::{Follow, Store, Wish}, tmdb::Kind, web::App};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashSet, time::Duration};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct List {
    #[serde(default)]
    pub id: i64,
    pub name: String,
    pub kind: Kind,
    /// `trending`, `popular`, `top_rated`, `tmdb` (list number), `trakt` (name/list) or `plex` (own Watchlist).
    pub source: String,
    #[serde(default)]
    pub value: String,
    pub quality: String,
    pub dub: bool,
    #[serde(default)]
    pub follow: Follow,
    /// How many titles from the top of the list are taken.
    pub limit: usize,
    pub enabled: bool,
    #[serde(default)]
    pub problem: Option<String>,
}

fn safe(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) && s != "." && s != ".."
}

/// The name and the list from an address or from the name/list form.
fn trakt_path(value: &str, kind: Kind) -> Result<String> {
    let clean = value.trim().trim_end_matches('/').split('?').next().unwrap_or_default();
    let parts: Vec<&str> = clean.rsplit("trakt.tv/users/").next().unwrap_or(clean).split('/').filter(|p| *p != "lists").collect();
    let what = if kind == Kind::Movie { "movies" } else { "shows" };
    match parts[..] {
        [user, "watchlist"] | [user] if safe(user) => Ok(format!("users/{user}/watchlist/{what}")),
        [user, list] if safe(user) && safe(list) => Ok(format!("users/{user}/lists/{list}/items/{what}")),
        _ => bail!("Enter the list as name/list or its trakt.tv address"),
    }
}

fn titles(v: &Value, kind: Kind, limit: usize) -> Vec<i64> {
    let key = if kind == Kind::Movie { "movie" } else { "show" };
    v.as_array().into_iter().flatten().filter_map(|x| x[key]["ids"]["tmdb"].as_i64()).take(limit).collect()
}

impl Store {
    pub async fn lists(&self) -> Result<Vec<List>> {
        Ok(self.json("lists").await?.unwrap_or_default())
    }

    pub async fn save_list(&self, mut l: List) -> Result<i64> {
        self.check_profile(&l.quality).await?;
        ensure!(!l.name.trim().is_empty() && l.name.len() <= 100, "The list needs a name");
        ensure!((1..=200).contains(&l.limit), "The number of titles must be 1 to 200");
        match l.source.as_str() {
            "trending" | "popular" | "top_rated" | "plex" => l.value.clear(),
            "tmdb" => {
                let number: String = l.value.trim().rsplit("/list/").next().unwrap_or_default().chars().take_while(char::is_ascii_digit).collect();
                ensure!(!number.is_empty(), "Enter the number or address of a TMDB list");
                l.value = number;
            }
            "trakt" => { trakt_path(&l.value, l.kind)?; }
            _ => bail!("Unknown list source"),
        }
        let mut all = self.lists().await?;
        l.problem = None;
        if l.id == 0 {
            l.id = all.iter().map(|x| x.id).max().unwrap_or(0) + 1;
            all.push(l.clone());
        } else {
            *all.iter_mut().find(|x| x.id == l.id).context("This list no longer exists")? = l.clone();
        }
        self.set_json("lists", &all).await?;
        Ok(l.id)
    }

    pub async fn drop_list(&self, id: i64) -> Result<()> {
        let mut all = self.lists().await?;
        all.retain(|l| l.id != id);
        self.set_json("lists", &all).await
    }

    pub async fn exclude(&self, kind: Kind, tmdb_id: i64, title: &str) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO excluded VALUES (?, ?, ?)").bind(kind.name()).bind(tmdb_id).bind(title).execute(&self.db).await?;
        Ok(())
    }

    pub async fn excluded(&self) -> Result<Vec<(String, i64, String)>> {
        Ok(sqlx::query_as("SELECT kind, tmdb_id, title FROM excluded ORDER BY title").fetch_all(&self.db).await?)
    }

    pub async fn allow(&self, kind: Kind, tmdb_id: i64) -> Result<()> {
        sqlx::query("DELETE FROM excluded WHERE kind = ? AND tmdb_id = ?").bind(kind.name()).bind(tmdb_id).execute(&self.db).await?;
        Ok(())
    }
}

impl App {
    async fn list_ids(&self, l: &List) -> Result<Vec<i64>> {
        if l.source == "plex" {
            return Ok(self.plex_wanted().await?.0.into_iter().filter(|w| w.kind == l.kind).filter_map(|w| w.ids.tmdb).take(l.limit).collect());
        }
        if l.source != "trakt" {
            return self.tmdb.get().context("The TMDB token is missing")?.list(l.kind, &l.source, &l.value, l.limit).await;
        }
        let s = Settings::load(&self.store).await?;
        ensure!(!s.trakt_id.is_empty(), "The Trakt Client ID is missing");
        if self.trakt_account(&s).await?.is_some_and(|a| !a.lost) {
            // A connected account also sees its own private lists.
            let v = self.trakt(&s).await?.get(&format!("{}?limit={}", trakt_path(&l.value, l.kind)?, l.limit)).await?;
            return Ok(titles(&v, l.kind, l.limit));
        }
        let http = reqwest::Client::builder().timeout(Duration::from_secs(20)).user_agent(crate::AGENT).build()?;
        let res = http.get(format!("https://api.trakt.tv/{}", trakt_path(&l.value, l.kind)?)).header("trakt-api-version", "2").header("trakt-api-key", &s.trakt_id)
            .query(&[("limit", l.limit)]).send().await.map_err(|e| e.without_url()).context("Trakt does not answer")?;
        match res.status().as_u16() {
            200 => {}
            401 | 403 => bail!("Trakt refused the Client ID, or the list is private"),
            404 => bail!("Trakt does not know this list"),
            n => bail!("Trakt returned status {n}"),
        }
        let v: Value = res.json().await.map_err(|e| e.without_url())?;
        Ok(titles(&v, l.kind, l.limit))
    }

    /// Adds new titles from the enabled lists. Returns how many were added.
    pub async fn import_lists(&self, only: Option<i64>) -> Result<usize> {
        let mut total = 0;
        for l in self.store.lists().await?.into_iter().filter(|l| only.map_or(l.enabled, |id| id == l.id)) {
            let _doing = doing(format!("List {}", l.name));
            let result = async {
                let owned: HashSet<i64> = self.store.owned(l.kind).await?.into_iter().map(|o| o.0).collect();
                let banned: HashSet<i64> = self.store.excluded().await?.into_iter().filter(|x| x.0 == l.kind.name()).map(|x| x.1).collect();
                let wish = Wish { quality: l.quality.clone(), dub: l.dub, seasons: vec![], follow: Some(l.follow), monitored: None, root: None };
                let mut added = vec![];
                for id in self.list_ids(&l).await?.into_iter().filter(|i| !owned.contains(i) && !banned.contains(i)) {
                    match self.add_title(l.kind, id, &wish).await {
                        Ok((_, true, title)) => added.push(title),
                        Ok(_) => {}
                        Err(e) => self.store.say(Level::Warn, "Lists", format!("{}: title {id} could not be added: {e}", l.name)).await,
                    }
                }
                anyhow::Ok(added)
            }.await;
            let problem = result.as_ref().err().map(|e| e.to_string());
            match &result {
                Ok(a) => {
                    total += a.len();
                    self.store.say(Level::Info, "Lists", if a.is_empty() { format!("{}: nothing new", l.name) } else { format!("{}: added {}", l.name, a.join(", ")) }).await;
                }
                Err(e) => self.store.say(Level::Error, "Lists", format!("{}: {e}", l.name)).await,
            }
            let mut all = self.store.lists().await?;
            if let Some(x) = all.iter_mut().find(|x| x.id == l.id) {
                x.problem = problem;
                self.store.set_json("lists", &all).await?;
            }
            if let (Some(_), Err(e)) = (only, result) {
                return Err(e);
            }
        }
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trakt_addresses() {
        assert_eq!(trakt_path("https://trakt.tv/users/jano/lists/horory?sort=rank", Kind::Movie).unwrap(), "users/jano/lists/horory/items/movies");
        assert_eq!(trakt_path("jano/watchlist", Kind::Series).unwrap(), "users/jano/watchlist/shows");
        for bad in ["", "../x", "a/b/c", "a b/c", "a/.."] {
            assert!(trakt_path(bad, Kind::Movie).is_err(), "{bad}");
        }
    }
}
