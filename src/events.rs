//! What the server is doing: running jobs, the schedule and the event log.

use crate::{engine, settings::Settings, store::Store, web::App};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{LazyLock, Mutex, atomic::{AtomicU64, Ordering}},
    time::{SystemTime, UNIX_EPOCH},
};

static NOW: Mutex<BTreeMap<u64, (String, u64)>> = Mutex::new(BTreeMap::new());
static NEXT: AtomicU64 = AtomicU64::new(1);
// An address in an error can carry a key after the question mark.
static QUERY: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(https?://[^\s?)]+)\?[^\s)]*").expect("valid regex"));

/// While it lives, the job is in the list of running ones.
pub struct Doing(u64);

pub fn doing(text: impl Into<String>) -> Doing {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    NOW.lock().unwrap_or_else(|e| e.into_inner()).insert(id, (text.into(), at));
    Doing(id)
}

impl Drop for Doing {
    fn drop(&mut self) {
        NOW.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Store {
    /// Writes an event. A failed write must not stop the work it is about.
    pub async fn say(&self, level: Level, area: &str, text: impl AsRef<str>) {
        let text: String = QUERY.replace_all(text.as_ref(), "$1").chars().take(600).collect();
        if level != Level::Info {
            eprintln!("{}: {text}", area.to_lowercase());
        }
        let name = match level { Level::Info => "info", Level::Warn => "warn", Level::Error => "error" };
        let done = async {
            let id: i64 = sqlx::query_scalar("INSERT INTO event (level, area, text) VALUES (?, ?, ?) RETURNING id").bind(name).bind(area).bind(&text).fetch_one(&self.db).await?;
            if id % 100 == 0 {
                sqlx::query("DELETE FROM event WHERE at < unixepoch() - 14 * 86400 OR id <= ? - 5000").bind(id).execute(&self.db).await?;
            }
            anyhow::Ok(())
        };
        if let Err(e) = done.await {
            eprintln!("events: {e:#}");
        }
    }

    pub async fn trouble(&self, area: &str, e: &anyhow::Error) {
        self.say(Level::Error, area, format!("{e:#}")).await;
    }
}

impl App {
    /// Changes whenever the interface has something to redraw.
    pub async fn pulse(&self) -> Result<Value> {
        let (e, h, d, p): (i64, i64, i64, i64) = sqlx::query_as(
            "SELECT coalesce((SELECT max(id) FROM event), 0), coalesce((SELECT max(id) FROM history), 0), (SELECT count(*) FROM download), (SELECT count(*) FROM download WHERE problem IS NOT NULL)",
        ).fetch_one(&self.store.db).await?;
        Ok(json!({"at": format!("{e}.{h}.{d}.{p}"), "downloads": d, "problems": p, "failing": self.failing(), "busy": NOW.lock().unwrap_or_else(|e| e.into_inner()).len()}))
    }

    pub async fn events(&self, level: Option<&str>) -> Result<Value> {
        let list: Vec<(i64, String, String, String)> = sqlx::query_as("SELECT at, level, area, text FROM event WHERE ?1 IS NULL OR level = ?1 OR (?1 = 'warn' AND level = 'error') ORDER BY id DESC LIMIT 300").bind(level).fetch_all(&self.store.db).await?;
        let last: Vec<(String, i64)> = sqlx::query_as("SELECT substr(key, 6), CAST(value AS INTEGER) FROM setting WHERE key LIKE 'last\\_%' ESCAPE '\\'").fetch_all(&self.store.db).await?;
        let s = Settings::load(&self.store).await?;
        let tasks: Vec<Value> = [
            ("rss", "Latest releases", engine::RSS_EVERY, s.automation),
            ("missing", "Search for missing titles", engine::MISSING_EVERY, s.auto_missing),
            ("lists", "Import lists", engine::LISTS_EVERY, self.store.lists().await?.iter().any(|l| l.enabled)),
            ("sync", "Plex and Trakt", crate::sync::EVERY, s.sync_on),
            ("watched", "Watching", crate::watched::EVERY, s.watched && !(s.plex_url.is_empty() && s.jellyfin_url.is_empty())),
            ("scan", "Disk check", engine::DAILY, true),
            ("refresh", "New episodes and dates", engine::DAILY, true),
            ("collections", "Collections", 3600, true),
            ("trash", "Emptying the trash", engine::DAILY, true),
            ("definitions", "Tracker list", engine::DAILY, true),
            ("health", "Status check", crate::health::EVERY, true),
            ("backup", "Database backup", s.backup_days.max(1) * engine::DAILY, s.backup_days > 0),
            ("version", "New version check", engine::DAILY, s.update_check),
        ].into_iter().map(|(key, name, every, on)| {
            let last = last.iter().find(|l| l.0 == key).map(|l| l.1);
            json!({"key": key, "name": name, "every": every, "on": on, "last": last})
        }).collect();
        let now: Vec<Value> = NOW.lock().unwrap_or_else(|e| e.into_inner()).values().map(|(t, at)| json!({"text": t, "since": at})).collect();
        Ok(json!({"now": now, "tasks": tasks, "events": list.into_iter().map(|(at, level, area, text)| json!({"at": at, "level": level, "area": area, "text": text})).collect::<Vec<_>>()}))
    }
}
