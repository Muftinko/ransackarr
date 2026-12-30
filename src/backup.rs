//! Database backups. The archive also contains tracker passwords, so the interface never sends it, it stays on the server disk.

use crate::{
    events::{Level, doing},
    files, settings::Settings,
    store::{SCHEMA_VERSION, Store},
    tracker::time,
    web::App,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use sqlx::{AssertSqlSafe, sqlite::SqlitePool};
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub const DIR: &str = "backups";
const INSIDE: &str = "ransackarr.db";
const LIMIT: u64 = 8 << 30;
/// How many backups from before an update and before a restore are kept.
const KEEP_SPECIAL: usize = 5;

static NAME: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^ransackarr-(\d{8}T\d{6}Z)-([0-9]+\.[0-9]+\.[0-9]+(?:-dev\.g[0-9a-f]+)?)-(daily|manual|update|restore)\.zip$").expect("valid regex"));

#[derive(Debug, Clone, Serialize)]
pub struct Backup {
    pub name: String,
    pub date: String,
    pub version: String,
    pub reason: String,
    pub size: u64,
}

fn read_name(name: &str) -> Option<(String, String, String)> {
    let c = NAME.captures(name)?;
    let t = &c[1];
    Some((format!("{}-{}-{}T{}:{}:{}Z", &t[..4], &t[4..6], &t[6..8], &t[9..11], &t[11..13], &t[13..15]), c[2].into(), c[3].into()))
}

/// The database file. An in-memory one has none.
async fn file_of(db: &SqlitePool) -> Result<PathBuf> {
    let file: String = sqlx::query_scalar("SELECT file FROM pragma_database_list WHERE name = 'main'").fetch_one(db).await?;
    ensure!(!file.is_empty(), "The database is not stored in a file");
    Ok(file.into())
}

pub async fn dir(db: &SqlitePool) -> Result<PathBuf> {
    Ok(file_of(db).await?.parent().context("invalid database path")?.join(DIR))
}

pub fn list(dir: &Path) -> Vec<Backup> {
    let mut out: Vec<Backup> = fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| {
        let name = e.file_name().into_string().ok()?;
        let (date, version, reason) = read_name(&name)?;
        Some(Backup { size: e.metadata().ok().filter(|m| m.is_file())?.len(), name, date, version, reason })
    }).collect();
    out.sort_by(|a, b| b.name.cmp(&a.name));
    out
}

fn clear(db: &Path) {
    for end in ["", "-wal", "-shm", "-journal"] {
        let _ = fs::remove_file(format!("{}{end}", db.display()));
    }
}

/// Checks that the file is a whole Ransackarr database. Returns the schema version.
async fn verify(path: &Path) -> Result<i64> {
    let opt = sqlx::sqlite::SqliteConnectOptions::new().filename(path).pragma("temp_store", "MEMORY");
    let db = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect_with(opt).await?;
    let result = async {
        let state: String = sqlx::query_scalar("PRAGMA integrity_check(1)").fetch_one(&db).await?;
        ensure!(state == "ok", "The database in the backup is damaged");
        let known: bool = sqlx::query_scalar("SELECT count(*) = 3 FROM sqlite_master WHERE type = 'table' AND name IN ('movie', 'series', 'episode')").fetch_one(&db).await?;
        ensure!(known, "This is not a Ransackarr database");
        Ok(sqlx::query_scalar("PRAGMA user_version").fetch_one(&db).await?)
    }.await;
    db.close().await;
    result
}

/// The result of the last backup check. Without a problem it can be restored.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct Check {
    pub name: String,
    pub problem: Option<String>,
}

/// Unpacks the database from the archive.
fn unpack(from: &Path, to: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(fs::File::open(from)?)?;
    let mut file = zip.by_name(INSIDE)?;
    ensure!(file.size() <= LIMIT, "The backup is too large");
    let mut out = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(to)?;
    io::copy(&mut io::Read::take(&mut file, LIMIT), &mut out)?;
    Ok(())
}

/// Unpacks a backup and prepares it the same way a restore does, including the upgrade to the current schema.
async fn open_copy(from: PathBuf, copy: &Path) -> Result<()> {
    let to = copy.to_path_buf();
    tokio::task::spawn_blocking(move || unpack(&from, &to)).await?.context("The backup archive cannot be read")?;
    let schema = verify(copy).await?;
    ensure!((3..=SCHEMA_VERSION).contains(&schema), "The backup is from a newer version of Ransackarr");
    Store::open_file(copy).await?.db.close().await;
    Ok(())
}

