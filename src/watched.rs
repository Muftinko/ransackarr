//! What was watched on the media server and when: for the title pages and for suggestions on what to clean up.
//!
//! Only the title and the time are stored, never who watched it.

use crate::{engine::DAILY, plex::{Play, Plex}, settings::Settings, sync::Ids, tmdb::Kind, web::App};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub(crate) const EVERY: i64 = 600;

/// The plays of one title, everyone together.
#[derive(Debug, PartialEq, Serialize, sqlx::FromRow)]
pub struct Plays {
    pub count: i64,
    pub last: Option<i64>,
    /// How many times it had to be converted.
    #[serde(skip_serializing_if = "none")]
    pub converted: i64,
}

fn none(n: &i64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Server {
    Plex,
    Jellyfin,
}

impl Server {
    fn name(self) -> &'static str {
        if self == Self::Plex { "plex" } else { "jellyfin" }
    }
}

/// The connected media servers.
fn servers(s: &Settings) -> Vec<Server> {
    let jellyfin = !s.jellyfin_url.is_empty() && !s.jellyfin_key.is_empty();
    [(!s.plex_url.is_empty(), Server::Plex), (jellyfin, Server::Jellyfin)].into_iter().filter(|x| x.0).map(|x| x.1).collect()
}

/// Which servers the stored history comes from.
fn from(s: &Settings) -> String {
    servers(s).into_iter().map(Server::name).collect::<Vec<_>>().join(" ")
}

impl App {
    /// A job from the scheduler. A server being down is reported by the Status page, here once a day is enough.
    pub async fn watched_tick(&self, s: &Settings) -> Result<()> {
        if !s.watched || servers(s).is_empty() {
            return Ok(());
        }
        // A newly connected server is read at once.
        let changed = self.store.json::<String>("watched_from").await?.unwrap_or_default() != from(s);
        if !self.store.due("watched", if changed { 60 } else { EVERY }).await? {
            return Ok(());
        }
        // Once a day everything, a title added in the meantime then gets its older plays too.
        let all = self.store.due("watched_all", DAILY).await? || changed;
        if let Err(e) = self.load_watched(s, all).await {
            if all {
                sqlx::query("DELETE FROM setting WHERE key = 'last_watched_all'").execute(&self.store.db).await?;
            }
            if self.store.due("watched_trouble", DAILY).await? {
                self.store.trouble("Watching", &e).await;
            }
        }
        Ok(())
    }

    /// Adds plays that are not stored yet. Returns how many were new. One server being down does not stop the other.
    pub async fn load_watched(&self, s: &Settings, all: bool) -> Result<u64> {
        let (mut added, mut bad) = (0, None);
        for server in servers(s) {
            match self.load_from(server, s, all).await {
                Ok(n) => added += n,
                Err(e) => bad = bad.or(Some(e)),
            }
        }
        if let Some(e) = bad {
            return Err(e);
        }
        self.store.set_json("watched_at", &crate::tracker::time::now()).await?;
        self.store.set_json("watched_from", &from(s)).await?;
        Ok(added)
    }

    async fn load_from(&self, server: Server, s: &Settings, all: bool) -> Result<u64> {
        let like = format!("{}:%", server.name());
        let known: HashSet<(String, i64)> = sqlx::query_as("SELECT id, at FROM play WHERE id LIKE ?").bind(&like).fetch_all(&self.store.db).await?.into_iter().collect();
        // An hour back, a phone may report what was watched offline later than others.
        let since = if all { 0 } else { (known.iter().map(|k| k.1).max().unwrap_or(0) - 3600).max(0) };
        let plays = match server {
            Server::Plex => Plex::new(s)?.plays(since).await?,
            Server::Jellyfin => self.jellyfin_plays(s, since).await?,
        };
        let mut fresh: Vec<Play> = plays.into_iter().filter(|p| !known.contains(&(p.id.clone(), p.at))).collect();
        if fresh.is_empty() {
            return Ok(0);
        }
        // Of several unfinished plays of one item the newest stays.
        fresh.sort_by_key(|p| std::cmp::Reverse(p.at));
        let titles = self.local_titles(match server {
            Server::Plex => Plex::new(s)?.titles().await?,
            Server::Jellyfin => self.jellyfin_titles(s).await?,
        }).await?;
        let mut added = 0;
        let mut tx = self.store.db.begin().await?;
        for p in &fresh {
            if let Some(old) = crate::jellyfin::replaced(&p.id) {
                sqlx::query("DELETE FROM play WHERE id = ? AND at < ?").bind(old).bind(p.at).execute(&mut *tx).await?;
            }
        }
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
        Ok(added)
    }

