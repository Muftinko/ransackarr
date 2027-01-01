//! The SQLite database: the schema and the read queries.

mod downloads;
mod files;
mod schema;
mod search;
mod titles;
mod trackers;

use crate::{
    decide::Target,
    matcher::Known,
    probe::Media,
    tmdb::{Collection, Details, EpisodeInfo, Kind},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};
pub use schema::SCHEMA_VERSION;
use schema::STEPS;
use std::{collections::{HashMap, HashSet}, path::Path};

/// How long a torrent has to be missing in qBittorrent before it is forgotten. At startup qBittorrent loads them gradually.
const GONE: i64 = 300;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Usage {
    pub at: i64,
    pub kind: String,
    pub text: String,
    pub found: i64,
    pub ms: i64,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct UsageSum {
    pub searches: i64,
    pub grabs: i64,
    pub errors: i64,
    pub ms: Option<i64>,
    pub today_searches: i64,
    pub today_grabs: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TrackerRow {
    /// The cookie from signing in, secret.
    pub session: Option<String>,
    /// JSON with `tracker::Options`.
    pub options: String,
    pub id: i64,
    pub definition: String,
    pub name: String,
    pub url: String,
    /// JSON with the values including passwords, it must not leave the server.
    pub settings: String,
    pub source: String,
    pub enabled: bool,
    pub problem: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Version {
    pub file: String,
    size: Option<i64>,
    pub quality: Option<String>,
    pub languages: Option<String>,
}

/// After how long without progress a download is considered stuck.
pub const STALLED: i64 = 24 * 3600;

/// A movie or an episode and the file the database knows for it.
#[derive(Debug, Clone)]
pub struct KnownFile {
    pub job: Job,
    pub tmdb_id: Option<i64>,
    pub season: i64,
    pub number: i64,
    pub file: Option<String>,
    pub quality: Option<String>,
    pub languages: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct ToRefresh {
    pub id: i64,
    pub tvdb_id: Option<i64>,
    pub tmdb_id: i64,
    pub title: String,
    /// `import`, or `app` for titles added in the app.
    pub origin: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Seeding {
    pub hash: String,
    pub name: String,
    pub movie_id: Option<i64>,
    pub series_id: Option<i64>,
    pub title: Option<String>,
    pub season: Option<i64>,
    /// How much has to be seeded by the tracker settings.
    pub goal_ratio: Option<f64>,
    pub goal_hours: Option<f64>,
}

/// What is to be searched for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scope {
    /// Only monitored, released and missing, for automation.
    Wanted,
    Missing,
    /// Also what is already in the library.
    All,
}

/// A download waiting to be stored in the library.
#[derive(Debug, Clone)]
pub struct Job {
    pub hash: String,
    pub name: String,
    pub kind: Kind,
    pub id: i64,
    pub title: String,
    pub year: Option<i64>,
    pub path: String,
    pub season: Option<i64>,
    pub episodes: Vec<i64>,
    pub seed: bool,
    pub replace: bool,
}

/// What a movie or an episode has now.
#[derive(Debug, sqlx::FromRow)]
pub struct Have {
    pub file: Option<String>,
    pub quality: Option<String>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Blocked {
    guid: String,
    title: String,
    added: String,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Download {
    pub hash: String,
    name: String,
    movie_id: Option<i64>,
    series_id: Option<i64>,
    title: String,
    season: Option<i64>,
    episodes: String,
    problem: Option<String>,
    seed: bool,
    stalled: bool,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Missing {
    kind: String,
    id: i64,
    title: String,
    poster: Option<String>,
    season: Option<i64>,
    count: i64,
    total: i64,
}

/// A change of monitoring or wishes. Without a season it concerns the whole title.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub monitored: Option<bool>,
    pub quality: Option<String>,
    pub dub: Option<bool>,
    /// Only for a series, rewrites the monitoring of all episodes.
    pub follow: Option<Follow>,
    pub season: Option<i64>,
    pub episode: Option<i64>,
}

/// What the user chose when adding.
#[derive(Debug, Clone, Deserialize)]
pub struct Wish {
    /// The mark of the quality profile.
    pub quality: String,
    pub dub: bool,
    /// It takes precedence over `seasons`.
    #[serde(default)]
    pub follow: Option<Follow>,
    /// Monitored seasons, not used for a movie.
    #[serde(default)]
    pub seasons: Vec<i64>,
    /// Whether to monitor the movie. Yes without a value.
    #[serde(default)]
    pub monitored: Option<bool>,
    /// The root folder, without a value the main one.
    #[serde(default)]
    pub root: Option<String>,
}

/// Which episodes of a series are monitored, including those yet to come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Follow {
    #[default]
    All,
    Future,
    Last,
    None,
}

impl Follow {
    fn name(self) -> &'static str {
        match self { Follow::All => "all", Follow::Future => "future", Follow::Last => "last", Follow::None => "none" }
    }

    /// `last` is the number of the newest known season.
    fn wants(self, season: i64, date: Option<&str>, now: &str, last: i64) -> bool {
        match self {
            Follow::All => season > 0,
            Follow::Future => season > 0 && date.is_none_or(|d| d > now),
            Follow::Last => season > 0 && season >= last,
            Follow::None => false,
        }
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Waiting {
    pub kind: String,
    pub id: i64,
    pub season: i64,
    pub name: String,
    pub until: i64,
    pub title: String,
}

#[derive(Clone)]
pub struct Store {
    pub db: SqlitePool,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct MovieCard {
    id: i64,
    tmdb_id: i64,
    title: String,
    local_title: Option<String>,
    year: Option<i64>,
    poster: Option<String>,
    fanart: Option<String>,
    monitored: bool,
    has_file: bool,
    quality: Option<String>,
    added: Option<String>,
    size: Option<i64>,
    release_date: Option<String>,
    released: bool,
    queued: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    seen: Option<i64>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Movie {
    id: i64,
    pub tmdb_id: i64,
    imdb_id: Option<String>,
    title: String,
    original_title: Option<String>,
    year: Option<i64>,
    overview: Option<String>,
    runtime: Option<i64>,
    genres: String,
    poster: Option<String>,
    fanart: Option<String>,
    monitored: bool,
    pub path: String,
    release_date: Option<String>,
    released: bool,
    queued: bool,
    file: Option<String>,
    size: Option<i64>,
    quality: Option<String>,
    languages: Option<String>,
    origin: String,
    want_quality: Option<String>,
    want_dub: Option<bool>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Series {
    id: i64,
    pub tmdb_id: Option<i64>,
    title: String,
    local_title: Option<String>,
    year: Option<i64>,
    overview: Option<String>,
    genres: String,
    poster: Option<String>,
    fanart: Option<String>,
    /// The image from TMDB, usually sharper than the one from Sonarr.
    art: Option<String>,
    status: Option<String>,
    monitored: bool,
    pub path: String,
    origin: String,
    want_quality: Option<String>,
    want_dub: Option<bool>,
    follow: Option<String>,
    added: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seen: Option<i64>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Season {
    series_id: i64,
    season: i64,
    total: i64,
    have: i64,
    /// Aired, monitored and without a file.
    wanted: i64,
    size: i64,
    queued: bool,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Episode {
    season: i64,
    number: i64,
    title: Option<String>,
    air_date: Option<String>,
    monitored: bool,
    has_file: bool,
    queued: bool,
    quality: Option<String>,
    languages: Option<String>,
    file: Option<String>,
    size: Option<i64>,
    /// When it was last watched.
    seen: Option<i64>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Upcoming {
    kind: String,
    id: i64,
    title: String,
    season: Option<i64>,
    number: Option<i64>,
    date: String,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Event {
    movie_id: Option<i64>,
    series_id: Option<i64>,
    title: String,
    season: Option<i64>,
    episode: Option<i64>,
    event: String,
    name: String,
    quality: Option<String>,
    date: String,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Counts {
    movies: i64,
    movies_have: i64,
    movies_wanted: i64,
    series: i64,
    episodes_have: i64,
}

impl Store {
    /// The server database. It is backed up before the first start of a new version.
    pub async fn open(path: &Path) -> Result<Self> {
        let db = Self::connect(path).await?;
        crate::backup::before_update(&db).await;
        let store = Self::init(db).await?;
        sqlx::query("INSERT OR REPLACE INTO setting (key, value) VALUES ('app_version', ?)").bind(env!("CARGO_PKG_VERSION")).execute(&store.db).await?;
        Ok(store)
    }

    pub async fn open_file(path: &Path) -> Result<Self> {
        Self::init(Self::connect(path).await?).await
    }

    async fn connect(path: &Path) -> Result<SqlitePool> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let opt = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            // The container has a read-only disk, SQLite would have nowhere to put a temporary file.
            .pragma("temp_store", "MEMORY")
            .journal_mode(SqliteJournalMode::Wal);
        Ok(SqlitePoolOptions::new().max_connections(4).connect_with(opt).await?)
    }

    pub async fn memory() -> Result<Self> {
        let opt = SqliteConnectOptions::new().in_memory(true).foreign_keys(true);
        // Every connection would have its own in-memory database, so there is only one.
        let pool = SqlitePoolOptions::new().max_connections(1).idle_timeout(None).max_lifetime(None);
        Self::init(pool.connect_with(opt).await?).await
    }

    async fn init(db: SqlitePool) -> Result<Self> {
        let mut con = db.acquire().await?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&mut *con).await?;
        ensure!(version <= SCHEMA_VERSION, "the database is from a newer version of Ransackarr");
        for step in &STEPS[version as usize..] {
            sqlx::raw_sql(*step).execute(&mut *con).await?;
        }
        drop(con);
        Ok(Self { db })
    }

    pub async fn counts(&self) -> Result<Counts> {
        Ok(sqlx::query_as(
            "SELECT (SELECT count(*) FROM movie) movies,
                    (SELECT count(*) FROM movie WHERE file IS NOT NULL) movies_have,
                    (SELECT count(*) FROM movie WHERE file IS NULL AND monitored) movies_wanted,
                    (SELECT count(*) FROM series) series,
                    (SELECT count(*) FROM episode WHERE file IS NOT NULL) episodes_have",
        )
        .fetch_one(&self.db)
        .await?)
    }

    /// Whether enough seconds passed since the last run of the job. If so, the new run is recorded right away.
    pub async fn due(&self, job: &str, every: i64) -> Result<bool> {
        let done = sqlx::query(
            "INSERT INTO setting (key, value) VALUES ('last_' || ?1, unixepoch())
             ON CONFLICT(key) DO UPDATE SET value = excluded.value WHERE CAST(value AS INTEGER) <= unixepoch() - ?2",
        )
        .bind(job)
        .bind(every)
        .execute(&self.db)
        .await?;
        Ok(done.rows_affected() > 0)
    }
}

fn now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let day = crate::tmdb::from_days(secs.div_euclid(86400));
    let s = secs.rem_euclid(86400);
    format!("{}T{:02}:{:02}:{:02}Z", &day[..10], s / 3600, s / 60 % 60, s % 60)
}

/// A folder name without characters that cause trouble on a disk.
pub fn folder(title: &str, year: Option<i64>) -> String {
    let safe: String = title.replace(": ", " - ").chars().filter(|c| !c.is_control() && !"/\\:*?\"<>|".contains(*c)).collect();
    let safe = safe.trim().trim_matches('.').trim();
    let safe = if safe.is_empty() { "Untitled" } else { safe };
    year.map_or(safe.to_string(), |y| format!("{safe} ({y})"))
}

fn known(id: i64, title: String, original: Option<String>, lists: &[Option<String>], year: Option<i64>) -> Known {
    let mut titles = vec![title];
    titles.extend(original);
    for list in lists.iter().flatten() {
        titles.extend(serde_json::from_str::<Vec<String>>(list).unwrap_or_default());
    }
    Known { id, titles, year: year.and_then(|y| y.try_into().ok()) }
}
