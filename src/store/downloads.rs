//! Torrents that are downloading or seeding.

use super::*;

impl Store {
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

    /// Records the progress. Returns whether the download has been stuck for too long. A paused one (`waiting`) is not stuck.
    pub async fn progress(&self, hash: &str, progress: f64, waiting: bool) -> Result<bool> {
        sqlx::query("UPDATE download SET progress = ?2, moved = unixepoch() WHERE hash = ?1 AND (progress <> ?2 OR moved = 0 OR ?3)")
            .bind(hash).bind(progress).bind(waiting).execute(&self.db).await?;
        Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM download WHERE hash = ? AND moved <= unixepoch() - ?)")
            .bind(hash).bind(STALLED).fetch_one(&self.db).await?)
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

    /// Whether the same movie or one of the episodes is already downloading. An empty list of episodes is the whole season.
    pub async fn downloading(&self, t: &Target, episodes: &[u16]) -> Result<bool> {
        Ok(self.downloads().await?.iter().any(|d| {
            if t.kind == Some(Kind::Movie) {
                return d.movie_id == Some(t.id);
            }
            let theirs: Vec<u16> = serde_json::from_str(&d.episodes).unwrap_or_default();
            d.series_id == Some(t.id) && (d.season.is_none() || t.season.is_none() || d.season == t.season)
                && (theirs.is_empty() || episodes.is_empty() || theirs.iter().any(|e| episodes.contains(e)))
        }))
    }
}
