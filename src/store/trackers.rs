//! Trackers and how they are doing.

use super::*;

impl Store {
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
}