    /// The number of a title on the media server to the number in our library.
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

    /// Whether the history of all connected servers is loaded. Without it "not watched" would not be true.
    async fn watched_loaded(&self, s: &Settings) -> Result<bool> {
        Ok(self.store.json::<i64>("watched_at").await?.is_some() && self.store.json::<String>("watched_from").await?.unwrap_or_default() == from(s))
    }

    /// `None` when the history was not loaded yet.
    pub async fn plays(&self, kind: Kind, id: i64) -> Result<Option<Plays>> {
        if !self.watched_loaded(&Settings::load(&self.store).await?).await? {
            return Ok(None);
        }
        let sql = if kind == Kind::Movie { "SELECT count(*) count, max(at) last, (SELECT count(*) FROM stream WHERE movie_id = ?1 AND last - at >= 60 AND how ->> 'video') converted FROM play WHERE movie_id = ?1" } else { "SELECT count(*) count, max(at) last, (SELECT count(*) FROM stream WHERE series_id = ?1 AND last - at >= 60 AND how ->> 'video') converted FROM play WHERE series_id = ?1" };
        Ok(Some(sqlx::query_as(sql).bind(id).fetch_one(&self.store.db).await?))
    }

    /// Turned off or a server disconnected: the plays it gave are deleted.
    pub async fn forget_watched(&self, s: &Settings) -> Result<()> {
        for server in [Server::Plex, Server::Jellyfin] {
            if !s.watched || !servers(s).contains(&server) {
                sqlx::query("DELETE FROM stream WHERE server = ?").bind(server.name()).execute(&self.store.db).await?;
                sqlx::query("DELETE FROM play WHERE id LIKE ?").bind(format!("{}:%", server.name())).execute(&self.store.db).await?;
            }
        }
        if s.watched && !servers(s).is_empty() {
            return Ok(());
        }
        sqlx::query("DELETE FROM setting WHERE key IN ('watched_at', 'watched_from', 'last_watched', 'last_watched_all', 'last_watched_trouble')").execute(&self.store.db).await?;
        Ok(())
    }
}