/// A full copy while running. The version is the one that last used the database, 0.0.0 means older than 0.8. The archive appears under its name only when it is whole.
pub async fn make(db: &SqlitePool, reason: &str, version: &str) -> Result<String> {
    let dir = dir(db).await?;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).context("The backup folder could not be created")?;
    let id = files::stamp()?;
    let (copy, part) = (dir.join(format!(".copy-{id}.db")), dir.join(format!(".copy-{id}.zip")));
    let name = format!("ransackarr-{}-{}-{reason}.zip", time::iso(time::now()).replace(['-', ':'], ""), version);
    let done = async {
        sqlx::query("VACUUM INTO ?").bind(copy.to_str().context("invalid path")?).execute(db).await.context("The database could not be copied")?;
        verify(&copy).await?;
        let (from, to) = (copy.clone(), part.clone());
        tokio::task::spawn_blocking(move || {
            let out = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&to)?;
            let mut zip = zip::ZipWriter::new(out);
            zip.start_file(INSIDE, zip::write::SimpleFileOptions::default().large_file(true).unix_permissions(0o600))?;
            io::copy(&mut fs::File::open(&from)?, &mut zip)?;
            zip.finish()?.sync_all()?;
            anyhow::Ok(())
        }).await?.context("The backup could not be written")?;
        fs::rename(&part, dir.join(&name))?;
        Ok(name)
    }.await;
    clear(&copy);
    let _ = fs::remove_file(&part);
    done
}

/// Old backups. Manual ones are never deleted automatically.
fn rotate(dir: &Path, keep: usize) -> usize {
    let mut gone = 0;
    for (reason, keep) in [("daily", keep.max(1)), ("update", KEEP_SPECIAL), ("restore", KEEP_SPECIAL)] {
        for b in list(dir).into_iter().filter(|b| b.reason == reason).skip(keep) {
            gone += usize::from(fs::remove_file(dir.join(b.name)).is_ok());
        }
    }
    gone
}

/// Checks the folder for the second copy of the backups.
pub fn check_copy(path: &str, own: Option<&Path>) -> Result<String> {
    let dir = crate::roots::real(path)?;
    ensure!(dir.parent().is_some() && own.is_none_or(|o| fs::canonicalize(o.parent().unwrap_or(o)).is_ok_and(|o| !dir.starts_with(o))), "The second copy must be in a different folder than the database");
    ensure!(rustix::fs::access(&dir, rustix::fs::Access::WRITE_OK).is_ok(), "Ransackarr cannot write to this folder");
    Ok(dir.to_str().context("Invalid path")?.into())
}

/// Adds the missing backups to the second folder and deletes old ones from it.
fn mirror(from: &Path, to: &Path, keep: usize) -> Result<usize> {
    ensure!(to.is_dir(), "The folder is not available");
    let have = list(to);
    let mut done = 0;
    for b in list(from).into_iter().filter(|b| !have.iter().any(|h| h.name == b.name && h.size == b.size)) {
        let part = to.join(format!(".copy-{}.zip", files::stamp()?));
        let copy = || {
            let mut out = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
            ensure!(io::copy(&mut fs::File::open(from.join(&b.name))?, &mut out)? == b.size, "the copy is incomplete");
            out.sync_all()?;
            Ok(fs::rename(&part, to.join(&b.name))?)
        };
        if let Err(e) = copy() {
            let _ = fs::remove_file(&part);
            return Err(e).context("The backup could not be copied");
        }
        done += 1;
    }
    rotate(to, keep);
    Ok(done)
}

/// A backup before the first start of a new version. Its failure does not stop the start.
pub async fn before_update(db: &SqlitePool) {
    let run = async {
        let schema: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(db).await?;
        if schema < 3 || file_of(db).await.is_err() {
            return Ok(None);
        }
        let last: Option<String> = sqlx::query_scalar("SELECT value FROM setting WHERE key = 'app_version'").fetch_optional(db).await?;
        if last.as_deref() == Some(env!("CARGO_PKG_VERSION")) {
            return Ok(None);
        }
        let name = make(db, "update", last.as_deref().unwrap_or("0.0.0")).await?;
        rotate(&dir(db).await?, usize::MAX);
        anyhow::Ok(Some(name))
    };
    match run.await {
        Ok(Some(name)) => println!("Backup before the update: {name}"),
        Ok(None) => {}
        Err(e) => eprintln!("backup before the update: {e:#}"),
    }
}

