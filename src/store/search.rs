//! What is missing, what is waited for and what must not be picked.

use super::*;

impl Store {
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
            let all_rows: Vec<(i64, i64, bool, Option<String>, bool)> = sqlx::query_as(
                "SELECT season, number, monitored, CASE WHEN file IS NULL THEN NULL ELSE coalesce(quality, '') END, coalesce(air_date <= strftime('%Y-%m-%dT%H:%M:%SZ','now'), 0)
                 FROM episode WHERE series_id = ? ORDER BY season, number",
            )
            .bind(id)
            .fetch_all(&self.db)
            .await?;
            let is_wanted = |monitored: bool, have: &Option<String>, aired: bool| {
                (browse && have.is_some()) || (poor(have) && monitored) || (have.is_none() && aired && (monitored || !only_wanted))
            };
            // Per-season totals for multi-season packs (aired regular seasons only).
            let mut by_season: std::collections::BTreeMap<i64, (i64, i64)> = Default::default();
            for &(s, _, monitored, ref have, aired) in &all_rows {
                if s > 0 && (aired || have.is_some()) {
                    let entry = by_season.entry(s).or_default();
                    entry.1 += 1;
                    if is_wanted(monitored, have, aired) {
                        entry.0 += 1;
                    }
                }
            }
            t.seasons = by_season.into_iter().map(|(s, (w, tot))| (s, w, tot)).collect();
            if let Some(season) = season {
                let rows: Vec<_> = all_rows.into_iter().filter(|r| r.0 == season).collect();
                t.season = Some(season);
                t.season_total = rows.len() as i64;
                t.wanted = match episode {
                    Some(e) => vec![e],
                    None => rows.iter().filter(|r| is_wanted(r.2, &r.3, r.4)).map(|r| r.1).collect(),
                };
                if t.wanted.is_empty() {
                    return Ok(None);
                }
                t.owned = rows.into_iter().filter_map(|r| Some((r.1, r.3?))).collect();
                t.have = episode.and_then(|e| t.owned.iter().find(|o| o.0 == e)).map(|o| o.1.clone());
            } else {
                if t.seasons.is_empty() || (!browse && t.seasons.iter().all(|s| s.1 == 0)) {
                    return Ok(None);
                }
                t.owned = all_rows.into_iter().filter_map(|r| Some((r.1, r.3?))).collect();
            }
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
}
