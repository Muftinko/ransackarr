//! What was watched on the media server and when: for the title pages and for suggestions on what to clean up.
//!
//! Only the title and the time are stored, never who watched it.

use crate::{engine::DAILY, plex::{Play, Plex}, settings::Settings, sync::Ids, tmdb::Kind, web::App};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

pub(crate) const EVERY: i64 = 600;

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

/// A title nobody has watched for a long time.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Idle {
    kind: String,
    id: i64,
    title: String,
    year: Option<i64>,
    size: i64,
    count: i64,
    last: Option<i64>,
    /// When it was added or a file was last downloaded for it.
    fresh: i64,
    kept: bool,
}

#[derive(Debug, Serialize)]
pub struct Cleanup {
    pub months: i64,
    /// Where the history begins. Nothing is known about watching before it.
    pub since: Option<i64>,
    pub titles: Vec<Idle>,
}

const FRESH: &str = "('downloadFolderImported', 'versionAdded', 'fileRestored')";

impl App {
    /// Titles with files that were neither watched nor downloaded for the chosen number of months, the largest first.
    /// Those the user wants to keep are marked. `None` when the history was not loaded yet.
    pub async fn cleanup(&self) -> Result<Option<Cleanup>> {
        if self.store.json::<i64>("watched_at").await?.is_none() {
            return Ok(None);
        }
        let months = Settings::load(&self.store).await?.idle_months;
        let part = |kind: &str, table: &str, size: &str| format!(
            "SELECT '{kind}' kind, t.id, coalesce(meta.local_title, t.title) title, t.year, {size} size,
               (SELECT count(*) FROM play WHERE {kind}_id = t.id) count, (SELECT max(at) FROM play WHERE {kind}_id = t.id) last,
               max(coalesce(CAST(strftime('%s', t.added) AS INTEGER), 0), coalesce((SELECT max(CAST(strftime('%s', date) AS INTEGER)) FROM history WHERE {kind}_id = t.id AND event IN {FRESH}), 0)) fresh,
               EXISTS (SELECT 1 FROM kept WHERE {kind}_id = t.id) kept
             FROM {table} t LEFT JOIN meta ON meta.kind = '{kind}' AND meta.tmdb_id = t.tmdb_id
             WHERE NOT EXISTS (SELECT 1 FROM download WHERE {kind}_id = t.id)");
        let sql = format!("SELECT * FROM ({} UNION ALL {}) WHERE size > 0 AND max(fresh, coalesce(last, 0)) < CAST(strftime('%s', 'now', ?) AS INTEGER) ORDER BY size DESC, title",
            part("movie", "movie", "coalesce(t.size, 0) + (SELECT coalesce(sum(size), 0) FROM movie_version WHERE movie_id = t.id)"),
            part("series", "series", "(SELECT coalesce(sum(size), 0) FROM episode WHERE series_id = t.id)"));
        let titles = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(format!("-{months} months")).fetch_all(&self.store.db).await?;
        let since = sqlx::query_scalar("SELECT min(at) FROM play").fetch_one(&self.store.db).await?;
        Ok(Some(Cleanup { months, since, titles }))
    }

    /// A kept title is no longer suggested.
    pub async fn keep(&self, kind: Kind, id: i64, on: bool) -> Result<()> {
        let column = if kind == Kind::Movie { "movie_id" } else { "series_id" };
        let sql = if on { format!("INSERT OR IGNORE INTO kept ({column}) VALUES (?)") } else { format!("DELETE FROM kept WHERE {column} = ?") };
        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(id).execute(&self.store.db).await?;
        Ok(())
    }
}

/// What is being played right now.
#[derive(Debug, Clone, Serialize)]
pub struct Playing {
    pub kind: Kind,
    pub id: i64,
    pub part: Option<(i64, i64)>,
    pub title: String,
    /// The position and the length in seconds, the length is 0 when it is not known.
    pub at: i64,
    pub length: i64,
    pub paused: bool,
}

impl App {
    /// Titles from our library playing on Plex now. An unavailable Plex plays nothing.
    pub async fn playing(&self) -> Result<Vec<Playing>> {
        let s = Settings::load(&self.store).await?;
        if s.plex_url.is_empty() {
            return Ok(vec![]);
        }
        let Ok(list) = Plex::quick(&s)?.now().await else { return Ok(vec![]) };
        if list.is_empty() {
            return Ok(vec![]);
        }
        let titles = self.local_titles(list.iter().map(|(p, kind, ids, _)| (p.title.clone(), *kind, ids.clone())).collect()).await?;
        let mut out: Vec<Playing> = vec![];
        for (p, _, _, (at, length, paused)) in list {
            let Some(&(kind, id)) = titles.get(&p.title) else { continue };
            let sql = if kind == Kind::Movie { "SELECT coalesce(local_title, title) FROM movie m LEFT JOIN meta ON meta.kind = 'movie' AND meta.tmdb_id = m.tmdb_id WHERE id = ?" }
                else { "SELECT coalesce(local_title, title) FROM series s LEFT JOIN meta ON meta.kind = 'series' AND meta.tmdb_id = s.tmdb_id WHERE id = ?" };
            let title = sqlx::query_scalar(sql).bind(id).fetch_one(&self.store.db).await?;
            out.push(Playing { kind, id, part: p.part, title, at, length, paused });
        }
        Ok(out)
    }

    /// Refuses a change of files somebody is watching right now. Without a season it applies to the whole title.
    pub(crate) async fn not_playing(&self, kind: Kind, id: i64, season: Option<i64>, episode: Option<i64>) -> Result<()> {
        ensure!(!is_playing(&self.playing().await?, kind, id, season, episode.as_slice()), "Someone is watching it right now, try again when they finish");
        Ok(())
    }
}

/// No episodes mean the whole season.
pub(crate) fn is_playing(now: &[Playing], kind: Kind, id: i64, season: Option<i64>, episodes: &[i64]) -> bool {
    now.iter().any(|p| p.kind == kind && p.id == id && p.part.is_none_or(|(s, e)| season.is_none_or(|x| x == s) && (episodes.is_empty() || episodes.contains(&e))))
}