impl App {
    pub async fn backups(&self) -> Result<(PathBuf, Vec<Backup>)> {
        let dir = dir(&self.store.db).await?;
        let list = list(&dir);
        Ok((dir, list))
    }

    pub async fn backup(&self, reason: &str) -> Result<String> {
        let _doing = doing("Backing up the database");
        let name = make(&self.store.db, reason, env!("CARGO_PKG_VERSION")).await?;
        let keep = Settings::load(&self.store).await?.backup_keep;
        rotate(&dir(&self.store.db).await?, usize::try_from(keep)?);
        self.store.say(Level::Info, "Backup", format!("Backup created: {name}")).await;
        // The backup is done, a failed second copy does not make it worthless.
        if let Err(e) = self.copy_backups().await {
            self.store.trouble("Second backup copy", &e).await;
        }
        if let Err(e) = self.check_backup(&name).await {
            self.store.trouble("Backup", &e).await;
        }
        Ok(name)
    }

    /// Tries whether the backup can be restored. The running database is not touched.
    pub async fn check_backup(&self, name: &str) -> Result<()> {
        let _doing = doing("Verifying a backup");
        let from = self.backup_path(name).await?;
        let home = dir(&self.store.db).await?;
        let copy = home.join(format!(".check-{}.db", files::stamp()?));
        let result = open_copy(from, &copy).await;
        clear(&copy);
        // The Status page shows only the newest one.
        if list(&home).first().is_some_and(|b| b.name == name) {
            self.store.set_json("backup_check", &Check { name: name.into(), problem: result.as_ref().err().map(|e| format!("{e:#}")) }).await?;
        }
        result
    }

    /// The newest backup is verified daily, the file can get damaged on the disk later too.
    pub async fn check_newest(&self) -> Result<()> {
        match list(&dir(&self.store.db).await?).first() {
            Some(b) => self.check_backup(&b.name).await,
            None => Ok(()),
        }
    }

    pub async fn copy_backups(&self) -> Result<usize> {
        let s = Settings::load(&self.store).await?;
        if s.backup_copy.is_empty() {
            return Ok(0);
        }
        let (from, to, keep) = (dir(&self.store.db).await?, PathBuf::from(s.backup_copy), usize::try_from(s.backup_keep)?);
        tokio::task::spawn_blocking(move || mirror(&from, &to, keep)).await?
    }

    async fn backup_path(&self, name: &str) -> Result<PathBuf> {
        ensure!(read_name(name).is_some(), "Invalid backup name");
        let path = dir(&self.store.db).await?.join(name);
        ensure!(path.symlink_metadata().is_ok_and(|m| m.is_file()), "There is no such backup");
        Ok(path)
    }

    pub async fn drop_backup(&self, name: &str) -> Result<()> {
        fs::remove_file(self.backup_path(name).await?).context("The backup could not be deleted")
    }

    /// Returns the database to the state in the backup. The current state is backed up first. Video files do not change.
    pub async fn restore_backup(&self, name: &str) -> Result<()> {
        let _busy = files::free().await?;
        let _doing = doing("Restoring the database from a backup");
        let from = self.backup_path(name).await?;
        let copy = dir(&self.store.db).await?.join(format!(".restore-{}.db", files::stamp()?));
        let result = async {
            open_copy(from, &copy).await?;
            make(&self.store.db, "restore", env!("CARGO_PKG_VERSION")).await?;
            self.swap(&copy).await
        }.await;
        clear(&copy);
        result?;
        rotate(&dir(&self.store.db).await?, usize::MAX);
        self.trackers.reset().await;
        self.store.say(Level::Warn, "Backup", format!("The database was restored from backup {name}")).await;
        Ok(())
    }

