//! The SQLite database: the schema and the read queries.

use crate::{
    decide::Target,
    matcher::Known,
    probe::Media,
    tmdb::{Collection, Details, EpisodeInfo, Kind},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};
use std::{collections::{HashMap, HashSet}, path::Path};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS movie (
  id INTEGER PRIMARY KEY, tmdb_id INTEGER NOT NULL UNIQUE, imdb_id TEXT,
  title TEXT NOT NULL, original_title TEXT, alt_titles TEXT NOT NULL DEFAULT '[]', year INTEGER,
  overview TEXT, runtime INTEGER, genres TEXT NOT NULL DEFAULT '[]', poster TEXT, fanart TEXT,
  monitored INTEGER NOT NULL, path TEXT NOT NULL, release_date TEXT, added TEXT,
  file TEXT, size INTEGER, quality TEXT, languages TEXT);
CREATE TABLE IF NOT EXISTS series (
  id INTEGER PRIMARY KEY, tvdb_id INTEGER NOT NULL UNIQUE, tmdb_id INTEGER, imdb_id TEXT,
  title TEXT NOT NULL, alt_titles TEXT NOT NULL DEFAULT '[]', year INTEGER,
  overview TEXT, genres TEXT NOT NULL DEFAULT '[]', poster TEXT, fanart TEXT, status TEXT,
  monitored INTEGER NOT NULL, path TEXT NOT NULL, added TEXT);
CREATE TABLE IF NOT EXISTS episode (
  id INTEGER PRIMARY KEY, series_id INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
  season INTEGER NOT NULL, number INTEGER NOT NULL, title TEXT, air_date TEXT, monitored INTEGER NOT NULL,
  file TEXT, size INTEGER, quality TEXT, languages TEXT, UNIQUE(series_id, season, number));