/// A title or season nobody has watched for a long time.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Idle {
    kind: String,
    id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    season: Option<i64>,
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
    /// Titles and old seasons with files that were neither watched nor downloaded for the chosen number of months, the largest first.
    /// Those the user wants to keep are marked. `None` when the history was not loaded yet.
    pub async fn cleanup(&self) -> Result<Option<Cleanup>> {
        let s = Settings::load(&self.store).await?;
        if !self.watched_loaded(&s).await? {
            return Ok(None);
        }
        let months = s.idle_months;
        let span = format!("-{months} months");
        let part = |kind: &str, table: &str, size: &str| format!(
            "SELECT '{kind}' kind, t.id, NULL season, coalesce(meta.local_title, t.title) title, t.year, {size} size,
               (SELECT count(*) FROM play WHERE {kind}_id = t.id) count, (SELECT max(at) FROM play WHERE {kind}_id = t.id) last,
               max(coalesce(CAST(strftime('%s', t.added) AS INTEGER), 0), coalesce((SELECT max(CAST(strftime('%s', date) AS INTEGER)) FROM history WHERE {kind}_id = t.id AND event IN {FRESH}), 0)) fresh,
               EXISTS (SELECT 1 FROM kept WHERE {kind}_id = t.id) kept
             FROM {table} t LEFT JOIN meta ON meta.kind = '{kind}' AND meta.tmdb_id = t.tmdb_id
             WHERE NOT EXISTS (SELECT 1 FROM download WHERE {kind}_id = t.id)");
        let whole_sql = format!("SELECT * FROM ({} UNION ALL {}) WHERE size > 0 AND max(fresh, coalesce(last, 0)) < CAST(strftime('%s', 'now', ?) AS INTEGER)",
            part("movie", "movie", "coalesce(t.size, 0) + (SELECT coalesce(sum(size), 0) FROM movie_version WHERE movie_id = t.id)"),
            part("series", "series", "(SELECT coalesce(sum(size), 0) FROM episode WHERE series_id = t.id)"));
        let mut titles: Vec<Idle> = sqlx::query_as(sqlx::AssertSqlSafe(whole_sql)).bind(&span).fetch_all(&self.store.db).await?;
        let idle_series: HashSet<i64> = titles.iter().filter(|t| t.kind == "series").map(|t| t.id).collect();
        // For active series, suggest individual seasons that have gone unwatched for long enough.
        let season_sql = format!(
            "SELECT * FROM (
               SELECT 'series' kind, t.id, e.season season, coalesce(meta.local_title, t.title) title, t.year, coalesce(sum(e.size), 0) size,
                 (SELECT count(*) FROM play WHERE series_id = t.id AND season = e.season) count,
                 (SELECT max(at) FROM play WHERE series_id = t.id AND season = e.season) last,
                 max(coalesce(CAST(strftime('%s', t.added) AS INTEGER), 0), coalesce((SELECT max(CAST(strftime('%s', date) AS INTEGER)) FROM history WHERE series_id = t.id AND season = e.season AND event IN {FRESH}), 0)) fresh,
                 EXISTS (SELECT 1 FROM kept WHERE series_id = t.id) OR EXISTS (SELECT 1 FROM kept_season WHERE series_id = t.id AND season = e.season) kept
               FROM episode e JOIN series t ON t.id = e.series_id LEFT JOIN meta ON meta.kind = 'series' AND meta.tmdb_id = t.tmdb_id
               WHERE e.file IS NOT NULL AND NOT EXISTS (SELECT 1 FROM download d WHERE d.series_id = t.id AND (d.season IS NULL OR d.season = e.season))
               GROUP BY t.id, e.season
             ) WHERE size > 0 AND max(fresh, coalesce(last, 0)) < CAST(strftime('%s', 'now', ?) AS INTEGER)");
        let seasons: Vec<Idle> = sqlx::query_as(sqlx::AssertSqlSafe(season_sql)).bind(&span).fetch_all(&self.store.db).await?;
        titles.extend(seasons.into_iter().filter(|x| !idle_series.contains(&x.id)));
        titles.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.title.cmp(&b.title)).then_with(|| a.season.cmp(&b.season)));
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

    /// A kept season is no longer suggested.
    pub async fn keep_season(&self, id: i64, season: i64, on: bool) -> Result<()> {
        let sql = if on { "INSERT OR IGNORE INTO kept_season (series_id, season) VALUES (?, ?)" } else { "DELETE FROM kept_season WHERE series_id = ? AND season = ?" };
        sqlx::query(sql).bind(id).bind(season).execute(&self.store.db).await?;
        Ok(())
    }
}

/// One side of a stream: the file, or what the server makes of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Side {
    /// 2160, 1080, 720, 576 or 480.
    pub height: Option<i64>,
    pub video: Option<String>,
    pub sound: Option<String>,
    pub kbps: Option<i64>,
}

