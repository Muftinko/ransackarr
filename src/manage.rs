//! Managing the files of a title: renaming, manual assignment, moving between folders.

use crate::{
    decide::Target,
    events::{Level, doing},
    files::{self, Source, base, ext, inside, languages, quality, stem},
    library::{episode_of, prune, walk},
    names::{self, Fields},
    parser, probe,
    roots::Root,
    settings::Settings,
    store::{Job, KnownFile},
    tmdb::Kind,
    web::App,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize)]
pub struct Rename {
    pub from: String,
    pub to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<&'static str>,
}

/// A manual decision on what a file is. For a movie `main` chooses between the main file and another version.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assign {
    pub file: String,
    #[serde(default)]
    pub season: i64,
    #[serde(default)]
    pub episodes: Vec<i64>,
    #[serde(default)]
    pub main: bool,
}

/// Copies a folder and verifies the size of every file. Links are not copied, they could lead elsewhere.
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir(to).context("The folder could not be created")?;
    for e in fs::read_dir(from)? {
        let e = e?;
        let (a, b, kind) = (e.path(), to.join(e.file_name()), e.file_type()?);
        if kind.is_dir() {
            copy_tree(&a, &b)?;
        } else {
            ensure!(kind.is_file(), "{} is not a regular file", a.display());
            fs::copy(&a, &b).map_err(|x| if x.kind() == io::ErrorKind::StorageFull { anyhow::anyhow!("The target disk is full") } else { x.into() })?;
            fs::File::open(&b)?.sync_all()?;
            ensure!(b.metadata()?.len() == a.metadata()?.len(), "The copy of {} is incomplete", a.display());
        }
    }
    Ok(())
}

fn weight(dir: &Path) -> io::Result<u64> {
    let mut sum = 0;
    for e in fs::read_dir(dir)? {
        let e = e?;
        sum += if e.file_type()?.is_dir() { weight(&e.path())? } else { e.metadata()?.len() };
    }
    Ok(sum)
}