CREATE INDEX IF NOT EXISTS episode_air ON episode(air_date);
CREATE TABLE IF NOT EXISTS history (
  id INTEGER PRIMARY KEY, origin TEXT NOT NULL,
  movie_id INTEGER REFERENCES movie(id) ON DELETE CASCADE,
  series_id INTEGER REFERENCES series(id) ON DELETE CASCADE,
  season INTEGER, episode INTEGER, event TEXT NOT NULL, name TEXT NOT NULL, quality TEXT, date TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS history_date ON history(date);
PRAGMA user_version = 1;
";

/// Adding from TMDB: a series no longer needs a TVDB number, wishes and stored TMDB data were added.
const V2: &str = "
PRAGMA foreign_keys = OFF;
BEGIN;
ALTER TABLE movie ADD COLUMN origin TEXT NOT NULL DEFAULT 'import';
ALTER TABLE movie ADD COLUMN want_quality TEXT;
ALTER TABLE movie ADD COLUMN want_dub INTEGER;
CREATE TABLE series_new (
  id INTEGER PRIMARY KEY, tvdb_id INTEGER UNIQUE, tmdb_id INTEGER, imdb_id TEXT,
  title TEXT NOT NULL, alt_titles TEXT NOT NULL DEFAULT '[]', year INTEGER,
  overview TEXT, genres TEXT NOT NULL DEFAULT '[]', poster TEXT, fanart TEXT, status TEXT,
  monitored INTEGER NOT NULL, path TEXT NOT NULL, added TEXT,
  origin TEXT NOT NULL DEFAULT 'import', want_quality TEXT, want_dub INTEGER);
INSERT INTO series_new (id, tvdb_id, tmdb_id, imdb_id, title, alt_titles, year, overview, genres, poster, fanart, status, monitored, path, added)
  SELECT id, tvdb_id, tmdb_id, imdb_id, title, alt_titles, year, overview, genres, poster, fanart, status, monitored, path, added FROM series;
DROP TABLE series;
ALTER TABLE series_new RENAME TO series;
CREATE TABLE meta (
  kind TEXT NOT NULL, tmdb_id INTEGER NOT NULL, local_title TEXT, titles TEXT NOT NULL, body TEXT NOT NULL,
  fetched INTEGER NOT NULL DEFAULT (unixepoch()), PRIMARY KEY (kind, tmdb_id));
PRAGMA user_version = 2;
COMMIT;
PRAGMA foreign_keys = ON;
";

/// Searching and downloading.
const V3: &str = "
BEGIN;
CREATE TABLE setting (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE blocklist (guid TEXT PRIMARY KEY, title TEXT NOT NULL, added TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')));
CREATE TABLE searched (kind TEXT NOT NULL, id INTEGER NOT NULL, season INTEGER NOT NULL, at INTEGER NOT NULL, PRIMARY KEY (kind, id, season));
CREATE TABLE download (
  hash TEXT PRIMARY KEY, name TEXT NOT NULL,
  movie_id INTEGER REFERENCES movie(id) ON DELETE CASCADE, series_id INTEGER REFERENCES series(id) ON DELETE CASCADE,
  season INTEGER, episodes TEXT NOT NULL DEFAULT '[]', added TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')));
CREATE INDEX history_name ON history(name);
PRAGMA user_version = 3;
COMMIT;
";

/// Finished downloads that could not be stored in the library.
const V4: &str = "
BEGIN;
ALTER TABLE download ADD COLUMN problem TEXT;
PRAGMA user_version = 4;
COMMIT;
";

/// The choice whether a torrent seeds after storing. Older downloads are not deleted.
const V5: &str = "
BEGIN;
ALTER TABLE download ADD COLUMN seed INTEGER NOT NULL DEFAULT 1;
PRAGMA user_version = 5;
COMMIT;
";

/// A knowingly chosen replacement of what is already in the library.
const V6: &str = "
BEGIN;
ALTER TABLE download ADD COLUMN replace_all INTEGER NOT NULL DEFAULT 0;
PRAGMA user_version = 6;
COMMIT;
";

/// Stored torrents that are still seeding.
const V7: &str = "
BEGIN;
CREATE TABLE seeding (
  hash TEXT PRIMARY KEY, name TEXT NOT NULL,
  movie_id INTEGER REFERENCES movie(id) ON DELETE SET NULL, series_id INTEGER REFERENCES series(id) ON DELETE SET NULL,
  season INTEGER);
PRAGMA user_version = 7;
COMMIT;
";

/// Following the progress: which release it is and when it last moved.
const V8: &str = "
BEGIN;
ALTER TABLE download ADD COLUMN guid TEXT;
ALTER TABLE download ADD COLUMN progress REAL NOT NULL DEFAULT 0;
ALTER TABLE download ADD COLUMN moved INTEGER NOT NULL DEFAULT 0;
PRAGMA user_version = 8;
COMMIT;
";

/// Other versions of a movie that lie in its folder next to the main file.
const V9: &str = "
BEGIN;
CREATE TABLE movie_version (
  movie_id INTEGER NOT NULL REFERENCES movie(id) ON DELETE CASCADE, file TEXT NOT NULL,
  size INTEGER, quality TEXT, languages TEXT, PRIMARY KEY (movie_id, file));
PRAGMA user_version = 9;
COMMIT;
";

/// Our own trackers. The definition is stored whole so that they work without the list too.
const V10: &str = "
BEGIN;
CREATE TABLE tracker (
  id INTEGER PRIMARY KEY AUTOINCREMENT, definition TEXT NOT NULL, name TEXT NOT NULL, url TEXT NOT NULL,
  settings TEXT NOT NULL, source TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1, problem TEXT);
PRAGMA user_version = 10;
COMMIT;
";

/// Detailed tracker settings and a record of its use.
const V11: &str = "
BEGIN;
ALTER TABLE tracker ADD COLUMN options TEXT NOT NULL DEFAULT '{}';
ALTER TABLE download ADD COLUMN tracker INTEGER REFERENCES tracker(id) ON DELETE SET NULL;
ALTER TABLE seeding ADD COLUMN tracker INTEGER REFERENCES tracker(id) ON DELETE SET NULL;
CREATE TABLE tracker_log (
  id INTEGER PRIMARY KEY, tracker INTEGER NOT NULL REFERENCES tracker(id) ON DELETE CASCADE,
  at INTEGER NOT NULL DEFAULT (unixepoch()), kind TEXT NOT NULL, text TEXT NOT NULL, found INTEGER NOT NULL DEFAULT 0, ms INTEGER NOT NULL DEFAULT 0, error TEXT);
CREATE INDEX tracker_log_at ON tracker_log (tracker, at);
PRAGMA user_version = 11;
COMMIT;
";

/// A sign-in with a typed out image cannot be repeated, so it survives a restart.
const V12: &str = "
BEGIN;
ALTER TABLE tracker ADD COLUMN session TEXT;
PRAGMA user_version = 12;
COMMIT;
";

/// Video data by the path in the library, collections and torrents that disappeared from qBittorrent.
const V13: &str = "
BEGIN;
CREATE TABLE media (path TEXT PRIMARY KEY, size INTEGER, body TEXT NOT NULL);
CREATE TABLE collection (tmdb_id INTEGER PRIMARY KEY, body TEXT NOT NULL, fetched INTEGER NOT NULL DEFAULT (unixepoch()));
ALTER TABLE download ADD COLUMN gone INTEGER NOT NULL DEFAULT 0;
PRAGMA user_version = 13;
COMMIT;
";

/// How long a torrent has to be missing in qBittorrent before it is forgotten. At startup qBittorrent loads them gradually.
const GONE: i64 = 300;

/// Server events, excluded titles, waiting for a better version and the way a series is monitored.
const V14: &str = "
BEGIN;
CREATE TABLE event (id INTEGER PRIMARY KEY, at INTEGER NOT NULL DEFAULT (unixepoch()), level TEXT NOT NULL, area TEXT NOT NULL, text TEXT NOT NULL);
CREATE TABLE excluded (kind TEXT NOT NULL, tmdb_id INTEGER NOT NULL, title TEXT NOT NULL, PRIMARY KEY (kind, tmdb_id)) WITHOUT ROWID;
CREATE TABLE waiting (kind TEXT NOT NULL, id INTEGER NOT NULL, season INTEGER NOT NULL, name TEXT NOT NULL, until INTEGER NOT NULL, PRIMARY KEY (kind, id, season)) WITHOUT ROWID;
ALTER TABLE series ADD COLUMN follow TEXT;
PRAGMA user_version = 14;
COMMIT;
";

/// The manual decision about the files of a torrent.
const V15: &str = "
BEGIN;
ALTER TABLE download ADD COLUMN assign TEXT;
PRAGMA user_version = 15;
COMMIT;
";

const V16: &str = "
BEGIN;
UPDATE movie SET origin = 'app' WHERE origin <> 'import';
UPDATE series SET origin = 'app' WHERE origin <> 'import';
UPDATE history SET origin = 'app' WHERE origin <> 'import';
ALTER TABLE seeding ADD COLUMN gone INTEGER NOT NULL DEFAULT 0;
PRAGMA user_version = 16;
COMMIT;
";

/// What Plex and Trakt last agreed on.
const V17: &str = "
BEGIN;
CREATE TABLE synced (what TEXT NOT NULL, key TEXT NOT NULL, item TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (what, key)) WITHOUT ROWID;
PRAGMA user_version = 17;
COMMIT;
";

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

/// Signing in from outside. Only a hash of the device token is here.
const V18: &str = "
BEGIN;
CREATE TABLE session (
  id INTEGER PRIMARY KEY, hash TEXT NOT NULL UNIQUE, name TEXT NOT NULL DEFAULT '', ip TEXT NOT NULL DEFAULT '',
  created INTEGER NOT NULL DEFAULT (unixepoch()), seen INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE TABLE passkey (
  id INTEGER PRIMARY KEY, credential TEXT NOT NULL UNIQUE, key BLOB NOT NULL, alg INTEGER NOT NULL, host TEXT NOT NULL, name TEXT NOT NULL DEFAULT '',
  count INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL DEFAULT (unixepoch()), used INTEGER
);
PRAGMA user_version = 18;
COMMIT;
";

/// Signing in from the home network: over unencrypted HTTP and whether it was created at home.
const V19: &str = "
BEGIN;
ALTER TABLE session ADD COLUMN plain INTEGER NOT NULL DEFAULT 0;
ALTER TABLE session ADD COLUMN home INTEGER NOT NULL DEFAULT 0;
PRAGMA user_version = 19;
COMMIT;
";

/// The interface used to be Slovak by default. Older installations keep their language, English is the default from now on.
const V20: &str = "
BEGIN;
UPDATE setting SET value = json_set(value, '$.language', 'sk') WHERE key = 'settings' AND coalesce(json_extract(value, '$.language'), '') = '';
INSERT INTO setting (key, value) SELECT 'episode_lang', 'sk' WHERE EXISTS (SELECT 1 FROM series) AND NOT EXISTS (SELECT 1 FROM setting WHERE key = 'episode_lang');
UPDATE setting SET value = json_set(value, '$.audio', json_array('sk', 'cs')) WHERE key = 'settings' AND json_extract(value, '$.audio') IS NULL;
UPDATE meta SET body = json_set(body, '$.lang', 'sk') WHERE json_extract(body, '$.lang') IS NULL;
UPDATE collection SET body = json_set(body, '$.lang', 'sk') WHERE json_extract(body, '$.lang') IS NULL;
PRAGMA user_version = 20;
COMMIT;
";

/// What was watched on the media server. Who watched it is not stored.
const V21: &str = "
BEGIN;
CREATE TABLE play (
  id TEXT PRIMARY KEY, movie_id INTEGER REFERENCES movie(id) ON DELETE CASCADE, series_id INTEGER REFERENCES series(id) ON DELETE CASCADE,
  season INTEGER, episode INTEGER, at INTEGER NOT NULL);
CREATE INDEX play_movie ON play(movie_id, at);
CREATE INDEX play_series ON play(series_id, season, episode, at);
CREATE TABLE kept (
  movie_id INTEGER UNIQUE REFERENCES movie(id) ON DELETE CASCADE, series_id INTEGER UNIQUE REFERENCES series(id) ON DELETE CASCADE);
PRAGMA user_version = 21;
COMMIT;
";

/// How the server sent a title: directly, or converted for a slower device. The device and the viewer are not stored.
const V22: &str = "
BEGIN;
CREATE TABLE stream (
  id INTEGER PRIMARY KEY, server TEXT NOT NULL, movie_id INTEGER REFERENCES movie(id) ON DELETE CASCADE, series_id INTEGER REFERENCES series(id) ON DELETE CASCADE,
  season INTEGER, episode INTEGER, at INTEGER NOT NULL, last INTEGER NOT NULL, how TEXT NOT NULL);
CREATE INDEX stream_movie ON stream(movie_id);
CREATE INDEX stream_series ON stream(series_id);
PRAGMA user_version = 22;
COMMIT;
";

/// The steps that create the current database. The order is the version number, a finished step never changes.
const STEPS: [&str; 22] = [SCHEMA, V2, V3, V4, V5, V6, V7, V8, V9, V10, V11, V12, V13, V14, V15, V16, V17, V18, V19, V20, V21, V22];
/// The number of the latest schema.
pub const SCHEMA_VERSION: i64 = STEPS.len() as i64;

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

    pub async fn trackers(&self) -> Result<Vec<TrackerRow>> {
        Ok(sqlx::query_as("SELECT * FROM tracker ORDER BY name COLLATE NOCASE, id").fetch_all(&self.db).await?)
    }

    pub async fn tracker(&self, id: i64) -> Result<Option<TrackerRow>> {
        Ok(sqlx::query_as("SELECT * FROM tracker WHERE id = ?").bind(id).fetch_optional(&self.db).await?)
    }

    /// A new tracker has id 0.
    pub async fn save_tracker(&self, t: &TrackerRow) -> Result<i64> {
        let sql = "INSERT INTO tracker (id, definition, name, url, settings, source, enabled, problem, options, session) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT (id) DO UPDATE SET name = excluded.name, url = excluded.url, settings = excluded.settings, source = excluded.source, enabled = excluded.enabled, problem = excluded.problem, options = excluded.options, session = excluded.session RETURNING id";
        let id = (t.id > 0).then_some(t.id);
        Ok(sqlx::query_scalar(sql).bind(id).bind(&t.definition).bind(&t.name).bind(&t.url).bind(&t.settings).bind(&t.source).bind(t.enabled).bind(&t.problem).bind(&t.options).bind(&t.session).fetch_one(&self.db).await?)
    }

    pub async fn drop_tracker(&self, id: i64) -> Result<()> {
        sqlx::query("DELETE FROM tracker WHERE id = ?").bind(id).execute(&self.db).await?;
        Ok(())
    }

    /// Records a search (`rss`, `auto`, `manual`) or a download (`grab`). Those older than 90 days are deleted.
    pub async fn tracker_log(&self, id: i64, kind: &str, text: &str, found: usize, ms: i64, error: Option<&str>) -> Result<()> {
        sqlx::query("INSERT INTO tracker_log (tracker, kind, text, found, ms, error) SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE EXISTS (SELECT 1 FROM tracker WHERE id = ?1)")
            .bind(id).bind(kind).bind(text).bind(found as i64).bind(ms).bind(error).execute(&self.db).await?;
        sqlx::query("DELETE FROM tracker_log WHERE at < unixepoch() - 90 * 86400").execute(&self.db).await?;
        Ok(())
    }

    /// A summary for 30 days and the latest records.
    pub async fn tracker_stats(&self, id: i64) -> Result<(UsageSum, Vec<Usage>)> {
        let sum = sqlx::query_as("SELECT count(*) FILTER (WHERE kind <> 'grab') searches, count(*) FILTER (WHERE kind = 'grab' AND error IS NULL) grabs, count(error) errors,
            CAST(avg(ms) FILTER (WHERE error IS NULL) AS INTEGER) ms, count(*) FILTER (WHERE kind <> 'grab' AND at > unixepoch() - 86400) today_searches,
            count(*) FILTER (WHERE kind = 'grab' AND error IS NULL AND at > unixepoch() - 86400) today_grabs
            FROM tracker_log WHERE tracker = ? AND at > unixepoch() - 30 * 86400").bind(id).fetch_one(&self.db).await?;
        let list = sqlx::query_as("SELECT at, kind, text, found, ms, error FROM tracker_log WHERE tracker = ? ORDER BY id DESC LIMIT 50").bind(id).fetch_all(&self.db).await?;
        Ok((sum, list))
    }

    /// How many of the latest uses in a row failed, at most four.
    pub async fn tracker_failing(&self, id: i64) -> Result<usize> {
        let last: Vec<Option<String>> = sqlx::query_scalar("SELECT error FROM tracker_log WHERE tracker = ? ORDER BY id DESC LIMIT 4").bind(id).fetch_all(&self.db).await?;
        Ok(last.iter().take_while(|e| e.is_some()).count())
    }

    /// How many times the tracker was used in the last 24 hours: (searches, downloads).
    pub async fn tracker_used(&self, id: i64) -> Result<(i64, i64)> {
        Ok(sqlx::query_as("SELECT count(*) FILTER (WHERE kind <> 'grab'), count(*) FILTER (WHERE kind = 'grab' AND error IS NULL) FROM tracker_log WHERE tracker = ? AND at > unixepoch() - 86400").bind(id).fetch_one(&self.db).await?)
    }

    pub async fn tracker_problem(&self, id: i64, text: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE tracker SET problem = ? WHERE id = ? AND problem IS NOT ?").bind(text).bind(id).bind(text).execute(&self.db).await?;
        Ok(())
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

    pub async fn movies(&self) -> Result<Vec<MovieCard>> {
        Ok(sqlx::query_as(
            "SELECT id, m.tmdb_id, title, local_title, year, poster, fanart, monitored, file IS NOT NULL AS has_file, quality, added,
               size + (SELECT coalesce(sum(v.size), 0) FROM movie_version v WHERE v.movie_id = m.id) AS size, release_date,
               release_date IS NULL OR release_date <= strftime('%Y-%m-%dT%H:%M:%SZ','now') AS released,
               EXISTS (SELECT 1 FROM download d WHERE d.movie_id = m.id) AS queued
             FROM movie m LEFT JOIN meta ON meta.kind = 'movie' AND meta.tmdb_id = m.tmdb_id ORDER BY title COLLATE NOCASE",
        )
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn movie(&self, id: i64) -> Result<Option<Movie>> {
        Ok(sqlx::query_as("SELECT m.*, release_date IS NULL OR release_date <= strftime('%Y-%m-%dT%H:%M:%SZ','now') AS released,
               EXISTS (SELECT 1 FROM download d WHERE d.movie_id = m.id) AS queued FROM movie m WHERE id = ?").bind(id).fetch_optional(&self.db).await?)
    }

    pub async fn series(&self) -> Result<Vec<Series>> {
        Ok(sqlx::query_as("SELECT s.*, local_title, json_extract(meta.body, '$.fanart') art FROM series s LEFT JOIN meta ON meta.kind = 'series' AND meta.tmdb_id = s.tmdb_id
             ORDER BY title COLLATE NOCASE").fetch_all(&self.db).await?)
    }

    pub async fn series_one(&self, id: i64) -> Result<Option<Series>> {
        Ok(sqlx::query_as("SELECT s.*, local_title, json_extract(meta.body, '$.fanart') art FROM series s LEFT JOIN meta ON meta.kind = 'series' AND meta.tmdb_id = s.tmdb_id
             WHERE s.id = ?").bind(id).fetch_optional(&self.db).await?)
    }

    /// Counts only aired episodes or those that already have a file. Leaves out specials.
    pub async fn seasons(&self) -> Result<Vec<Season>> {
        Ok(sqlx::query_as(
            "SELECT series_id, season, count(*) total, count(file) have, sum(file IS NULL AND monitored) wanted, coalesce(sum(size), 0) size,
               EXISTS (SELECT 1 FROM download d WHERE d.series_id = episode.series_id AND d.season = episode.season) AS queued FROM episode
             WHERE season > 0 AND (file IS NOT NULL OR air_date <= strftime('%Y-%m-%dT%H:%M:%SZ','now'))
             GROUP BY series_id, season ORDER BY series_id, season",
        )
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn episodes(&self, series: i64) -> Result<Vec<Episode>> {
        Ok(sqlx::query_as(
            "SELECT season, number, title, air_date, monitored, file IS NOT NULL AS has_file, quality, languages, file, size,
               EXISTS (SELECT 1 FROM download d WHERE d.series_id = e.series_id AND d.season = e.season
                 AND (d.episodes = '[]' OR e.number IN (SELECT value FROM json_each(d.episodes)))) AS queued,
               (SELECT max(at) FROM play p WHERE p.series_id = e.series_id AND p.season = e.season AND p.episode = e.number) AS seen
             FROM episode e WHERE series_id = ? ORDER BY season DESC, number",
        )
        .bind(series)
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn upcoming(&self, limit: i64) -> Result<Vec<Upcoming>> {
        Ok(sqlx::query_as(
            "SELECT * FROM (
               SELECT 'series' kind, s.id, s.title, e.season, e.number, e.air_date date
               FROM episode e JOIN series s ON s.id = e.series_id WHERE s.monitored AND e.season > 0
               UNION ALL
               SELECT 'movie', id, title, NULL, NULL, release_date FROM movie WHERE monitored AND file IS NULL)
             WHERE date >= strftime('%Y-%m-%dT%H:%M:%SZ','now') ORDER BY date LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn history(&self, movie: Option<i64>, limit: i64) -> Result<Vec<Event>> {
        Ok(sqlx::query_as(
            "SELECT h.movie_id, h.series_id, coalesce(m.title, s.title) title, h.season, h.episode,
                    h.event, h.name, h.quality, h.date
             FROM history h LEFT JOIN movie m ON m.id = h.movie_id LEFT JOIN series s ON s.id = h.series_id
             WHERE ?1 IS NULL OR h.movie_id = ?1 ORDER BY h.date DESC, h.id DESC LIMIT ?2",
        )
        .bind(movie)
        .bind(limit)
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn known_movies(&self) -> Result<Vec<Known>> {
        type Row = (i64, String, Option<String>, String, Option<i64>, Option<String>);
        let rows: Vec<Row> = sqlx::query_as("SELECT id, title, original_title, alt_titles, year, meta.titles FROM movie m
             LEFT JOIN meta ON meta.kind = 'movie' AND meta.tmdb_id = m.tmdb_id").fetch_all(&self.db).await?;
        Ok(rows.into_iter().map(|(id, t, o, alt, y, meta)| known(id, t, o, &[Some(alt), meta], y)).collect())
    }

    pub async fn known_series(&self) -> Result<Vec<Known>> {
        type Row = (i64, String, String, Option<i64>, Option<String>);
        let rows: Vec<Row> = sqlx::query_as("SELECT id, title, alt_titles, year, meta.titles FROM series s
             LEFT JOIN meta ON meta.kind = 'series' AND meta.tmdb_id = s.tmdb_id").fetch_all(&self.db).await?;
        Ok(rows.into_iter().map(|(id, t, alt, y, meta)| known(id, t, None, &[Some(alt), meta], y)).collect())
    }

    /// Stored data from TMDB. The second value says whether it is younger than 30 days.
    pub async fn meta(&self, kind: Kind, tmdb_id: i64) -> Result<Option<(Details, bool)>> {
        let row: Option<(String, bool)> =
            sqlx::query_as("SELECT body, fetched > unixepoch() - 30 * 86400 FROM meta WHERE kind = ? AND tmdb_id = ?")
                .bind(kind.name())
                .bind(tmdb_id)
                .fetch_optional(&self.db)
                .await?;
        // An older format is simply downloaded again.
        Ok(row.and_then(|(body, fresh)| serde_json::from_str(&body).ok().map(|d| (d, fresh && body.contains("\"crew\":")))))
    }

    pub async fn save_meta(&self, d: &Details) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO meta (kind, tmdb_id, local_title, titles, body) VALUES (?,?,?,?,?)")
            .bind(d.kind.name())
            .bind(d.tmdb_id)
            .bind(&d.local_title)
            .bind(serde_json::to_string(&d.titles)?)
            .bind(serde_json::to_string(d)?)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// Pairs (TMDB number, our number) of the titles in the library.
    pub async fn owned(&self, kind: Kind) -> Result<Vec<(i64, i64)>> {
        Ok(match kind {
            Kind::Movie => sqlx::query_as("SELECT tmdb_id, id FROM movie"),
            Kind::Series => sqlx::query_as("SELECT tmdb_id, id FROM series WHERE tmdb_id IS NOT NULL"),
        }
        .fetch_all(&self.db)
        .await?)
    }

    /// Adds a title to the monitored ones. An existing one is left alone and its number returned.
    pub async fn add(&self, d: &Details, episodes: &[EpisodeInfo], wish: &Wish) -> Result<(i64, bool)> {
        let genres = serde_json::to_string(&d.genres)?;
        let folder = folder(&d.title, d.year);
        let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
        let new: Option<i64> = match d.kind {
            Kind::Movie => sqlx::query_scalar(
                "INSERT INTO movie (tmdb_id, imdb_id, title, original_title, year, overview, runtime, genres, poster, fanart,
                   monitored, path, release_date, added, origin, want_quality, want_dub)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,1,?11,?12,strftime('%Y-%m-%dT%H:%M:%SZ','now'),'app',?13,?14)
                 ON CONFLICT DO NOTHING RETURNING id",
            )
            .bind(d.tmdb_id).bind(&d.imdb_id).bind(&d.title).bind(&d.original_title).bind(d.year).bind(&d.overview)
            .bind(d.runtime).bind(genres).bind(&d.poster).bind(&d.fanart).bind(format!("{}/{folder}", wish.root.as_deref().unwrap_or("/movies"))).bind(d.available.as_ref().or(d.date.as_ref())),
            Kind::Series => sqlx::query_scalar(
                "INSERT INTO series (tmdb_id, tvdb_id, imdb_id, title, year, overview, genres, poster, fanart, status,
                   monitored, path, added, origin, want_quality, want_dub)
                 SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,1,?11,strftime('%Y-%m-%dT%H:%M:%SZ','now'),'app',?12,?13
                 WHERE NOT EXISTS (SELECT 1 FROM series WHERE tmdb_id = ?1)
                 ON CONFLICT DO NOTHING RETURNING id",
            )
            .bind(d.tmdb_id).bind(d.tvdb_id).bind(&d.imdb_id).bind(&d.title).bind(d.year).bind(&d.overview).bind(genres)
            .bind(&d.poster).bind(&d.fanart).bind(if d.ended { "ended" } else { "continuing" }).bind(format!("{}/{folder}", wish.root.as_deref().unwrap_or("/tv"))),
        }
        .bind(&wish.quality)
        .bind(wish.dub)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(id) = new else {
            let id = match d.kind {
                Kind::Movie => sqlx::query_scalar("SELECT id FROM movie WHERE tmdb_id = ?").bind(d.tmdb_id),
                Kind::Series => sqlx::query_scalar("SELECT id FROM series WHERE tmdb_id = ? OR tvdb_id = ?")
                    .bind(d.tmdb_id)
                    .bind(d.tvdb_id),
            }
            .fetch_one(&mut *tx)
            .await?;
            return Ok((id, false));
        };
        if d.kind == Kind::Movie && wish.monitored == Some(false) {
            sqlx::query("UPDATE movie SET monitored = 0 WHERE id = ?").bind(id).execute(&mut *tx).await?;
        }
        let now = now();
        let last = episodes.iter().map(|e| e.season).max().unwrap_or(0);
        if let (Kind::Series, Some(f)) = (d.kind, wish.follow) {
            sqlx::query("UPDATE series SET follow = ?, monitored = ? WHERE id = ?").bind(f.name()).bind(f != Follow::None).bind(id).execute(&mut *tx).await?;
        }
        for e in episodes {
            let watch = wish.follow.map_or(wish.seasons.contains(&e.season), |f| f.wants(e.season, e.date.as_deref(), &now, last));
            sqlx::query("INSERT OR IGNORE INTO episode (series_id, season, number, title, air_date, monitored) VALUES (?,?,?,?,?,?)")
                .bind(id).bind(e.season).bind(e.number).bind(&e.title).bind(&e.date).bind(watch)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok((id, true))
    }

    /// Removes only a title added in Ransackarr that has no file yet.
    pub async fn remove(&self, kind: Kind, id: i64) -> Result<bool> {
        let done = match kind {
            Kind::Movie => sqlx::query("DELETE FROM movie WHERE id = ? AND origin = 'app' AND file IS NULL"),
            Kind::Series => sqlx::query(
                "DELETE FROM series WHERE id = ? AND origin = 'app'
                 AND NOT EXISTS (SELECT 1 FROM episode WHERE series_id = series.id AND file IS NOT NULL)",
            ),
        }
        .bind(id)
        .execute(&self.db)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// The basis for a search.
    pub async fn target(&self, kind: Kind, id: i64, season: Option<i64>, episode: Option<i64>, scope: Scope) -> Result<Option<Target>> {
        let (only_wanted, browse) = (scope == Scope::Wanted, scope == Scope::All);
        type Row = (String, Option<String>, Option<String>, Option<String>, Option<bool>, Option<i64>, bool, Option<String>, bool);
        let row: Option<Row> = match kind {
            Kind::Movie => sqlx::query_as(
                "SELECT m.title, meta.local_title, m.original_title, m.want_quality, m.want_dub, m.runtime, m.monitored,
                   CASE WHEN m.file IS NULL THEN NULL ELSE coalesce(m.quality, '') END,
                   m.release_date IS NULL OR m.release_date <= strftime('%Y-%m-%dT%H:%M:%SZ','now')
                 FROM movie m LEFT JOIN meta ON meta.kind = 'movie' AND meta.tmdb_id = m.tmdb_id WHERE m.id = ?",
            ),
            Kind::Series => sqlx::query_as(
                "SELECT s.title, meta.local_title, NULL, s.want_quality, s.want_dub, json_extract(meta.body, '$.runtime'), s.monitored, NULL, 1
                 FROM series s LEFT JOIN meta ON meta.kind = 'series' AND meta.tmdb_id = s.tmdb_id WHERE s.id = ?",
            ),
        }
        .bind(id)
        .fetch_optional(&self.db)
        .await?;
        let Some((title, local, original, quality, dub, runtime, monitored, have, released)) = row else { return Ok(None) };
        if only_wanted && !(monitored && released) {
            return Ok(None);
        }
        let profiles = self.profiles().await?;
        let wish = quality.as_deref().unwrap_or("any");
        let profile = profiles.iter().find(|p| p.id == wish).or(profiles.first()).cloned().unwrap_or_else(|| crate::profile::builtin().remove(0));
        // With upgrading turned on, automation also takes episodes below the profile cutoff.
        let improve = only_wanted && kind == Kind::Series && crate::settings::Settings::load(self).await?.upgrades;
        let poor = |q: &Option<String>| improve && q.as_ref().is_some_and(|q| !profile.enough(crate::profile::tier_of(q)));
        let mut t = Target {
            kind: Some(kind),
            id,
            names: [Some(title.clone()), local, original].into_iter().flatten().collect(),
            title,
            profile: Some(profile.clone()),
            dub: dub.unwrap_or(false),
            runtime,
            have,
            browse,
            ..Target::default()
        };
        if kind == Kind::Series {
            let Some(season) = season else { return Ok(None) };
            let rows: Vec<(i64, bool, Option<String>, bool)> = sqlx::query_as(
                "SELECT number, monitored, CASE WHEN file IS NULL THEN NULL ELSE coalesce(quality, '') END, coalesce(air_date <= strftime('%Y-%m-%dT%H:%M:%SZ','now'), 0)
                 FROM episode WHERE series_id = ? AND season = ? ORDER BY number",
            )
            .bind(id)
            .bind(season)
            .fetch_all(&self.db)
            .await?;
            t.season = Some(season);
            t.season_total = rows.len() as i64;
            t.wanted = match episode {
                Some(e) => vec![e],
                None => rows.iter().filter(|(_, monitored, have, aired)| (browse && have.is_some()) || (poor(have) && *monitored) || (have.is_none() && *aired && (*monitored || !only_wanted))).map(|r| r.0).collect(),
            };
            if t.wanted.is_empty() {
                return Ok(None);
            }
            t.owned = rows.into_iter().filter_map(|r| Some((r.0, r.2?))).collect();
            t.have = episode.and_then(|e| t.owned.iter().find(|o| o.0 == e)).map(|o| o.1.clone());
        }
        Ok(Some(t))
    }

    /// Missing titles, for series by seasons.
    pub async fn missing_list(&self) -> Result<Vec<Missing>> {
        Ok(sqlx::query_as(
            "SELECT 'movie' kind, id, title, poster, NULL season, 1 count, 1 total FROM movie
             WHERE monitored AND file IS NULL AND (release_date IS NULL OR release_date <= strftime('%Y-%m-%dT%H:%M:%SZ','now'))
             UNION ALL
             SELECT 'series', s.id, s.title, s.poster, e.season, sum(e.file IS NULL AND e.monitored), count(*)
             FROM episode e JOIN series s ON s.id = e.series_id
             WHERE s.monitored AND e.season > 0 AND e.air_date <= strftime('%Y-%m-%dT%H:%M:%SZ','now')
             GROUP BY s.id, e.season HAVING sum(e.file IS NULL AND e.monitored) > 0
             ORDER BY 1, 3, 5",
        )
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn missing_seasons(&self, series: i64) -> Result<Vec<i64>> {
        Ok(self.missing_list().await?.into_iter().filter(|m| m.kind == "series" && m.id == series).filter_map(|m| m.season).collect())
    }

    /// Missing titles that have not been searched for the longest.
    pub async fn missing_batch(&self, limit: i64) -> Result<Vec<(Kind, i64, Option<i64>)>> {
        let last: Vec<(String, i64, i64, i64)> = sqlx::query_as("SELECT kind, id, season, at FROM searched").fetch_all(&self.db).await?;
        let at = |m: &Missing| last.iter().find(|l| l.0 == m.kind && l.1 == m.id && l.2 == m.season.unwrap_or(-1)).map_or(0, |l| l.3);
        let mut list = self.missing_list().await?;
        list.sort_by_key(at);
        list.truncate(limit as usize);
        Ok(list.into_iter().map(|m| (if m.kind == "movie" { Kind::Movie } else { Kind::Series }, m.id, m.season)).collect())
    }

    pub async fn searched(&self, kind: Kind, id: i64, season: Option<i64>) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO searched VALUES (?,?,?,unixepoch())")
            .bind(kind.name()).bind(id).bind(season.unwrap_or(-1)).execute(&self.db).await?;
        Ok(())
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

    pub async fn log(&self, t: &Target, episode: Option<i64>, event: &str, name: &str, quality: &str) -> Result<()> {
        let movie = t.kind == Some(Kind::Movie);
        sqlx::query(
            "INSERT INTO history (origin, movie_id, series_id, season, episode, event, name, quality, date)
             VALUES ('app',?,?,?,?,?,?,?,strftime('%Y-%m-%dT%H:%M:%SZ','now'))",
        )
        .bind(movie.then_some(t.id)).bind((!movie).then_some(t.id)).bind(t.season).bind(episode).bind(event).bind(name).bind(quality)
        .execute(&self.db)
        .await?;
        Ok(())
    }

    /// Automation does not pick the same release twice.
    pub async fn already_picked(&self, name: &str) -> Result<bool> {
        Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM history WHERE name = ? AND event = 'grabbed')")
            .bind(name).fetch_one(&self.db).await?)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn start_download(&self, hash: &str, guid: &str, t: &Target, episodes: &[u16], name: &str, seed: bool, tracker: Option<i64>) -> Result<bool> {
        let movie = t.kind == Some(Kind::Movie);
        let done = sqlx::query("INSERT OR IGNORE INTO download (hash, name, movie_id, series_id, season, episodes, seed, replace_all, guid, tracker, moved) VALUES (?,?,?,?,?,?,?,?,?,?,unixepoch())")
            .bind(hash).bind(name).bind(movie.then_some(t.id)).bind((!movie).then_some(t.id)).bind(t.season).bind(serde_json::to_string(episodes)?).bind(seed).bind(t.browse).bind(guid).bind(tracker)
            .execute(&self.db).await?;
        Ok(done.rows_affected() > 0)
    }

    pub async fn drop_download(&self, hash: &str) -> Result<()> {
        sqlx::query("DELETE FROM setting WHERE key = 'last_held_' || ?").bind(hash).execute(&self.db).await?;
        sqlx::query("DELETE FROM download WHERE hash = ?").bind(hash).execute(&self.db).await?;
        Ok(())
    }

    pub async fn downloads(&self) -> Result<Vec<Download>> {
        Ok(sqlx::query_as(
            "SELECT d.hash, d.name, d.movie_id, d.series_id, coalesce(m.title, s.title) title, d.season, d.episodes, d.problem, d.seed, d.moved > 0 AND d.moved <= unixepoch() - ? AS stalled
             FROM download d LEFT JOIN movie m ON m.id = d.movie_id LEFT JOIN series s ON s.id = d.series_id ORDER BY d.added DESC",
        )
        .bind(STALLED)
        .fetch_all(&self.db)
        .await?)
    }

    /// A download by the torrent number together with the original release.
    pub async fn job(&self, hash: &str) -> Result<Option<(Job, Option<String>)>> {
        let Some(job) = self.job_list(true).await?.into_iter().find(|j| j.hash == hash) else { return Ok(None) };
        let guid = sqlx::query_scalar("SELECT guid FROM download WHERE hash = ?").bind(hash).fetch_one(&self.db).await?;
        Ok(Some((job, guid)))
    }

    /// Records whether the torrent is in qBittorrent. Returns whether it has been missing long enough to be forgotten.
    pub async fn absent(&self, hash: &str, absent: bool) -> Result<bool> {
        sqlx::query("UPDATE download SET gone = iif(?2, unixepoch(), 0) WHERE hash = ?1 AND (gone = 0) = ?2").bind(hash).bind(absent).execute(&self.db).await?;
        Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM download WHERE hash = ? AND gone > 0 AND gone <= unixepoch() - ?)").bind(hash).bind(GONE).fetch_one(&self.db).await?)
    }

    pub async fn runtime(&self, movie: i64) -> Result<Option<i64>> {
        Ok(sqlx::query_scalar("SELECT runtime FROM movie WHERE id = ?").bind(movie).fetch_one(&self.db).await?)
    }

    /// Files we do not know the contents of yet: kind, title folder, file, size.
    pub async fn unprobed(&self) -> Result<Vec<(String, String, String, Option<i64>)>> {
        Ok(sqlx::query_as(
            "WITH f(kind, dir, file, size) AS (
               SELECT 'movie', path, file, size FROM movie WHERE file IS NOT NULL
               UNION SELECT 'movie', m.path, v.file, v.size FROM movie_version v JOIN movie m ON m.id = v.movie_id
               UNION SELECT 'series', s.path, e.file, e.size FROM episode e JOIN series s ON s.id = e.series_id WHERE e.file IS NOT NULL)
             SELECT * FROM f WHERE NOT EXISTS (SELECT 1 FROM media WHERE media.path = f.dir || '/' || f.file AND media.size IS f.size) ORDER BY kind, dir, file",
        ).fetch_all(&self.db).await?)
    }

    pub async fn set_media(&self, dir: &str, file: &str, size: Option<i64>, m: &Media) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO media VALUES (?, ?, ?)").bind(format!("{dir}/{file}")).bind(size).bind(serde_json::to_string(m)?).execute(&self.db).await?;
        Ok(())
    }

    /// Data about all videos of a title, the key is the file.
    pub async fn media(&self, dir: &str) -> Result<HashMap<String, Media>> {
        let rows: Vec<(String, String)> = sqlx::query_as("SELECT substr(path, length(?1) + 2), body FROM media WHERE substr(path, 1, length(?1) + 1) = ?1 || '/'").bind(dir).fetch_all(&self.db).await?;
        Ok(rows.into_iter().filter_map(|(f, b)| Some((f, serde_json::from_str::<Media>(&b).ok().filter(|m| m.video.is_some())?))).collect())
    }

    /// Movies not yet checked for belonging to a collection, or with data in another language.
    pub async fn without_collection(&self, lang: &str) -> Result<Vec<i64>> {
        Ok(sqlx::query_scalar("SELECT m.tmdb_id FROM movie m LEFT JOIN meta ON meta.kind = 'movie' AND meta.tmdb_id = m.tmdb_id WHERE json_type(meta.body, '$.collection') IS NULL OR coalesce(json_extract(meta.body, '$.lang'), 'en') <> ?").bind(lang).fetch_all(&self.db).await?)
    }

    /// Collections of the movies in the library that need to be downloaded or refreshed.
    pub async fn old_collections(&self, lang: &str) -> Result<Vec<i64>> {
        Ok(sqlx::query_scalar(
            "SELECT DISTINCT json_extract(meta.body, '$.collection.tmdb_id') part FROM movie m JOIN meta ON meta.kind = 'movie' AND meta.tmdb_id = m.tmdb_id
             WHERE part IS NOT NULL AND NOT EXISTS (SELECT 1 FROM collection c WHERE c.tmdb_id = part AND c.fetched > unixepoch() - 7 * 86400 AND coalesce(json_extract(c.body, '$.lang'), 'en') = ?)",
        ).bind(lang).fetch_all(&self.db).await?)
    }

    pub async fn save_collection(&self, c: &Collection) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO collection (tmdb_id, body) VALUES (?, ?)").bind(c.tmdb_id).bind(serde_json::to_string(c)?).execute(&self.db).await?;
        Ok(())
    }

    /// Only collections with something in the library.
    pub async fn collections(&self) -> Result<Vec<Collection>> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT body FROM collection WHERE tmdb_id IN (SELECT json_extract(meta.body, '$.collection.tmdb_id') FROM movie m JOIN meta ON meta.kind = 'movie' AND meta.tmdb_id = m.tmdb_id)",
        ).fetch_all(&self.db).await?;
        Ok(rows.iter().filter_map(|b| serde_json::from_str(b).ok()).collect())
    }

    /// Records the progress. Returns whether the download has been stuck for too long. A paused one (`waiting`) is not stuck.
    pub async fn progress(&self, hash: &str, progress: f64, waiting: bool) -> Result<bool> {
        sqlx::query("UPDATE download SET progress = ?2, moved = unixepoch() WHERE hash = ?1 AND (progress <> ?2 OR moved = 0 OR ?3)")
            .bind(hash).bind(progress).bind(waiting).execute(&self.db).await?;
        Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM download WHERE hash = ? AND moved <= unixepoch() - ?)")
            .bind(hash).bind(STALLED).fetch_one(&self.db).await?)
    }

    pub async fn known_files(&self, kind: Kind) -> Result<Vec<KnownFile>> {
        type Row = (i64, Option<i64>, String, Option<i64>, String, i64, i64, Option<String>, Option<String>, Option<String>);
        let rows: Vec<Row> = match kind {
            Kind::Movie => sqlx::query_as("SELECT id, tmdb_id, title, year, path, 0, 0, file, quality, languages FROM movie"),
            Kind::Series => sqlx::query_as(
                "SELECT s.id, s.tmdb_id, s.title, s.year, s.path, coalesce(e.season, -1), coalesce(e.number, -1), e.file, e.quality, e.languages
                 FROM series s LEFT JOIN episode e ON e.series_id = s.id",
            ),
        }
        .fetch_all(&self.db)
        .await?;
        Ok(rows.into_iter().map(|(id, tmdb_id, title, year, path, season, number, file, quality, languages)| KnownFile {
            job: Job { hash: String::new(), name: String::new(), kind, id, title, year, path, season: None, episodes: vec![], seed: false, replace: false },
            tmdb_id, season, number, file, quality, languages,
        }).collect())
    }

    pub async fn versions(&self, movie: i64) -> Result<Vec<Version>> {
        Ok(sqlx::query_as("SELECT file, size, quality, languages FROM movie_version WHERE movie_id = ? ORDER BY file").bind(movie).fetch_all(&self.db).await?)
    }

    pub async fn add_version(&self, movie: i64, file: &str, size: i64, quality: &str, languages: &str) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO movie_version (movie_id, file, size, quality, languages) VALUES (?,?,?,?,?)")
            .bind(movie).bind(file).bind(size).bind(quality).bind(languages).execute(&self.db).await?;
        Ok(())
    }

    /// A version that became the main file is no longer another one.
    pub async fn main_versions(&self) -> Result<()> {
        sqlx::query("DELETE FROM movie_version WHERE file = (SELECT file FROM movie WHERE id = movie_id)").execute(&self.db).await?;
        Ok(())
    }

    pub async fn drop_version(&self, movie: i64, file: &str) -> Result<()> {
        sqlx::query("DELETE FROM movie_version WHERE movie_id = ? AND file = ?").bind(movie).bind(file).execute(&self.db).await?;
        Ok(())
    }

    /// Fills in data found in the video, the file does not change.
    pub async fn describe(&self, k: &KnownFile, quality: &str, languages: &str) -> Result<()> {
        match k.job.kind {
            Kind::Movie => sqlx::query("UPDATE movie SET quality = ?, languages = ? WHERE id = ?").bind(quality).bind(languages).bind(k.job.id),
            Kind::Series => sqlx::query("UPDATE episode SET quality = ?, languages = ? WHERE series_id = ? AND season = ? AND number = ?")
                .bind(quality).bind(languages).bind(k.job.id).bind(k.season).bind(k.number),
        }
        .execute(&self.db).await?;
        Ok(())
    }

    pub async fn clear_file(&self, job: &Job, season: i64, number: i64) -> Result<()> {
        match job.kind {
            Kind::Movie => sqlx::query("UPDATE movie SET file = NULL, size = NULL, quality = NULL, languages = NULL WHERE id = ?").bind(job.id),
            Kind::Series => sqlx::query("UPDATE episode SET file = NULL, size = NULL, quality = NULL, languages = NULL WHERE series_id = ? AND season = ? AND number = ?")
                .bind(job.id).bind(season).bind(number),
        }
        .execute(&self.db).await?;
        Ok(())
    }

    /// Adds a title that is already on the disk. Nothing starts downloading for it by itself.
    pub async fn adopt(&self, d: &Details, episodes: &[EpisodeInfo], path: &str) -> Result<i64> {
        let (id, created) = self.add(d, episodes, &Wish { quality: "any".into(), dub: false, seasons: vec![], follow: None, monitored: None, root: None }).await?;
        match d.kind {
            Kind::Movie => sqlx::query("UPDATE movie SET path = ?, monitored = monitored AND NOT ? WHERE id = ?"),
            Kind::Series => sqlx::query("UPDATE series SET path = ?, monitored = monitored OR ? WHERE id = ?"),
        }
        .bind(path).bind(created).bind(id).execute(&self.db).await?;
        Ok(id)
    }

    pub async fn series_to_refresh(&self) -> Result<Vec<ToRefresh>> {
        Ok(sqlx::query_as("SELECT id, tvdb_id, tmdb_id, title, origin FROM series WHERE tmdb_id IS NOT NULL ORDER BY title").fetch_all(&self.db).await?)
    }

    pub async fn movies_to_refresh(&self, all: bool) -> Result<Vec<(i64, i64, String)>> {
        Ok(sqlx::query_as("SELECT id, tmdb_id, title FROM movie WHERE ? OR file IS NULL ORDER BY title").bind(all).fetch_all(&self.db).await?)
    }

    pub async fn set_release(&self, movie: i64, date: Option<&String>) -> Result<()> {
        sqlx::query("UPDATE movie SET release_date = coalesce(?, release_date) WHERE id = ?").bind(date).bind(movie).execute(&self.db).await?;
        Ok(())
    }

    pub async fn known_episodes(&self, series: i64) -> Result<Vec<EpisodeInfo>> {
        Ok(sqlx::query_as("SELECT season, number, title, air_date AS date FROM episode WHERE series_id = ?").bind(series).fetch_all(&self.db).await?)
    }

    /// A new episode is monitored like the rest of the season, a new season like the previous one.
    pub async fn refresh_episodes(&self, series: i64, fresh: &[EpisodeInfo], ended: bool, rename: bool) -> Result<()> {
        let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
        let seasons: Vec<(i64, bool)> = sqlx::query_as("SELECT season, max(monitored) FROM episode WHERE series_id = ? GROUP BY season ORDER BY season")
            .bind(series).fetch_all(&mut *tx).await?;
        let follow: Option<String> = sqlx::query_scalar("SELECT follow FROM series WHERE id = ?").bind(series).fetch_one(&mut *tx).await?;
        let follow = follow.and_then(|f| [Follow::All, Follow::Future, Follow::Last, Follow::None].into_iter().find(|x| x.name() == f));
        let (now, last) = (now(), fresh.iter().map(|e| e.season).chain(seasons.iter().map(|s| s.0)).max().unwrap_or(0));
        for e in fresh {
            let same = seasons.iter().find(|s| s.0 == e.season);
            let watch = same.or_else(|| seasons.iter().rfind(|s| s.0 > 0 && s.0 < e.season && e.season > 0)).is_some_and(|s| s.1);
            let watch = follow.map_or(watch, |f| f.wants(e.season, e.date.as_deref(), &now, last));
            sqlx::query(
                "INSERT INTO episode (series_id, season, number, title, air_date, monitored) VALUES (?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(series_id, season, number) DO UPDATE SET
                   title = CASE WHEN ?7 OR title IS NULL OR title = 'TBA' OR title LIKE '%. epizóda' OR title LIKE 'Episode %' OR title LIKE 'Folge %' OR title LIKE 'Episodio %' THEN coalesce(excluded.title, title) ELSE title END,
                   -- The exact time from Sonarr stays until the date really moves.
                   -- Aired ones do not change, the sources differ in the dates of older episodes.
                   air_date = CASE WHEN excluded.air_date IS NULL OR air_date <= strftime('%Y-%m-%dT%H:%M:%SZ','now')
                     OR abs(julianday(excluded.air_date) - julianday(air_date)) <= 2 THEN air_date ELSE excluded.air_date END",
            )
            .bind(series).bind(e.season).bind(e.number).bind(&e.title).bind(&e.date).bind(watch).bind(rename)
            .execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE series SET status = ? WHERE id = ? AND (? OR status = 'ended')")
            .bind(if ended { "ended" } else { "continuing" }).bind(series).bind(ended).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn episode_title(&self, series: i64, season: i64, number: i64) -> Result<Option<String>> {
        Ok(sqlx::query_scalar("SELECT title FROM episode WHERE series_id = ? AND season = ? AND number = ?").bind(series).bind(season).bind(number).fetch_optional(&self.db).await?.flatten())
    }

    /// The file has a new name, the data about it stays.
    pub async fn rename_file(&self, job: &Job, old: &str, new: &str) -> Result<()> {
        let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
        if job.kind == Kind::Movie {
            sqlx::query("UPDATE movie SET file = ? WHERE id = ? AND file = ?").bind(new).bind(job.id).bind(old).execute(&mut *tx).await?;
            sqlx::query("UPDATE movie_version SET file = ? WHERE movie_id = ? AND file = ?").bind(new).bind(job.id).bind(old).execute(&mut *tx).await?;
        } else {
            sqlx::query("UPDATE episode SET file = ? WHERE series_id = ? AND file = ?").bind(new).bind(job.id).bind(old).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE OR REPLACE media SET path = ? WHERE path = ?").bind(format!("{}/{new}", job.path)).bind(format!("{}/{old}", job.path)).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn move_title(&self, kind: Kind, id: i64, old: &str, new: &str) -> Result<()> {
        let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
        match kind {
            Kind::Movie => sqlx::query("UPDATE movie SET path = ? WHERE id = ?"),
            Kind::Series => sqlx::query("UPDATE series SET path = ? WHERE id = ?"),
        }.bind(new).bind(id).execute(&mut *tx).await?;
        sqlx::query("UPDATE OR REPLACE media SET path = ?2 || substr(path, length(?1) + 1) WHERE substr(path, 1, length(?1) + 1) = ?1 || '/'").bind(old).bind(new).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn set_assign(&self, hash: &str, list: &[crate::manage::Assign]) -> Result<()> {
        sqlx::query("UPDATE download SET assign = ?, problem = NULL WHERE hash = ?").bind(serde_json::to_string(list)?).bind(hash).execute(&self.db).await?;
        Ok(())
    }

    pub async fn assigned(&self, hash: &str) -> Result<Option<Vec<crate::manage::Assign>>> {
        let raw: Option<Option<String>> = sqlx::query_scalar("SELECT assign FROM download WHERE hash = ?").bind(hash).fetch_optional(&self.db).await?;
        Ok(raw.flatten().map(|r| serde_json::from_str(&r)).transpose()?)
    }

    /// The user added the torrent, Ransackarr does not look for a replacement for it.
    pub async fn no_release(&self, hash: &str) -> Result<()> {
        sqlx::query("UPDATE download SET guid = NULL WHERE hash = ?").bind(hash).execute(&self.db).await?;
        Ok(())
    }

    pub async fn has_release(&self, hash: &str) -> Result<bool> {
        Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM download WHERE hash = ? AND guid IS NOT NULL)").bind(hash).fetch_one(&self.db).await?)
    }

    /// Also those that wait for attention.
    pub async fn all_jobs(&self) -> Result<Vec<Job>> {
        self.job_list(true).await
    }

    /// The file is no longer in the library. The second episode of the same file is not monitored either.
    pub async fn forget_file(&self, kind: Kind, id: i64, file: &str) -> Result<()> {
        let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
        if kind == Kind::Movie {
            sqlx::query("UPDATE movie SET file = NULL, size = NULL, quality = NULL, languages = NULL, monitored = 0 WHERE id = ? AND file = ?").bind(id).bind(file).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM movie_version WHERE movie_id = ? AND file = ?").bind(id).bind(file).execute(&mut *tx).await?;
        } else {
            sqlx::query("UPDATE episode SET file = NULL, size = NULL, quality = NULL, languages = NULL, monitored = 0 WHERE series_id = ? AND file = ?").bind(id).bind(file).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// A deleted title is not monitored, automation would download it again right away otherwise.
    pub async fn unwatch(&self, kind: Kind, id: i64, season: Option<i64>, episode: Option<i64>) -> Result<()> {
        match kind {
            Kind::Movie => sqlx::query("UPDATE movie SET monitored = 0 WHERE id = ?1"),
            Kind::Series => sqlx::query("UPDATE episode SET monitored = 0 WHERE series_id = ?1 AND (?2 IS NULL OR season = ?2) AND (?3 IS NULL OR number = ?3)"),
        }.bind(id).bind(season).bind(episode).execute(&self.db).await?;
        Ok(())
    }

    pub async fn erase_title(&self, kind: Kind, id: i64, path: &str) -> Result<()> {
        let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
        match kind {
            Kind::Movie => sqlx::query("DELETE FROM movie WHERE id = ?"),
            Kind::Series => sqlx::query("DELETE FROM series WHERE id = ?"),
        }.bind(id).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM media WHERE substr(path, 1, length(?1) + 1) = ?1 || '/'").bind(path).execute(&mut *tx).await?;
        for q in ["DELETE FROM waiting WHERE kind = ? AND id = ?", "DELETE FROM searched WHERE kind = ? AND id = ?"] {
            sqlx::query(q).bind(kind.name()).bind(id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The first wait applies, another find does not extend it.
    pub async fn wait(&self, kind: Kind, id: i64, season: Option<i64>, name: &str, secs: i64) -> Result<bool> {
        Ok(sqlx::query("INSERT OR IGNORE INTO waiting VALUES (?, ?, ?, ?, unixepoch() + ?)").bind(kind.name()).bind(id).bind(season.unwrap_or(-1)).bind(name).bind(secs)
            .execute(&self.db).await?.rows_affected() > 0)
    }

    pub async fn waits(&self, kind: Kind, id: i64, season: Option<i64>) -> Result<bool> {
        Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM waiting WHERE kind = ? AND id = ? AND season = ?)").bind(kind.name()).bind(id).bind(season.unwrap_or(-1)).fetch_one(&self.db).await?)
    }

    pub async fn stop_waiting(&self, kind: Kind, id: i64, season: Option<i64>) -> Result<()> {
        sqlx::query("DELETE FROM waiting WHERE kind = ? AND id = ? AND season = ?").bind(kind.name()).bind(id).bind(season.unwrap_or(-1)).execute(&self.db).await?;
        Ok(())
    }

    pub async fn waiting(&self, due: bool) -> Result<Vec<Waiting>> {
        Ok(sqlx::query_as(
            "SELECT w.*, coalesce(m.title, s.title) title FROM waiting w LEFT JOIN movie m ON w.kind = 'movie' AND m.id = w.id LEFT JOIN series s ON w.kind = 'series' AND s.id = w.id
             WHERE coalesce(m.id, s.id) IS NOT NULL AND (NOT ? OR until <= unixepoch()) ORDER BY until",
        ).bind(due).fetch_all(&self.db).await?)
    }

    /// The age of a release in seconds. An unknown or future time is `None`.
    pub async fn age(&self, published: &str) -> Result<Option<i64>> {
        let age: Option<i64> = sqlx::query_scalar("SELECT unixepoch() - unixepoch(?)").bind(published).fetch_one(&self.db).await?;
        Ok(age.filter(|a| *a >= 0))
    }

    pub async fn jobs(&self) -> Result<Vec<Job>> {
        self.job_list(false).await
    }

    async fn job_list(&self, all: bool) -> Result<Vec<Job>> {
        type Row = (String, String, Option<i64>, Option<i64>, String, Option<i64>, String, Option<i64>, String, bool, bool);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT d.hash, d.name, d.movie_id, d.series_id, coalesce(m.title, s.title), coalesce(m.year, s.year), coalesce(m.path, s.path), d.season, d.episodes, d.seed, d.replace_all
             FROM download d LEFT JOIN movie m ON m.id = d.movie_id LEFT JOIN series s ON s.id = d.series_id
             WHERE ? OR d.problem IS NULL ORDER BY d.added",
        )
        .bind(all)
        .fetch_all(&self.db)
        .await?;
        Ok(rows.into_iter().filter_map(|(hash, name, movie, series, title, year, path, season, episodes, seed, replace)| {
            let (kind, id) = movie.map(|m| (Kind::Movie, m)).or(series.map(|s| (Kind::Series, s)))?;
            Some(Job { hash, name, kind, id, title, year, path, season, episodes: serde_json::from_str(&episodes).unwrap_or_default(), seed, replace })
        }).collect())
    }

    /// The download is settled, the torrent keeps seeding.
    pub async fn keep_seeding(&self, hash: &str) -> Result<()> {
        let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("INSERT OR REPLACE INTO seeding (hash, name, movie_id, series_id, season, tracker) SELECT hash, name, movie_id, series_id, season, tracker FROM download WHERE hash = ?").bind(hash).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM download WHERE hash = ?").bind(hash).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn seeding(&self) -> Result<Vec<Seeding>> {
        Ok(sqlx::query_as(
            "SELECT x.hash, x.name, x.movie_id, x.series_id, coalesce(m.title, s.title) title, x.season,
             json_extract(t.options, '$.seed_ratio') + 0.0 goal_ratio, json_extract(t.options, '$.seed_hours') + 0.0 goal_hours
             FROM seeding x LEFT JOIN tracker t ON t.id = x.tracker LEFT JOIN movie m ON m.id = x.movie_id LEFT JOIN series s ON s.id = x.series_id ORDER BY title",
        )
        .fetch_all(&self.db)
        .await?)
    }

    /// The same as `absent`, for a torrent that is only seeding now.
    pub async fn seed_absent(&self, hash: &str, absent: bool) -> Result<bool> {
        sqlx::query("UPDATE seeding SET gone = iif(?2, unixepoch(), 0) WHERE hash = ?1 AND (gone = 0) = ?2").bind(hash).bind(absent).execute(&self.db).await?;
        Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM seeding WHERE hash = ? AND gone > 0 AND gone <= unixepoch() - ?)").bind(hash).bind(GONE).fetch_one(&self.db).await?)
    }

    pub async fn drop_seeding(&self, hash: &str) -> Result<()> {
        sqlx::query("DELETE FROM seeding WHERE hash = ?").bind(hash).execute(&self.db).await?;
        Ok(())
    }

    /// Records the reason why a download was not stored. `None` allows a new attempt.
    pub async fn problem(&self, hash: &str, text: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE download SET problem = ? WHERE hash = ?").bind(text).bind(hash).execute(&self.db).await?;
        Ok(())
    }

    /// The current state of a movie or episodes, only of those the library knows.
    pub async fn have(&self, job: &Job, season: i64, numbers: &[i64]) -> Result<Vec<Have>> {
        Ok(match job.kind {
            Kind::Movie => sqlx::query_as("SELECT file, quality FROM movie WHERE id = ?").bind(job.id),
            Kind::Series => sqlx::query_as("SELECT file, quality FROM episode WHERE series_id = ? AND season = ? AND number IN (SELECT value FROM json_each(?))")
                .bind(job.id).bind(season).bind(serde_json::to_string(numbers)?),
        }
        .fetch_all(&self.db)
        .await?)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn set_file(&self, job: &Job, season: i64, numbers: &[i64], file: &str, size: i64, quality: &str, languages: &str) -> Result<()> {
        let q = match job.kind {
            Kind::Movie => sqlx::query("UPDATE movie SET file = ?1, size = ?2, quality = ?3, languages = ?4 WHERE id = ?5")
                .bind(file).bind(size).bind(quality).bind(languages).bind(job.id),
            Kind::Series => sqlx::query(
                "UPDATE episode SET file = ?1, size = ?2, quality = ?3, languages = ?4
                 WHERE series_id = ?5 AND season = ?6 AND number IN (SELECT value FROM json_each(?7))",
            )
            .bind(file).bind(size).bind(quality).bind(languages).bind(job.id).bind(season).bind(serde_json::to_string(numbers)?),
        };
        q.execute(&self.db).await?;
        Ok(())
    }

    pub async fn uses_file(&self, job: &Job, file: &str) -> Result<bool> {
        Ok(match job.kind {
            Kind::Movie => sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM movie WHERE id = ? AND file = ?)"),
            Kind::Series => sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM episode WHERE series_id = ? AND file = ?)"),
        }
        .bind(job.id).bind(file).fetch_one(&self.db).await?)
    }

    /// The season folder by the episodes that are already in it.
    pub async fn season_folder(&self, series: i64, season: i64) -> Result<String> {
        let used: Option<String> = sqlx::query_scalar(
            "SELECT substr(file, 1, instr(file, '/') - 1) FROM episode WHERE series_id = ? AND season = ? AND instr(file, '/') > 1 LIMIT 1",
        )
        .bind(series).bind(season).fetch_optional(&self.db).await?;
        Ok(used.unwrap_or_else(|| if season == 0 { "Specials".into() } else { format!("Season {season}") }))
    }

    /// Whether the same movie or one of the episodes is already downloading. An empty list of episodes is the whole season.
    pub async fn downloading(&self, t: &Target, episodes: &[u16]) -> Result<bool> {
        Ok(self.downloads().await?.iter().any(|d| {
            if t.kind == Some(Kind::Movie) {
                return d.movie_id == Some(t.id);
            }
            let theirs: Vec<u16> = serde_json::from_str(&d.episodes).unwrap_or_default();
            d.series_id == Some(t.id) && d.season == t.season
                && (theirs.is_empty() || episodes.is_empty() || theirs.iter().any(|e| episodes.contains(e)))
        }))
    }

    pub async fn blocked(&self) -> Result<HashSet<String>> {
        Ok(sqlx::query_scalar("SELECT guid FROM blocklist").fetch_all(&self.db).await?.into_iter().collect())
    }

    pub async fn blocklist(&self) -> Result<Vec<Blocked>> {
        Ok(sqlx::query_as("SELECT * FROM blocklist ORDER BY added DESC").fetch_all(&self.db).await?)
    }

    pub async fn block(&self, guid: &str, title: &str) -> Result<()> {
        sqlx::query("INSERT OR IGNORE INTO blocklist (guid, title) VALUES (?,?)").bind(guid).bind(title).execute(&self.db).await?;
        Ok(())
    }

    pub async fn unblock(&self, guid: &str) -> Result<()> {
        sqlx::query("DELETE FROM blocklist WHERE guid = ?").bind(guid).execute(&self.db).await?;
        Ok(())
    }

    pub async fn change(&self, kind: Kind, id: i64, c: &Change) -> Result<bool> {
        if let Some(q) = &c.quality {
            self.check_profile(q).await?;
        }
        if let (Kind::Series, Some(f)) = (kind, c.follow) {
            let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
            let all: Vec<(i64, i64, Option<String>)> = sqlx::query_as("SELECT id, season, air_date FROM episode WHERE series_id = ?").bind(id).fetch_all(&mut *tx).await?;
            let (now, last) = (now(), all.iter().map(|e| e.1).max().unwrap_or(0));
            for (e, season, date) in all {
                sqlx::query("UPDATE episode SET monitored = ? WHERE id = ?").bind(f.wants(season, date.as_deref(), &now, last)).bind(e).execute(&mut *tx).await?;
            }
            let done = sqlx::query("UPDATE series SET follow = ?, monitored = ? WHERE id = ?").bind(f.name()).bind(f != Follow::None).bind(id).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(done.rows_affected() > 0);
        }
        if kind == Kind::Series && c.season.is_some() {
            let done = sqlx::query("UPDATE episode SET monitored = coalesce(?1, monitored) WHERE series_id = ?2 AND season = ?3 AND (?4 IS NULL OR number = ?4)")
                .bind(c.monitored).bind(id).bind(c.season).bind(c.episode).execute(&self.db).await?;
            return Ok(done.rows_affected() > 0);
        }
        let done = match kind {
            Kind::Movie => sqlx::query("UPDATE movie SET monitored = coalesce(?1, monitored), want_quality = coalesce(?2, want_quality), want_dub = coalesce(?3, want_dub) WHERE id = ?4"),
            Kind::Series => sqlx::query("UPDATE series SET monitored = coalesce(?1, monitored), want_quality = coalesce(?2, want_quality), want_dub = coalesce(?3, want_dub) WHERE id = ?4"),
        }
        .bind(c.monitored).bind(&c.quality).bind(c.dub).bind(id).execute(&self.db).await?;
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