impl Side {
    pub(crate) fn new(width: Option<i64>, height: Option<i64>, video: Option<&str>, audio: Option<&str>, channels: Option<i64>, kbps: Option<i64>) -> Self {
        // A wide movie has fewer lines, it is judged by the width too.
        let lines = height.unwrap_or(0).max(width.unwrap_or(0) * 9 / 16);
        let height = [(1500, 2160), (900, 1080), (620, 720), (520, 576), (1, 480)].into_iter().find(|x| lines >= x.0).map(|x| x.1);
        Self { height, video: codec(video), sound: sound(audio, channels), kbps: kbps.filter(|k| *k > 0) }
    }
}

pub(crate) fn codec(name: Option<&str>) -> Option<String> {
    let name = name?.trim().to_lowercase();
    Some(match name.as_str() { "" => return None, "h264" | "avc" => "H.264".into(), "h265" | "hevc" => "HEVC".into(), "mpeg2video" => "MPEG-2".into(), _ => name.to_uppercase() })
}

pub(crate) fn sound(name: Option<&str>, channels: Option<i64>) -> Option<String> {
    let name = name.map(str::trim).filter(|n| !n.is_empty())?.to_uppercase().replace("DCA-MA", "DTS-HD MA").replace("DCA", "DTS");
    Some(match channels { Some(8) => name + " 7.1", Some(6) => name + " 5.1", Some(2) => name + " 2.0", Some(1) => name + " 1.0", _ => name })
}

/// How a title is sent. Without a target the file goes out as it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Stream {
    pub source: Side,
    pub target: Option<Side>,
    /// What had to be converted. When nothing, only the container changes.
    pub video: bool,
    pub audio: bool,
    /// Subtitles are drawn into the picture, which is a frequent reason of a conversion.
    pub subtitles: bool,
    pub hardware: bool,
    pub reasons: Vec<String>,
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
    pub how: Stream,
    #[serde(skip)]
    pub session: String,
}

