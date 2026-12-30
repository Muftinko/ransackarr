//! Files in the library and what is in them.

use super::*;

impl Store {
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
}