    /// Replaces the contents of all tables at once while the server keeps running.
    async fn swap(&self, copy: &Path) -> Result<()> {
        let mut con = self.store.db.acquire().await?;
        // The attached copy and the disabled checks must not stay on a connection that goes back to the others.
        con.close_on_drop();
        sqlx::query("PRAGMA foreign_keys = OFF").execute(&mut *con).await?;
        sqlx::query("ATTACH DATABASE ? AS saved").bind(copy.to_str().context("invalid path")?).execute(&mut *con).await?;
        sqlx::query("BEGIN IMMEDIATE").execute(&mut *con).await?;
        let tables: Vec<String> = sqlx::query_scalar("SELECT name FROM main.sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'").fetch_all(&mut *con).await?;
        // The current account stays valid: a backup must not bring back an old password, a removed passkey, a network without a password or a signed-out device.
        let keep: Vec<(String, String)> = sqlx::query_as("SELECT key, value FROM main.setting WHERE key IN ('account', 'networks', 'calendar_key')").fetch_all(&mut *con).await?;
        let account = keep.iter().any(|k| k.0 == "account");
        for t in tables.iter().filter(|t| *t != "session" && !(*t == "passkey" && account)) {
            let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?)").bind(t).fetch_all(&mut *con).await?;
            let columns = columns.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
            // Table and column names come from our own schema, not from the backup.
            sqlx::query(AssertSqlSafe(format!("DELETE FROM main.\"{t}\""))).execute(&mut *con).await?;
            sqlx::query(AssertSqlSafe(format!("INSERT INTO main.\"{t}\" ({columns}) SELECT {columns} FROM saved.\"{t}\""))).execute(&mut *con).await.with_context(|| format!("table {t}"))?;
        }
        // Orphaned rows (for example a record about a tracker that is gone) are left out, a backup is not refused because of them.
        let broken: Vec<(String, i64)> = sqlx::query_as("SELECT DISTINCT \"table\", rowid FROM pragma_foreign_key_check WHERE rowid IS NOT NULL").fetch_all(&mut *con).await?;
        for (t, id) in &broken {
            sqlx::query(AssertSqlSafe(format!("DELETE FROM main.\"{t}\" WHERE rowid = ?"))).bind(id).execute(&mut *con).await?;
        }
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM pragma_foreign_key_check").fetch_one(&mut *con).await?;
        ensure!(left == 0, "The data in the backup is inconsistent, nothing was changed");
        sqlx::query("INSERT OR REPLACE INTO setting (key, value) VALUES ('app_version', ?)").bind(env!("CARGO_PKG_VERSION")).execute(&mut *con).await?;
        if account {
            sqlx::query("DELETE FROM main.setting WHERE key IN ('account', 'networks', 'calendar_key')").execute(&mut *con).await?;
            for (key, value) in keep {
                sqlx::query("INSERT INTO main.setting (key, value) VALUES (?, ?)").bind(key).bind(value).execute(&mut *con).await?;
            }
        } else {
            sqlx::query("DELETE FROM main.session").execute(&mut *con).await?;
        }
        sqlx::query("COMMIT").execute(&mut *con).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_names() {
        assert!(read_name("ransackarr-20261230T113126Z-1.2.0-dev.gdf3fb1d-daily.zip").is_some());
        assert_eq!(read_name("ransackarr-20261228T175100Z-0.8.0-daily.zip"), Some(("2026-12-28T17:51:00Z".into(), "0.8.0".into(), "daily".into())));
        for bad in ["../ransackarr-20261228T175100Z-0.8.0-daily.zip", "ransackarr-20261228T175100Z-0.8.0-ina.zip", "ransackarr.db", "ransackarr-20261228T175100Z-0.8.0-daily.zip/x"] {
            assert!(read_name(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn old_backups() {
        let d = std::env::temp_dir().join(format!("ransackarr-rotacia-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        for i in 1..=9 {
            for r in ["daily", "manual", "update"] {
                fs::write(d.join(format!("ransackarr-2026120{i}T000000Z-0.8.0-{r}.zip")), "x").unwrap();
            }
        }
        fs::write(d.join("2026-12-28-pred-0.5.0.db"), "x").unwrap();
        assert_eq!(rotate(&d, 3), 6 + 4);
        let left = list(&d);
        assert_eq!((left.len(), left[0].date.as_str()), (3 + 9 + 5, "2026-12-09T00:00:00Z"));
        assert!(d.join("2026-12-28-pred-0.5.0.db").exists());
        fs::remove_dir_all(d).unwrap();
    }
}