impl App {
    /// Titles from our library playing now. An unavailable server plays nothing.
    pub async fn playing(&self) -> Result<Vec<Playing>> {
        let s = Settings::load(&self.store).await?;
        let on = servers(&s);
        let plex = async { if on.contains(&Server::Plex) { Plex::quick(&s)?.now().await } else { Ok(vec![]) } };
        let jellyfin = async { if on.contains(&Server::Jellyfin) { self.jellyfin_now(&s).await } else { Ok(vec![]) } };
        let (plex, jellyfin) = tokio::join!(plex, jellyfin);
        let list: Vec<_> = plex.unwrap_or_default().into_iter().chain(jellyfin.unwrap_or_default()).collect();
        if list.is_empty() {
            return Ok(vec![]);
        }
        let titles = self.local_titles(list.iter().map(|n| (n.play.title.clone(), n.kind, n.ids.clone())).collect()).await?;
        let mut out: Vec<Playing> = vec![];
        for n in list {
            let Some(&(kind, id)) = titles.get(&n.play.title) else { continue };
            let sql = if kind == Kind::Movie { "SELECT coalesce(local_title, title) FROM movie m LEFT JOIN meta ON meta.kind = 'movie' AND meta.tmdb_id = m.tmdb_id WHERE id = ?" }
                else { "SELECT coalesce(local_title, title) FROM series s LEFT JOIN meta ON meta.kind = 'series' AND meta.tmdb_id = s.tmdb_id WHERE id = ?" };
            let title = sqlx::query_scalar(sql).bind(id).fetch_one(&self.store.db).await?;
            out.push(Playing { kind, id, part: n.play.part, title, at: n.at, length: n.length, paused: n.paused, how: n.how, session: n.session });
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

/// Streams that are running: the session, its record and when it was last seen.
pub type Open = HashMap<String, (i64, i64)>;

#[derive(Debug, Serialize)]
pub struct Stats {
    /// Where the history begins.
    pub since: Option<i64>,
    /// When, whether it is a movie, and the number of the title. The page sums it up in the time zone of the viewer.
    pub plays: Vec<(i64, bool, i64)>,
    pub streams: Vec<Sent>,
    pub titles: Vec<(bool, i64, String)>,
}

#[derive(Debug, Serialize)]
pub struct Sent {
    pub at: i64,
    pub movie: bool,
    pub id: i64,
    pub how: Stream,
}

impl App {
    pub async fn stats(&self) -> Result<Option<Stats>> {
        if !self.watched_loaded(&Settings::load(&self.store).await?).await? {
            return Ok(None);
        }
        let db = &self.store.db;
        let plays: Vec<(i64, bool, i64)> = sqlx::query_as("SELECT at, movie_id IS NOT NULL, coalesce(movie_id, series_id) FROM play ORDER BY at").fetch_all(db).await?;
        let rows: Vec<(i64, bool, i64, String)> = sqlx::query_as("SELECT at, movie_id IS NOT NULL, coalesce(movie_id, series_id), how FROM stream WHERE last - at >= 60 ORDER BY at").fetch_all(db).await?;
        let streams = rows.into_iter().filter_map(|(at, movie, id, how)| Some(Sent { at, movie, id, how: serde_json::from_str(&how).ok()? })).collect();
        let titles = sqlx::query_as(
            "SELECT 1, t.id, coalesce(local_title, t.title) FROM movie t LEFT JOIN meta ON meta.kind = 'movie' AND meta.tmdb_id = t.tmdb_id WHERE t.id IN (SELECT movie_id FROM play UNION SELECT movie_id FROM stream)
             UNION ALL SELECT 0, t.id, coalesce(local_title, t.title) FROM series t LEFT JOIN meta ON meta.kind = 'series' AND meta.tmdb_id = t.tmdb_id WHERE t.id IN (SELECT series_id FROM play UNION SELECT series_id FROM stream)").fetch_all(db).await?;
        Ok(Some(Stats { since: plays.first().map(|p| p.0), plays, streams, titles }))
    }

    /// Servers forget how they sent a title, so it is noted down while it plays.
    pub async fn watch_streams(self) {
        let mut open = Open::new();
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            if let Err(e) = self.note_streams(&mut open).await {
                eprintln!("streams: {e:#}");
            }
        }
    }

    pub async fn note_streams(&self, open: &mut Open) -> Result<()> {
        if !Settings::load(&self.store).await?.watched {
            return Ok(());
        }
        let now = crate::tracker::time::now();
        // A pause or an outage for a while does not begin a new record.
        open.retain(|_, (_, last)| now - *last < 1800);
        for p in self.playing().await? {
            let server = p.session.split(' ').next().unwrap_or_default().to_string();
            if let Some((id, last)) = open.get_mut(&p.session) {
                *last = now;
                // A conversion that came later or changed is the one worth remembering.
                let how = (p.how.video || p.how.audio).then(|| serde_json::to_string(&p.how)).transpose()?;
                let known = sqlx::query("UPDATE stream SET last = ?, how = CASE WHEN ? OR NOT (how ->> 'video') THEN coalesce(?, how) ELSE how END WHERE id = ?").bind(now).bind(p.how.video).bind(how).bind(*id).execute(&self.store.db).await?;
                if known.rows_affected() > 0 {
                    continue;
                }
            }
            let (movie, series) = if p.kind == Kind::Movie { (Some(p.id), None) } else { (None, Some(p.id)) };
            let id = sqlx::query("INSERT INTO stream (server, movie_id, series_id, season, episode, at, last, how) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
                .bind(server).bind(movie).bind(series).bind(p.part.map(|x| x.0)).bind(p.part.map(|x| x.1)).bind(now).bind(now).bind(serde_json::to_string(&p.how)?).execute(&self.store.db).await?.last_insert_rowid();
            open.insert(p.session, (id, now));
        }
        Ok(())
    }
}