/// A move within a disk is instant. Otherwise a copy, and the original goes to the trash only after it is verified.
fn relocate(from: &Path, old_root: &Path, to: &Path, new_root: &Path, id: i64) -> Result<bool> {
    ensure!(to.symlink_metadata().is_err(), "The target folder already has {}", base(&to.to_string_lossy()));
    ensure!(new_root.is_dir(), "The target folder is not available");
    match fs::rename(from, to) {
        Ok(()) => return Ok(false),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
        Err(e) => return Err(e).context("The folder could not be moved"),
    }
    let space = rustix::fs::statvfs(new_root)?;
    ensure!(space.f_bavail * space.f_frsize > weight(from)? + 1_000_000_000, "There is not enough space on the target disk");
    let tmp = new_root.join(format!(".ransackarr-presun-{id}"));
    if tmp.is_dir() {
        fs::remove_dir_all(&tmp)?;
    }
    if let Err(e) = copy_tree(from, &tmp).and_then(|()| Ok(fs::rename(&tmp, to)?)) {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    let bin = old_root.join(files::TRASH).join(files::stamp()?.to_string()).join(from.strip_prefix(old_root)?);
    fs::create_dir_all(bin.parent().context("invalid trash")?)?;
    fs::rename(from, bin).context("The copy is done, the original could not be moved to the trash")?;
    Ok(true)
}

impl App {
    async fn title(&self, kind: Kind, id: i64) -> Result<(Vec<KnownFile>, Job, Root, PathBuf)> {
        let rows: Vec<KnownFile> = self.store.known_files(kind).await?.into_iter().filter(|k| k.job.id == id).collect();
        let job = rows.first().context("This title is not in the library")?.job.clone();
        let (root, dir) = self.place(kind, &job.path).await?;
        Ok((rows, job, root, dir))
    }

    /// What the files would be called by the pattern. Those that already match are not in the list.
    pub async fn rename_plan(&self, kind: Kind, id: i64) -> Result<Vec<Rename>> {
        let (rows, job, _, dir) = self.title(kind, id).await?;
        let s = Settings::load(&self.store).await?;
        let mut media = self.store.media(&job.path).await?;
        let pattern = if kind == Kind::Movie { &s.movie_pattern } else { &s.episode_pattern };
        // A new file may not have its contents read yet.
        if pattern.contains("{codec}") || pattern.contains("{hdr}") {
            let mut files: Vec<String> = rows.iter().filter_map(|k| k.file.clone()).collect();
            if kind == Kind::Movie {
                files.extend(self.store.versions(id).await?.into_iter().map(|v| v.file));
            }
            for f in files {
                if !media.contains_key(&f) && let Ok(Some(m)) = probe::media(&dir.join(&f)).await {
                    media.insert(f, m);
                }
            }
        }
        let mut all: BTreeMap<String, Fields> = BTreeMap::new();
        for k in &rows {
            let Some(file) = &k.file else { continue };
            let f = all.entry(file.clone()).or_insert_with(|| Fields {
                title: job.title.clone(), year: job.year, season: k.season,
                quality: k.quality.clone().unwrap_or_default(), languages: k.languages.clone().unwrap_or_default(), ..Default::default()
            }.with(media.get(file), stem(base(file))));
            if kind == Kind::Series {
                f.episodes.push(k.number);
                f.episodes.sort_unstable();
            }
        }
        if kind == Kind::Movie {
            for v in self.store.versions(id).await? {
                let f = Fields { title: job.title.clone(), year: job.year, quality: v.quality.clone().unwrap_or_default(), languages: v.languages.clone().unwrap_or_default(), ..Default::default() };
                all.insert(v.file.clone(), f.with(media.get(&v.file), stem(base(&v.file))));
            }
        }
        let mut out: Vec<Rename> = vec![];
        for (from, mut f) in all {
            if let Some(n) = f.episodes.first() {
                f.name = self.store.episode_title(id, f.season, *n).await?;
            }
            let name = format!("{}.{}", names::render(pattern, &f), ext(&from));
            let to = from.rsplit_once('/').map_or(name.clone(), |(d, _)| format!("{d}/{name}"));
            if to == from {
                continue;
            }
            let problem = if name.len() > 240 {
                Some("The name would be too long")
            } else if !dir.join(&from).is_file() {
                Some("The file is not on the disk")
            } else if dir.join(&to).symlink_metadata().is_ok() || out.iter().any(|o| o.to == to) {
                Some("Another file already has this name")
            } else if kind == Kind::Series && episode_of(&to) != Some((f.season, f.episodes.clone())) {
                Some("The episode could not be told from the new name")
            } else {
                None
            };
            out.push(Rename { from, to, problem });
        }
        Ok(out)
    }

    /// Renames the selected files together with their subtitles. Returns how many.
    pub async fn rename_files(&self, kind: Kind, id: i64, only: Option<&[String]>) -> Result<usize> {
        self.not_playing(kind, id, None, None).await?;
        let _busy = files::free().await?;
        let plan = self.rename_plan(kind, id).await?;
        let (_, job, _, dir) = self.title(kind, id).await?;
        let mut count = 0;
        for r in plan.iter().filter(|r| r.problem.is_none() && only.is_none_or(|o| o.contains(&r.from))) {
            let (a, b) = (inside(&dir, &r.from)?, inside(&dir, &r.to)?);
            let subs = files::sidecars(&a, &a)?;
            fs::rename(&a, &b).context("The file could not be renamed")?;
            if let Err(e) = self.store.rename_file(&job, &r.from, &r.to).await {
                fs::rename(&b, &a)?;
                return Err(e);
            }
            for (sub, _) in subs {
                let name = sub.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let to = b.with_file_name(format!("{}{}", stem(base(&r.to)), name.strip_prefix(stem(base(&r.from))).unwrap_or_default()));
                if to.symlink_metadata().is_err() {
                    fs::rename(&sub, to).context("The subtitles could not be renamed")?;
                }
            }
            count += 1;
        }
        if count > 0 {
            self.note(&job, 0, None, "fileRenamed", &format!("Files renamed: {count}")).await?;
            self.store.say(Level::Info, "Library", format!("{}: files renamed: {count}", job.title)).await;
            self.tell_players(kind).await?;
        }
        Ok(count)
    }

    /// All videos in the folder of a title and what they belong to.
    pub async fn title_files(&self, kind: Kind, id: i64) -> Result<Value> {
        let (rows, job, _, dir) = self.title(kind, id).await?;
        let mut found = vec![];
        if dir.is_dir() {
            walk(&dir, "", 4, &mut found)?;
        }
        found.sort_by(|a, b| a.path.cmp(&b.path));
        let versions: HashSet<String> = self.store.versions(id).await?.into_iter().map(|v| v.file).collect();
        let list: Vec<Value> = found.into_iter().map(|f| {
            let used: Vec<&KnownFile> = rows.iter().filter(|k| k.file.as_ref() == Some(&f.path)).collect();
            let guess = episode_of(&f.path);
            let q = used.first().and_then(|k| k.quality.clone()).unwrap_or_else(|| quality(&parser::parse(stem(base(&f.path)))));
            json!({
                "file": f.path, "size": f.size, "quality": q,
                "role": if kind == Kind::Series { None } else if !used.is_empty() { Some("main") } else if versions.contains(&f.path) { Some("version") } else { None },
                "season": used.first().map(|k| k.season).filter(|_| kind == Kind::Series), "episodes": used.iter().map(|k| k.number).collect::<Vec<_>>(),
                "guess": guess,
            })
        }).collect();
        Ok(json!({"path": job.path, "files": list}))
    }

    pub async fn assign_file(&self, kind: Kind, id: i64, a: &Assign) -> Result<()> {
        let _busy = files::free().await?;
        let (rows, job, _, dir) = self.title(kind, id).await?;
        let at = inside(&dir, &a.file)?;
        ensure!(at.symlink_metadata().is_ok_and(|m| m.is_file()) && files::is_video(&a.file), "There is no such file in the title folder");
        let size = at.metadata()?.len() as i64;
        let mut r = parser::parse(stem(base(&a.file)));
        probe::complete(&mut r, at).await;
        let (q, l) = (quality(&r), languages(&r));
        if kind == Kind::Movie {
            let main = rows[0].file.clone();
            if !a.main {
                ensure!(main.as_ref() != Some(&a.file), "This is the main file. Choose another one first");
                self.store.add_version(id, &a.file, size, &q, &l).await?;
            } else if main.as_ref() != Some(&a.file) {
                self.store.set_file(&job, 0, &[], &a.file, size, &q, &l).await?;
                self.store.main_versions().await?;
                // The previous main file is not lost, it becomes another version.
                if let Some(old) = main.filter(|o| dir.join(o).is_file()) {
                    let was = dir.join(&old).metadata()?.len() as i64;
                    self.store.add_version(id, &old, was, rows[0].quality.as_deref().unwrap_or(""), rows[0].languages.as_deref().unwrap_or("[]")).await?;
                }
            }
        } else {
            self.known_episodes(&rows, a)?;
            for k in rows.iter().filter(|k| k.file.as_ref() == Some(&a.file)) {
                self.store.clear_file(&job, k.season, k.number).await?;
            }
            self.store.set_file(&job, a.season, &a.episodes, &a.file, size, &q, &l).await?;
        }
        self.note(&job, a.season, a.episodes.first().copied(), "fileAssigned", base(&a.file)).await
    }

    fn known_episodes(&self, rows: &[KnownFile], a: &Assign) -> Result<()> {
        ensure!(!a.episodes.is_empty(), "Pick an episode");
        ensure!(a.episodes.iter().all(|n| rows.iter().any(|k| k.season == a.season && k.number == *n)), "The series has no such episode");
        Ok(())
    }

    /// One file to the trash. When another version of the movie remains, it becomes the main one.
    pub async fn trash_file(&self, kind: Kind, id: i64, file: &str) -> Result<()> {
        self.not_playing(kind, id, None, None).await?;
        {
            let _busy = files::free().await?;
            let (_, job, root, dir) = self.title(kind, id).await?;
            let at = inside(&dir, file)?;
            ensure!(at.symlink_metadata().is_ok_and(|m| m.is_file()) && files::is_video(file), "There is no such file in the title folder");
            files::trash(&root.dir, &at)?;
            self.store.forget_file(kind, id, file).await?;
            self.note(&job, 0, None, if kind == Kind::Movie { "movieFileDeleted" } else { "episodeFileDeleted" }, base(file)).await?;
            prune(&dir);
        }
        if kind == Kind::Movie && let Some(v) = self.store.versions(id).await?.first() && self.title(kind, id).await?.0[0].file.is_none() {
            self.assign_file(kind, id, &Assign { file: v.file.clone(), season: 0, episodes: vec![], main: true }).await?;
        }
        self.tell_players(kind).await
    }

    /// Moves titles to another root folder. Large files take long, so it runs in the background.
    pub async fn move_titles(self, kind: Kind, ids: Vec<i64>, root: String) {
        let total = ids.len();
        for (i, id) in ids.into_iter().enumerate() {
            let _busy = files::BUSY.lock().await;
            match self.move_title(kind, id, &root, &format!("{} z {total}", i + 1)).await {
                Ok(Some(text)) => self.store.say(Level::Info, "Move", text).await,
                Ok(None) => {}
                Err(e) => self.store.trouble("Move", &e).await,
            }
        }
        if let Err(e) = self.tell_players(kind).await {
            self.store.trouble("Plex", &e).await;
        }
    }

    async fn move_title(&self, kind: Kind, id: i64, to: &str, step: &str) -> Result<Option<String>> {
        let (_, job, old, dir) = self.title(kind, id).await?;
        let new = self.root(kind, Some(to)).await?;
        if new.path == old.path {
            return Ok(None);
        }
        self.not_playing(kind, id, None, None).await?;
        let _doing = doing(format!("Moving {} to {} ({step})", job.title, new.path));
        let name = base(job.path.trim_end_matches('/')).to_string();
        let path = format!("{}/{name}", new.path);
        ensure!(!self.store.known_files(kind).await?.iter().any(|k| k.job.path.trim_end_matches('/') == path), "{}: the target folder already has another title with the same name", job.title);
        let mut copied = false;
        if dir.symlink_metadata().is_ok() {
            let (a, b, c, d) = (dir.clone(), old.dir.clone(), inside(&new.dir, &name)?, new.dir.clone());
            copied = tokio::task::spawn_blocking(move || relocate(&a, &b, &c, &d, id)).await?.with_context(|| job.title.clone())?;
        } else {
            ensure!(old.dir.is_dir(), "{}: the original folder is not available", job.title);
        }
        self.store.move_title(kind, id, job.path.trim_end_matches('/'), &path).await?;
        Ok(Some(format!("{} is in {}{}", job.title, new.path, if copied { ". The original stayed in the trash, space is freed once the trash is emptied" } else { "" })))
    }

    /// The videos in a torrent and a guess of what they are.
    pub async fn torrent_files(&self, hash: &str) -> Result<Value> {
        let s = Settings::load(&self.store).await?;
        let list = self.qbit(&s).await?.files(hash).await?;
        Ok(json!(list.into_iter().filter(|f| files::is_video(&f.name) && f.priority != 0).map(|f| {
            json!({"file": f.name, "size": f.size, "done": f.progress >= 1.0, "guess": episode_of(&f.name)})
        }).collect::<Vec<_>>()))
    }

    /// Writes down the manual decision. It is stored in the library at the next background run.
    pub async fn assign_torrent(&self, hash: &str, list: &[Assign]) -> Result<()> {
        let (job, _) = self.store.job(hash).await?.context("Ransackarr does not know this download")?;
        ensure!(!list.is_empty(), "Assign at least one file");
        if job.kind == Kind::Movie {
            ensure!(list.len() == 1, "Pick one file for a movie");
        } else {
            let rows = self.title(job.kind, job.id).await?.0;
            let mut used = HashSet::new();
            for a in list {
                self.known_episodes(&rows, a)?;
                ensure!(a.episodes.iter().all(|e| used.insert((a.season, *e))), "One episode is picked twice");
            }
        }
        let names: HashSet<String> = self.torrent_files(hash).await?.as_array().into_iter().flatten().filter_map(|f| f["file"].as_str().map(String::from)).collect();
        ensure!(list.iter().all(|a| names.contains(&a.file)), "There is no such file in the torrent");
        self.store.set_assign(hash, list).await
    }

    /// A torrent the user added to qBittorrent is assigned to a title. Ransackarr never deletes it by itself.
    pub async fn claim(&self, hash: &str, kind: Kind, id: i64) -> Result<()> {
        let s = Settings::load(&self.store).await?;
        let item = self.qbit(&s).await?.list(&s.qbit_category).await?.into_iter().find(|i| i.hash.eq_ignore_ascii_case(hash)).context("This torrent is not in the torrent client")?;
        let hash = item.hash.to_lowercase();
        if self.store.job(&hash).await?.is_some() || self.store.seeding().await?.iter().any(|x| x.hash.eq_ignore_ascii_case(&hash)) {
            bail!("This torrent already belongs to a title");
        }
        let job = self.title(kind, id).await?.1;
        let t = Target { kind: Some(kind), id, ..Default::default() };
        self.store.start_download(&hash, "", &t, &[], &item.name, true, None).await?;
        self.store.no_release(&hash).await?;
        self.store.say(Level::Info, "Downloads", format!("{} assigned to {}", item.name, job.title)).await;
        Ok(())
    }
}

/// Files from a torrent by the manual decision.
pub(crate) fn chosen<'a>(all: &'a [Source], list: &[Assign]) -> Result<Vec<(&'a Source, i64, Vec<i64>)>> {
    list.iter().map(|a| Ok((all.iter().find(|f| f.path == a.file).with_context(|| format!("File {} is not fully downloaded", base(&a.file)))?, a.season, a.episodes.clone()))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_by_copying() {
        let t = std::env::temp_dir().join(format!("ransackarr-presun-{}", std::process::id()));
        let (a, b) = (t.join("a"), t.join("b"));
        fs::create_dir_all(a.join("F/Subs")).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(a.join("F/film.mkv"), "video").unwrap();
        fs::write(a.join("F/Subs/x.srt"), "t").unwrap();
        copy_tree(&a.join("F"), &b.join("F")).unwrap();
        assert_eq!((fs::read_to_string(b.join("F/film.mkv")).unwrap().as_str(), weight(&a).unwrap(), weight(&b).unwrap()), ("video", 6, 6));
        assert!(relocate(&a.join("F"), &a, &b.join("F"), &b, 1).is_err(), "the target exists");
        assert!(!relocate(&a.join("F"), &a, &b.join("G"), &b, 1).unwrap());
        assert!(!a.join("F").exists() && b.join("G/Subs/x.srt").exists());
        std::os::unix::fs::symlink("/etc", b.join("G/odkaz")).unwrap();
        assert!(copy_tree(&b.join("G"), &b.join("H")).is_err());
        fs::remove_dir_all(t).unwrap();
    }
}
