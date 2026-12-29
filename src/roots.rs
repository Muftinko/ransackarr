//! Root folders of the library. The two main ones come from Docker, the user adds more.

use crate::{files::inside, tmdb::Kind, web::App};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::{Component, Path, PathBuf}};

/// Folders of the system and of Ransackarr itself, a library has no business in them.
const SYSTEM: [&str; 11] = ["proc", "sys", "dev", "etc", "bin", "sbin", "lib", "lib64", "usr", "run", "config"];
const HIDDEN: [&str; 5] = ["var", "home", "root", "tmp", "boot"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Extra {
    pub kind: Kind,
    pub path: String,
}

#[derive(Debug, Clone)]
pub struct Root {
    /// What the folder is called in the database.
    pub path: String,
    /// Where it really is.
    pub dir: PathBuf,
    pub main: bool,
}

impl Root {
    pub fn holds(&self, title: &str) -> bool {
        title.trim_end_matches('/').rsplit_once('/').is_some_and(|x| x.0 == self.path)
    }
}

fn first(path: &Path) -> String {
    path.components().nth(1).map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default()
}

/// The real folder without links and shortcuts. The path comes from the browser.
pub(crate) fn real(path: &str) -> Result<PathBuf> {
    let p = Path::new(path);
    ensure!(p.is_absolute() && p.components().skip(1).all(|c| matches!(c, Component::Normal(_))), "Invalid path");
    let full = fs::canonicalize(p).ok().filter(|f| f.is_dir()).context("Ransackarr does not see such a folder")?;
    ensure!(![first(p), first(&full)].iter().any(|f| SYSTEM.contains(&f.as_str())), "A system folder cannot be used");
    Ok(full)
}

/// Subfolders to choose from. In the root only those with something in them are shown.
pub fn browse(path: &str) -> Result<Vec<String>> {
    let dir = real(path)?;
    let top = dir.parent().is_none();
    let mut out: Vec<String> = fs::read_dir(&dir).context("The folder cannot be read")?.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .filter(|(n, p)| !n.starts_with('.') && (!top || (!SYSTEM.contains(&n.as_str()) && !HIDDEN.contains(&n.as_str()) && fs::read_dir(p).is_ok_and(|mut l| l.next().is_some()))))
        .map(|x| x.0).collect();
    out.sort_by_key(|n| n.to_lowercase());
    out.truncate(500);
    Ok(out)
}

impl App {
    async fn extras(&self) -> Result<Vec<Extra>> {
        let raw: Option<String> = sqlx::query_scalar("SELECT value FROM setting WHERE key = 'roots'").fetch_optional(&self.store.db).await?;
        Ok(raw.map(|r| serde_json::from_str(&r)).transpose()?.unwrap_or_default())
    }

    async fn save_extras(&self, list: &[Extra]) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO setting (key, value) VALUES ('roots', ?)").bind(serde_json::to_string(list)?).execute(&self.store.db).await?;
        Ok(())
    }

    /// The main folder is always first.
    pub async fn roots(&self, kind: Kind) -> Result<Vec<Root>> {
        let (path, dir) = if kind == Kind::Movie { ("/movies", &self.dirs.movies) } else { ("/tv", &self.dirs.tv) };
        let mut out = vec![Root { path: path.into(), dir: dir.clone(), main: true }];
        out.extend(self.extras().await?.into_iter().filter(|e| e.kind == kind).map(|e| Root { dir: e.path.clone().into(), path: e.path, main: false }));
        Ok(out)
    }

    /// A root by its name, without a name the main one.
    pub(crate) async fn root(&self, kind: Kind, path: Option<&str>) -> Result<Root> {
        self.roots(kind).await?.into_iter().find(|r| path.map_or(r.main, |p| r.path == p)).context("This folder does not belong to the library")
    }

    /// The root the title lies in and its own folder.
    pub(crate) async fn place(&self, kind: Kind, title: &str) -> Result<(Root, PathBuf)> {
        let root = self.roots(kind).await?.into_iter().find(|r| r.holds(title)).with_context(|| format!("The title has an unknown folder {title}"))?;
        let dir = inside(&root.dir, crate::files::base(title.trim_end_matches('/')))?;
        Ok((root, dir))
    }

    pub async fn add_root(&self, kind: Kind, path: &str) -> Result<()> {
        let dir = real(path)?;
        ensure!(dir.parent().is_some(), "A whole disk cannot be used as a library");
        let mut taken = vec![self.dirs.downloads.clone()];
        for k in [Kind::Movie, Kind::Series] {
            taken.extend(self.roots(k).await?.into_iter().flat_map(|r| [r.dir, r.path.into()]));
        }
        for t in taken {
            let t = fs::canonicalize(&t).unwrap_or(t);
            ensure!(!dir.starts_with(&t) && !t.starts_with(&dir), "This folder overlaps with {}", t.display());
        }
        ensure!(rustix::fs::access(&dir, rustix::fs::Access::WRITE_OK).is_ok(), "Ransackarr cannot write to this folder");
        let path = dir.to_str().context("Invalid path")?.to_string();
        let mut list = self.extras().await?;
        list.push(Extra { kind, path });
        self.save_extras(&list).await
    }

    /// The folder only stops being used, everything stays on the disk.
    pub async fn drop_root(&self, kind: Kind, path: &str) -> Result<()> {
        let root = self.root(kind, Some(path)).await?;
        ensure!(!root.main, "The main folder cannot be removed");
        let used: std::collections::HashSet<i64> = self.store.known_files(kind).await?.iter().filter(|k| root.holds(&k.job.path)).map(|k| k.job.id).collect();
        ensure!(used.is_empty(), "The folder holds library titles: {}. Only an unused one can be removed.", used.len());
        let mut list = self.extras().await?;
        list.retain(|e| !(e.kind == kind && e.path == path));
        self.save_extras(&list).await
    }
}
