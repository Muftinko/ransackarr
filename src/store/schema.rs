//! The steps that build the database. A finished step never changes, a new one is added.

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

/// Seasons the user wants to keep out of cleanup suggestions.
const V23: &str = "
BEGIN;
CREATE TABLE kept_season (
  series_id INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
  season INTEGER NOT NULL,
  PRIMARY KEY (series_id, season)
) WITHOUT ROWID;
PRAGMA user_version = 23;
COMMIT;
";

/// The steps that create the current database. The order is the version number, a finished step never changes.
pub(super) const STEPS: [&str; 23] = [SCHEMA, V2, V3, V4, V5, V6, V7, V8, V9, V10, V11, V12, V13, V14, V15, V16, V17, V18, V19, V20, V21, V22, V23];

/// The number of the latest schema.
pub const SCHEMA_VERSION: i64 = STEPS.len() as i64;
