//! Movies, series, their details and collections.

use super::*;

impl Store {
    pub async fn movies(&self) -> Result<Vec<MovieCard>> {
        Ok(sqlx::query_as(
            "SELECT id, m.tmdb_id, title, local_title, year, poster, fanart, monitored, file IS NOT NULL AS has_file, quality, added,
               size + (SELECT coalesce(sum(v.size), 0) FROM movie_version v WHERE v.movie_id = m.id) AS size, release_date,
               release_date IS NULL OR release_date <= strftime('%Y-%m-%dT%H:%M:%SZ','now') AS released,
               EXISTS (SELECT 1 FROM download d WHERE d.movie_id = m.id) AS queued,
               (SELECT max(at) FROM play p WHERE p.movie_id = m.id) AS seen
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
        Ok(sqlx::query_as("SELECT s.*, local_title, json_extract(meta.body, '$.fanart') art, (SELECT max(at) FROM play p WHERE p.series_id = s.id) AS seen FROM series s LEFT JOIN meta ON meta.kind = 'series' AND meta.tmdb_id = s.tmdb_id
             ORDER BY title COLLATE NOCASE").fetch_all(&self.db).await?)
    }

    pub async fn series_one(&self, id: i64) -> Result<Option<Series>> {
        Ok(sqlx::query_as("SELECT s.*, local_title, json_extract(meta.body, '$.fanart') art, (SELECT max(at) FROM play p WHERE p.series_id = s.id) AS seen FROM series s LEFT JOIN meta ON meta.kind = 'series' AND meta.tmdb_id = s.tmdb_id
             WHERE s.id = ?").bind(id).fetch_optional(&self.db).await?)
    }

    /// Counts only aired episodes or those that already have a file. Leaves out specials.
    pub async fn seasons(&self) -> Result<Vec<Season>> {
        Ok(sqlx::query_as(
            "SELECT series_id, season, count(*) total, count(file) have, sum(file IS NULL AND monitored) wanted, coalesce(sum(size), 0) size,
               EXISTS (SELECT 1 FROM download d WHERE d.series_id = episode.series_id AND (d.season IS NULL OR d.season = episode.season)) AS queued FROM episode
             WHERE season > 0 AND (file IS NOT NULL OR air_date <= strftime('%Y-%m-%dT%H:%M:%SZ','now'))
             GROUP BY series_id, season ORDER BY series_id, season",
        )
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn episodes(&self, series: i64) -> Result<Vec<Episode>> {
        Ok(sqlx::query_as(
            "SELECT season, number, title, air_date, monitored, file IS NOT NULL AS has_file, quality, languages, file, size,
               EXISTS (SELECT 1 FROM download d WHERE d.series_id = e.series_id AND (d.season IS NULL OR d.season = e.season)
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

    pub async fn runtime(&self, movie: i64) -> Result<Option<i64>> {
        Ok(sqlx::query_scalar("SELECT runtime FROM movie WHERE id = ?").bind(movie).fetch_one(&self.db).await?)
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
