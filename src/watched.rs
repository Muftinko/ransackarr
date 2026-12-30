//! What was watched on the media server and when: for the title pages and for suggestions on what to clean up.
//!
//! Only the title and the time are stored, never who watched it.

use crate::{engine::DAILY, plex::{Play, Plex}, settings::Settings, sync::Ids, tmdb::Kind, web::App};
use anyhow::Result;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

const EVERY: i64 = 600;

/// The plays of one title, everyone together.
#[derive(Debug, PartialEq, Serialize, sqlx::FromRow)]
pub struct Plays {
    pub count: i64,
    pub last: Option<i64>,
}

impl App {
    /// A job from the scheduler. Plex being down is reported by the Status page, here once a day is enough.
    pub async fn watched_tick(&self, s: &Settings) -> Result<()> {
        if !s.watched || s.plex_url.is_empty() || !self.store.due("watched", EVERY).await? {
            return Ok(());
        }
        // Once a day everything, a title added in the meantime then gets its older plays too.
        let all = self.store.due("watched_all", DAILY).await?;
        if let Err(e) = self.load_watched(s, all).await {
            if all {
                sqlx::query("DELETE FROM setting WHERE key = 'last_watched_all'").execute(&self.store.db).await?;
            }
            if self.store.due("watched_trouble", DAILY).await? {
                self.store.trouble("Plex", &e).await;
            }
        }
        Ok(())
    }

    /// Adds plays that are not stored yet. Returns how many were new.
    pub async fn load_watched(&self, s: &Settings, all: bool) -> Result<u64> {
        let plex = Plex::new(s)?;
        let known: HashSet<String> = sqlx::query_scalar("SELECT id FROM play").fetch_all(&self.store.db).await?.into_iter().collect();
        // An hour back, a phone may report what was watched offline later than others.
        let since = if all { 0 } else { sqlx::query_scalar::<_, Option<i64>>("SELECT max(at) - 3600 FROM play").fetch_one(&self.store.db).await?.unwrap_or(0) };
        let fresh: Vec<Play> = plex.plays(since).await?.into_iter().filter(|p| !known.contains(&p.id)).collect();
        let mut added = 0;
        if !fresh.is_empty() {
            let titles = self.local_titles(plex.titles().await?).await?;
            let mut tx = self.store.db.begin().await?;
            for p in &fresh {
                let Some(&(kind, id)) = titles.get(&p.title) else { continue };
                let (movie, series) = if kind == Kind::Movie { (Some(id), None) } else { (None, Some(id)) };
                if (kind == Kind::Series) != p.part.is_some() {
                    continue;
                }
                added += sqlx::query("INSERT OR IGNORE INTO play (id, movie_id, series_id, season, episode, at) VALUES (?, ?, ?, ?, ?, ?)")
                    .bind(&p.id).bind(movie).bind(series).bind(p.part.map(|x| x.0)).bind(p.part.map(|x| x.1)).bind(p.at).execute(&mut *tx).await?.rows_affected();
            }
            tx.commit().await?;
        }
        self.store.set_json("watched_at", &crate::tracker::time::now()).await?;
        Ok(added)
    }

    /// The Plex number of a title to the number in our library.
    async fn local_titles(&self, list: Vec<(String, Kind, Ids)>) -> Result<HashMap<String, (Kind, i64)>> {
        type Row = (i64, Option<i64>, Option<String>, Option<i64>);
        let mut ours: HashMap<(Kind, String), i64> = HashMap::new();
        for (kind, sql) in [(Kind::Movie, "SELECT id, tmdb_id, imdb_id, NULL FROM movie"), (Kind::Series, "SELECT id, tmdb_id, imdb_id, tvdb_id FROM series")] {
            for (id, tmdb, imdb, tvdb) in sqlx::query_as::<_, Row>(sql).fetch_all(&self.store.db).await? {
                ours.extend(Ids { tmdb, imdb, tvdb }.keys().map(|k| ((kind, k), id)));
            }
        }
        Ok(list.into_iter().filter_map(|(key, kind, ids)| ids.keys().find_map(|k| ours.get(&(kind, k)).copied()).map(|id| (key, (kind, id)))).collect())
    }

    /// `None` when the history was not loaded yet, "not watched" would not be true then.
    pub async fn plays(&self, kind: Kind, id: i64) -> Result<Option<Plays>> {
        if self.store.json::<i64>("watched_at").await?.is_none() {
            return Ok(None);
        }
        let sql = if kind == Kind::Movie { "SELECT count(*) count, max(at) last FROM play WHERE movie_id = ?" } else { "SELECT count(*) count, max(at) last FROM play WHERE series_id = ?" };
        Ok(Some(sqlx::query_as(sql).bind(id).fetch_one(&self.store.db).await?))
    }

    /// Turned off: the stored plays are deleted.
    pub async fn forget_watched(&self) -> Result<()> {
        sqlx::query("DELETE FROM play").execute(&self.store.db).await?;
        sqlx::query("DELETE FROM setting WHERE key IN ('watched_at', 'last_watched', 'last_watched_all', 'last_watched_trouble')").execute(&self.store.db).await?;
        Ok(())
    }
}
