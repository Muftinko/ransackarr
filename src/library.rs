//! The library on disk and refreshing data: what is in the folders, new episodes and release dates.

use crate::{
    decide::Target,
    events::{Level, doing},
    files::{self, Source, TRASH, inside, languages, pick_movie, quality},
    matcher::key,
    parser, probe,
    roots::Root,
    settings::Settings,
    store::{Job, KnownFile},
    tmdb::{EpisodeInfo, Hit, Kind, days},
    web::App,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

/// What the check found. The list of unknown ones holds folders that have to be added by hand.
#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub found: Vec<String>,
    pub gone: Vec<String>,
    pub unclear: Vec<String>,
    pub unknown: Vec<Folder>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Folder {
    pub kind: Kind,
    /// The root folder it lies in.
    pub root: String,
    /// The name of the folder, or of a file lying loose in the library root.
    pub name: String,
    pub loose: bool,
    pub videos: usize,
    pub size: i64,
    pub title: String,
    pub year: Option<i64>,
    pub hits: Vec<Hit>,
    /// The first suggestion has the same title and year.
    pub sure: bool,
}

/// What to do with the folder of a movie that already has a file in the library.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Merge {
    Version,
    Replace,
}

enum Action {
    Set { job: Job, season: i64, numbers: Vec<i64>, file: Source },
    Clear { job: Job, season: i64, number: i64 },
}

pub(crate) fn walk(dir: &Path, prefix: &str, depth: u8, out: &mut Vec<Source>) -> std::io::Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let (path, kind) = (format!("{prefix}{name}"), e.file_type()?);
        if kind.is_dir() && depth > 0 {
            walk(&e.path(), &format!("{path}/"), depth - 1, out)?;
        } else if kind.is_file() && files::is_video(&name) {
            out.push(Source { path, size: e.metadata()?.len() as i64 });
        }
    }
    Ok(())
}

/// The contents of a library root: item → its videos. Loose files are items of their own.
type Tree = HashMap<String, (bool, Vec<Source>)>;

fn tree(root: &Path) -> Result<Tree> {
    let mut out = Tree::new();
    for e in fs::read_dir(root).with_context(|| format!("Folder {} cannot be read", root.display()))? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == TRASH {
            continue;
        }
        let kind = e.file_type()?;
        if kind.is_dir() {
            let mut files = vec![];
            walk(&e.path(), "", 4, &mut files)?;
            out.insert(name, (false, files));
        } else if kind.is_file() && files::is_video(&name) {
            let size = e.metadata()?.len() as i64;
            out.insert(name.clone(), (true, vec![Source { path: name, size }]));
        }
    }
    Ok(out)
}

/// Free space and the number of unknown items with a video. Only unknown folders are searched.
fn unmapped(root: &Path, known: &HashSet<String>, kind: Kind) -> Result<(u64, usize)> {
    let mut count = 0;
    for e in fs::read_dir(root).with_context(|| format!("Folder {} cannot be read", root.display()))? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == TRASH || known.contains(&name) {
            continue;
        }
        let mut files = vec![];
        if e.file_type()?.is_dir() {
            walk(&e.path(), "", 4, &mut files)?;
        }
        count += usize::from(!files.is_empty() || (kind == Kind::Movie && e.file_type()?.is_file() && files::is_video(&name)));
    }
    let s = rustix::fs::statvfs(root)?;
    Ok((s.f_bavail * s.f_frsize, count))
}

fn label(job: &Job, season: i64, number: Option<i64>) -> String {
    match number {
        Some(n) => format!("{} S{season:02}E{n:02}", job.title),
        None => job.title.clone(),
    }
}

/// The season and episodes from a file name, the season may come from a "Season 3" folder.
pub(crate) fn episode_of(path: &str) -> Option<(i64, Vec<i64>)> {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let r = parser::parse(files::stem(name));
    let numbers: Vec<i64> = r.episodes.iter().map(|e| i64::from(*e)).collect();
    if numbers.is_empty() {
        return None;
    }
    let season = match r.seasons.as_slice() {
        [s] => i64::from(*s),
        [] => dir.rsplit(' ').next()?.parse().ok()?,
        _ => return None,
    };
    Some((season, numbers))
}

fn compare(known: Vec<KnownFile>, disk: &Tree, report: &mut Report) -> Vec<Action> {
    let mut actions = vec![];
    let mut titles: HashMap<(bool, i64), Vec<KnownFile>> = HashMap::new();
    for k in known {
        titles.entry((k.job.kind == Kind::Movie, k.job.id)).or_default().push(k);
    }
    let empty = vec![];
    for rows in titles.into_values() {
        let job = rows[0].job.clone();
        let folder = job.path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
        let on_disk = disk.get(folder).filter(|d| !d.0).map_or(&empty, |d| &d.1);
        let here = |f: &Option<String>| f.as_ref().is_some_and(|f| on_disk.iter().any(|d| d.path == *f));
        if job.kind == Kind::Movie {
            if here(&rows[0].file) {
                continue;
            }
            if !on_disk.is_empty() {
                match pick_movie(on_disk) {
                    Ok(f) => {
                        report.found.push(label(&job, 0, None));
                        actions.push(Action::Set { job, season: 0, numbers: vec![], file: f.clone() });
                    }
                    Err(e) => report.unclear.push(format!("{}: {e}", job.title)),
                }
            } else if rows[0].file.is_some() {
                report.gone.push(label(&job, 0, None));
                actions.push(Action::Clear { job, season: 0, number: 0 });
            }
            continue;
        }
        let used: HashSet<&String> = rows.iter().filter_map(|r| r.file.as_ref()).collect();
        let mut filled: HashSet<(i64, i64)> = HashSet::new();
        for f in on_disk.iter().filter(|f| !used.contains(&f.path)) {
            let Some((season, numbers)) = episode_of(&f.path) else {
                report.unclear.push(format!("{}: {}", job.title, f.path));
                continue;
            };
            // A second file for an episode that already has one changes nothing.
            let free: Vec<i64> = numbers.into_iter()
                .filter(|n| rows.iter().any(|r| r.season == season && r.number == *n && !here(&r.file)) && filled.insert((season, *n)))
                .collect();
            if let Some(n) = free.first() {
                report.found.push(label(&job, season, Some(*n)));
                actions.push(Action::Set { job: job.clone(), season, numbers: free, file: f.clone() });
            }
        }
        for r in rows.iter().filter(|r| r.file.is_some() && !here(&r.file) && !filled.contains(&(r.season, r.number))) {
            report.gone.push(label(&job, r.season, Some(r.number)));
            actions.push(Action::Clear { job: job.clone(), season: r.season, number: r.number });
        }
    }
    actions
}

/// Deletes a folder only when there is no file in it, not even deeper.
pub(crate) fn prune(dir: &Path) {
    if let Ok(list) = fs::read_dir(dir) {
        for e in list.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
            prune(&e.path());
        }
    }
    let _ = fs::remove_dir(dir);
}

/// A title that says something about the episode. "TBA" or "Episode 5" does not.
fn telling(title: Option<&str>) -> Option<String> {
    let k = key(title?);
    let plain: String = k.chars().filter(|c| !c.is_ascii_digit()).collect();
    (!["", "tba", "tbd", "episode", "episode"].contains(&plain.as_str())).then_some(k)
}

/// Typos and abbreviations do not matter, four fifths of common letter pairs are enough.
fn alike(a: &str, b: &str) -> bool {
    let pairs = |s: &str| s.chars().zip(s.chars().skip(1)).collect::<Vec<_>>();
    let (x, mut y) = (pairs(a), pairs(b));
    let total = x.len() + y.len();
    let same = x.iter().filter(|p| y.iter().position(|q| q == *p).map(|i| y.swap_remove(i)).is_some()).count();
    a == b || (total > 0 && same * 2 * 5 >= total * 4)
}

/// Picks for each season the source whose numbering matches the library. The library comes from Sonarr
/// and uses TVDB, so the title or the date must match for at least four fifths of the common episodes.
/// The second value holds seasons where episodes would be added but the numbering does not match.
pub fn choose(known: &[EpisodeInfo], sources: &[Vec<EpisodeInfo>]) -> (Vec<EpisodeInfo>, Vec<i64>) {
    let (mut out, mut open): (Vec<EpisodeInfo>, _) = (vec![], HashSet::new());
    for source in sources {
        // Specials have their own order everywhere.
        let seasons: std::collections::BTreeSet<i64> = source.iter().map(|e| e.season).filter(|s| *s > 0).collect();
        let mut before = None;
        for s in seasons {
            let list: Vec<_> = source.iter().filter(|e| e.season == s).collect();
            let (mut same, mut all) = (0, 0);
            for e in &list {
                let Some(k) = known.iter().find(|k| k.season == s && k.number == e.number) else { continue };
                let titles = telling(k.title.as_deref()).zip(telling(e.title.as_deref())).map(|(a, b)| alike(&a, &b));
                let dates = k.date.as_deref().and_then(days).zip(e.date.as_deref().and_then(days)).map(|(a, b)| (a - b).abs() <= 2);
                if titles.is_some() || dates.is_some() {
                    all += 1;
                    same += usize::from(titles == Some(true) || dates == Some(true));
                }
            }
            // A new season has nothing to be compared with, the one before it from the same source decides.
            let ok = if all > 0 { same * 5 >= all * 4 } else { s == 1 || before == Some(s - 1) };
            if ok {
                before = Some(s);
            }
            let done = out.iter().any(|o| o.season == s);
            if ok && !done {
                out.extend(list.into_iter().cloned());
                open.remove(&s);
            } else if !done && list.iter().any(|e| !known.iter().any(|k| k.season == s && k.number == e.number)) {
                open.insert(s);
            }
        }
    }
    // Another order within the same season: episodes are paired by title and the number from the library stays.
    let mut waiting: Vec<_> = open.iter().copied().collect();
    waiting.sort_unstable();
    for s in waiting {
        let ours: Vec<_> = known.iter().filter(|k| k.season == s).filter_map(|k| Some((k, telling(k.title.as_deref())?))).collect();
        let last = known.iter().filter(|k| k.season == s).map(|k| k.number).max().unwrap_or(0);
        for source in sources {
            let named: Vec<_> = source.iter().filter(|e| e.season == s).filter_map(|e| Some((e, telling(e.title.as_deref())?))).collect();
            let pairs: Vec<_> = named.iter().map(|(e, t)| (*e, ours.iter().find(|(_, k)| alike(k, t)).map(|(k, _)| k.number))).collect();
            let same = pairs.iter().filter(|p| p.1.is_some()).count();
            if same < 3 || same * 5 < pairs.len() * 4 {
                continue;
            }
            let mut used = HashSet::new();
            out.extend(pairs.into_iter().filter_map(|(e, n)| Some(EpisodeInfo { number: n.or(Some(e.number).filter(|n| *n > last))?, ..e.clone() })).filter(|e| used.insert(e.number)));
            open.remove(&s);
            break;
        }
    }
    let mut open: Vec<_> = open.into_iter().collect();
    open.sort_unstable();
    (out, open)
}

/// The result of adding from the disk.
#[derive(Debug, Serialize)]
pub struct Adopted {
    pub id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl App {
    /// Compares the folders with the database. Unknown ones are only listed, files of the known ones are corrected.
    pub async fn scan(&self, only: Option<Kind>, write: bool, suggest: bool) -> Result<Report> {
        let _busy = files::free().await?;
        self.scan_now(only, write, suggest).await
    }

    /// Root folders, free space and the number of items that are not in the library yet.
    pub async fn folders(&self) -> Result<Vec<serde_json::Value>> {
        let mut out = vec![];
        let mut places = vec![];
        for kind in [Kind::Movie, Kind::Series] {
            places.extend(self.roots(kind).await?.into_iter().map(|r| (kind, r)));
        }
        for (kind, place) in places {
            let root = place.dir.clone();
            let known: HashSet<String> = self.store.known_files(kind).await?.iter().filter(|k| place.holds(&k.job.path)).filter_map(|k| k.job.path.trim_end_matches('/').rsplit('/').next().map(String::from)).collect();
            let look = tokio::task::spawn_blocking(move || unmapped(&root, &known, kind)).await?;
            let (free, count, problem) = match look {
                Ok((free, count)) => (Some(free), Some(count), None),
                Err(e) => (None, None, Some(e.to_string())),
            };
            out.push(serde_json::json!({"kind": kind, "path": place.path, "main": place.main, "free": free, "unmapped": count, "problem": problem}));
        }
        Ok(out)
    }

    async fn scan_now(&self, only: Option<Kind>, write: bool, suggest: bool) -> Result<Report> {
        let _doing = doing("Checking the disk");
        let mut report = Report::default();
        let mut places = vec![];
        for kind in [Kind::Movie, Kind::Series].into_iter().filter(|k| only.is_none_or(|o| o == *k)) {
            places.extend(self.roots(kind).await?.into_iter().map(|r| (kind, r)));
        }
        for (kind, root) in places {
            let at = root.dir.clone();
            let disk = match tokio::task::spawn_blocking(move || tree(&at)).await? {
                Ok(d) => d,
                // An unmounted additional disk must not stop the check of the others.
                Err(e) if !root.main => {
                    report.unclear.push(e.to_string());
                    continue;
                }
                Err(e) => return Err(e),
            };
            let known: Vec<KnownFile> = self.store.known_files(kind).await?.into_iter().filter(|k| root.holds(&k.job.path)).collect();
            let folders: HashSet<String> = known.iter().filter_map(|k| k.job.path.trim_end_matches('/').rsplit('/').next().map(String::from)).collect();
            let had = known.iter().filter(|k| k.file.is_some()).count();
            let before = report.gone.len();
            let known_movies: Vec<Job> = known.iter().filter(|k| kind == Kind::Movie && k.file.is_some()).map(|k| k.job.clone()).collect();
            let actions = compare(known, &disk, &mut report);
            let lost = report.gone.len() - before;
            // An unmounted disk looks the same as deleted files.
            ensure!(lost <= (had / 10).max(5), "{lost} files are missing from {} at once, nothing was changed. Check that the disk is mounted.", root.dir.display());
            if write {
                if kind == Kind::Movie {
                    self.check_versions(&known_movies, &disk).await?;
                }
                for a in actions {
                    self.apply(a).await?;
                }
                self.store.main_versions().await?;
                self.fill_quality(kind, None).await?;
            }
            for (name, (loose, videos)) in disk {
                if folders.contains(&name) || videos.is_empty() || (loose && kind == Kind::Series) {
                    continue;
                }
                let r = parser::parse(if loose { files::stem(&name) } else { &name });
                report.unknown.push(Folder {
                    kind, root: root.path.clone(), loose, videos: videos.len(), size: videos.iter().map(|v| v.size).sum(),
                    title: if r.title.is_empty() { name.clone() } else { r.title }, year: r.year.map(i64::from), name, hits: vec![], sure: false,
                });
            }
        }
        for list in [&mut report.found, &mut report.gone, &mut report.unclear] {
            list.sort();
        }
        report.unknown.sort_by(|a, b| a.name.cmp(&b.name));
        if suggest && let Some(tmdb) = self.tmdb.get() {
            let settings = Settings::load(&self.store).await?;
            // A few at a time, a new library can have hundreds of folders.
            let mut found: HashMap<usize, Vec<Hit>> = HashMap::new();
            let titles: Vec<(usize, String)> = report.unknown.iter().map(|f| f.title.clone()).enumerate().take(500).collect();
            for some in titles.chunks(8) {
                let mut jobs = tokio::task::JoinSet::new();
                for (i, title) in some.iter().cloned() {
                    let (tmdb, lang) = (tmdb.clone(), settings.lang().to_string());
                    jobs.spawn(async move { (i, tmdb.search(&title, &lang).await.inspect_err(|e| eprintln!("tmdb: {e:#}")).unwrap_or_default()) });
                }
                found.extend(jobs.join_all().await);
            }
            for (i, f) in report.unknown.iter_mut().enumerate() {
                let mut hits: Vec<Hit> = found.remove(&i).unwrap_or_default().into_iter().filter(|h| h.kind == f.kind).collect();
                let want = key(&f.title);
                let same = |h: &Hit| key(&h.title) == want || h.original_title.as_deref().is_some_and(|t| key(t) == want);
                hits.sort_by_key(|h| (!same(h), f.year.is_some() && h.year != f.year));
                f.sure = hits.first().is_some_and(|h| same(h) && (h.year == f.year || (f.year.is_none() && hits.iter().filter(|x| same(x)).count() == 1)));
                hits.truncate(6);
                f.hits = hits;
            }
        }
        Ok(report)
    }

    async fn apply(&self, a: Action) -> Result<()> {
        match a {
            Action::Set { job, season, numbers, file } => {
                let folder = job.path.rsplit('/').next().unwrap_or_default();
                let (own, dir) = (parser::parse(files::stem(files::base(&file.path))), parser::parse(folder));
                let mut r = own;
                r.resolution = r.resolution.or(dir.resolution);
                r.source = r.source.or(dir.source);
                if r.audio.is_empty() {
                    r.audio = dir.audio;
                }
                if let Ok(at) = self.place(job.kind, &job.path).await.and_then(|p| inside(&p.1, &file.path)) {
                    probe::complete(&mut r, at).await;
                }
                self.store.set_file(&job, season, &numbers, &file.path, file.size, &quality(&r), &languages(&r)).await?;
                self.note(&job, season, numbers.first().copied(), "fileFound", &file.path).await
            }
            Action::Clear { job, season, number } => {
                self.store.clear_file(&job, season, number).await?;
                self.note(&job, season, Some(number), "fileMissing", "").await
            }
        }
    }

    /// Other versions that somebody deleted from the disk disappear from the library too.
    async fn check_versions(&self, movies: &[Job], disk: &Tree) -> Result<()> {
        for job in movies {
            for v in self.store.versions(job.id).await? {
                let folder = job.path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
                if !disk.get(folder).is_some_and(|d| d.1.iter().any(|f| f.path == v.file)) {
                    self.store.drop_version(job.id, &v.file).await?;
                    self.note(job, 0, None, "fileMissing", &v.file).await?;
                }
            }
        }
        Ok(())
    }

    /// Moves a found file to a movie that is already in the library: as another version, or instead of the main one.
    async fn merge(&self, movie: &KnownFile, root: &Root, name: &str, how: Merge) -> Result<i64> {
        let dir = self.beside(root, &movie.job).await?;
        let root = &root.dir;
        let at = inside(root, name)?;
        let loose = at.is_file();
        let mut found = vec![];
        if loose {
            found.push(Source { path: name.into(), size: at.metadata()?.len() as i64 });
        } else {
            walk(&at, "", 4, &mut found)?;
        }
        let video = pick_movie(&found)?;
        let from = if loose { at.clone() } else { inside(&at, &video.path)? };
        let file = files::base(&video.path);
        ensure!(dir.is_dir(), "The folder of the movie {} was not found", movie.job.path);
        // Subtitles with the same name go together with the video.
        let mut moves = vec![(from.clone(), dir.join(file))];
        moves.extend(files::sidecars(&from, &dir.join(file))?);
        for (_, to) in &moves {
            ensure!(to.symlink_metadata().is_err(), "The movie already has the file {}", files::base(&to.to_string_lossy()));
        }
        for (a, b) in &moves {
            fs::rename(a, b).context("The file could not be moved")?;
        }
        let mut r = parser::parse(files::stem(file));
        let outer = parser::parse(name);
        r.resolution = r.resolution.or(outer.resolution);
        r.source = r.source.or(outer.source);
        probe::complete(&mut r, dir.join(file)).await;
        let (id, q, l) = (movie.job.id, quality(&r), languages(&r));
        if how == Merge::Version {
            self.store.add_version(id, file, video.size, &q, &l).await?;
            self.note(&movie.job, 0, None, "versionAdded", file).await?;
        } else {
            self.store.set_file(&movie.job, 0, &[], file, video.size, &q, &l).await?;
            self.note(&movie.job, 0, None, "fileFound", file).await?;
            // The old one goes to the trash only after the new one is in place.
            if let Some(old) = &movie.file && dir.join(old).is_file() {
                files::trash(root, &inside(&dir, old)?)?;
            }
        }
        // Only an empty folder is deleted, anything else stays in it.
        if !loose {
            prune(&at);
        }
        self.tell_players(Kind::Movie).await?;
        Ok(id)
    }

    /// The folder of the title something is to be moved to. Files are not moved between disks.
    async fn beside(&self, root: &Root, job: &Job) -> Result<PathBuf> {
        let (own, dir) = self.place(job.kind, &job.path).await?;
        ensure!(own.path == root.path, "You have {} in folder {}. Ransackarr does not move files between library folders, move them on the disk.", job.title, own.path);
        Ok(dir)
    }

    /// Tells the players that something in the library changed. An error of one does not hold up the other.
    pub(crate) async fn tell_players(&self, kind: Kind) -> Result<()> {
        let s = Settings::load(&self.store).await?;
        let (plex, jellyfin) = tokio::join!(self.plex_refresh(&s, Some(kind)), self.jellyfin_refresh(&s));
        for (name, e) in [("Plex", plex.err()), ("Jellyfin", jellyfin.err())] {
            if let Some(e) = e {
                self.store.trouble(name, &e).await;
            }
        }
        Ok(())
    }

    /// Reads videos we know nothing about yet. At most half a minute at a time so as not to hold up other jobs.
    pub(crate) async fn probe_library(&self) -> Result<()> {
        let start = std::time::Instant::now();
        let todo = self.store.unprobed().await?;
        if todo.is_empty() {
            return Ok(());
        }
        let _doing = doing(format!("Reading videos, {} left", todo.len()));
        for (kind, dir, file, size) in todo {
            if start.elapsed().as_secs() >= 30 {
                break;
            }
            let kind = if kind == "movie" { Kind::Movie } else { Kind::Series };
            let Ok((_, at)) = self.place(kind, &dir).await else { continue };
            let Ok(path) = inside(&at, &file) else { continue };
            // The folder may be unmounted right now, it is tried again next time.
            if !path.is_file() {
                continue;
            }
            match probe::media(&path).await {
                Ok(m) => self.store.set_media(&dir, &file, size, &m.unwrap_or_default()).await?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => {
                    self.store.say(Level::Warn, "Reading video", format!("{file}: {e}")).await;
                    self.store.set_media(&dir, &file, size, &probe::Media::default()).await?;
                }
            }
        }
        Ok(())
    }

    /// Finds out which collections the movies belong to and downloads their contents.
    pub async fn load_collections(&self) -> Result<()> {
        let Some(tmdb) = self.tmdb.get() else { return Ok(()) };
        let s = Settings::load(&self.store).await?;
        for id in self.store.without_collection(s.lang()).await? {
            match tmdb.details(Kind::Movie, id, s.lang()).await {
                Ok(d) => self.store.save_meta(&d).await?,
                Err(e) => self.store.say(Level::Warn, "Collections", format!("film {id}: {e:#}")).await,
            }
        }
        for id in self.store.old_collections(s.lang()).await? {
            match tmdb.collection(id, s.lang()).await {
                Ok(c) => self.store.save_collection(&c).await?,
                Err(e) => self.store.say(Level::Warn, "Collections", format!("kolekcia {id}: {e:#}")).await,
            }
        }
        Ok(())
    }

    /// Files without a quality in the name get it from the video, otherwise every other version would seem better.
    async fn fill_quality(&self, kind: Kind, only: Option<i64>) -> Result<()> {
        for k in self.store.known_files(kind).await?.into_iter().filter(|k| only.is_none_or(|id| k.job.id == id)) {
            let (Some(file), "" | "Unknown") = (&k.file, k.quality.as_deref().unwrap_or("")) else { continue };
            let mut r = parser::parse(files::stem(files::base(file)));
            probe::complete(&mut r, inside(&self.place(kind, &k.job.path).await?.1, file)?).await;
            if r.resolution.is_some() {
                let known = k.languages.clone().filter(|l| !["", "[]"].contains(&l.as_str()));
                self.store.describe(&k, &quality(&r), &known.unwrap_or_else(|| languages(&r))).await?;
            }
        }
        Ok(())
    }

    /// Only a file no longer used by any episode goes to the trash.
    pub(crate) async fn drop_unused(&self, root: &Path, dir: &Path, job: &Job, old: impl Iterator<Item = String>) -> Result<()> {
        for f in old.collect::<HashSet<_>>() {
            if !self.store.uses_file(job, &f).await? && dir.join(&f).is_file() {
                files::trash(root, &inside(dir, &f)?)?;
            }
        }
        Ok(())
    }

    /// Moves episodes from another folder of the same series. `Version` only fills in the missing ones,
    /// `Replace` also swaps those that already have a file. What does not fit stays in place.
    async fn merge_series(&self, series: &Job, root: &Root, name: &str, tmdb_id: i64, how: Merge) -> Result<Adopted> {
        let dir = self.beside(root, series).await?;
        let root = &root.dir;
        let at = inside(root, name)?;
        let mut found = vec![];
        walk(&at, "", 4, &mut found)?;
        found.sort_by(|a, b| a.path.cmp(&b.path));
        let (mut moved, mut left, mut id) = (0, 0, 0);
        for f in found {
            // The state is read again, the previous file may have just taken the same episode.
            let rows: Vec<_> = self.store.known_files(Kind::Series).await?.into_iter().filter(|k| k.tmdb_id == Some(tmdb_id)).collect();
            let job = rows.first().context("The series is not in the library")?.job.clone();
            id = job.id;
            let Some((season, numbers)) = episode_of(&f.path) else {
                left += 1;
                continue;
            };
            let mine: Vec<_> = rows.iter().filter(|k| k.season == season && numbers.contains(&k.number)).collect();
            let taken = mine.iter().any(|k| k.file.as_ref().is_some_and(|x| dir.join(x).is_file()));
            let relative = format!("{}/{}", self.store.season_folder(id, season).await?, files::base(&f.path));
            let (from, to) = (inside(&at, &f.path)?, inside(&dir, &relative)?);
            if mine.len() != numbers.len() || (taken && how == Merge::Version) || to.symlink_metadata().is_ok() {
                left += 1;
                continue;
            }
            fs::create_dir_all(to.parent().context("invalid path")?).context("The folder could not be created")?;
            for (a, b) in files::sidecars(&from, &to)? {
                if b.symlink_metadata().is_err() {
                    fs::rename(a, b).context("The subtitles could not be moved")?;
                }
            }
            fs::rename(&from, &to).context("The file could not be moved")?;
            let mut r = parser::parse(files::stem(files::base(&f.path)));
            probe::complete(&mut r, to).await;
            self.store.set_file(&job, season, &numbers, &relative, f.size, &quality(&r), &languages(&r)).await?;
            self.note(&job, season, numbers.first().copied(), "fileFound", files::base(&f.path)).await?;
            self.drop_unused(root, &dir, &job, mine.iter().filter_map(|k| k.file.clone())).await?;
            moved += 1;
        }
        ensure!(moved > 0, "Nothing was moved, you already have these episodes or they cannot be identified");
        prune(&at);
        self.tell_players(Kind::Series).await?;
        Ok(Adopted { id, note: Some(format!("Moved: {moved}{}", if left > 0 { format!(", left in the original folder: {left}") } else { String::new() })) })
    }

    /// Moves another version of a movie to the trash.
    pub async fn remove_version(&self, movie: i64, file: &str) -> Result<()> {
        self.not_playing(Kind::Movie, movie, None, None).await?;
        let _busy = files::free().await?;
        ensure!(self.store.versions(movie).await?.iter().any(|v| v.file == file), "This version is not in the library");
        let k = self.store.known_files(Kind::Movie).await?.into_iter().find(|k| k.job.id == movie).context("The movie is not in the library")?;
        let (root, dir) = self.place(Kind::Movie, &k.job.path).await?;
        let at = inside(&dir, file)?;
        if at.is_file() {
            files::trash(&root.dir, &at)?;
        }
        self.store.drop_version(movie, file).await?;
        self.note(&k.job, 0, None, "versionRemoved", file).await?;
        self.tell_players(Kind::Movie).await
    }

    pub(crate) async fn note(&self, job: &Job, season: i64, episode: Option<i64>, event: &str, name: &str) -> Result<()> {
        let series = job.kind == Kind::Series;
        let t = Target { kind: Some(job.kind), id: job.id, season: series.then_some(season), ..Default::default() };
        self.store.log(&t, episode.filter(|_| series), event, name, "").await
    }

    /// Adds a title to the library whose folder is already on the disk.
    pub async fn adopt(&self, kind: Kind, root: Option<&str>, name: &str, tmdb_id: i64, how: Option<Merge>) -> Result<Adopted> {
        ensure!(!name.contains('/') && !name.starts_with('.'), "Invalid folder");
        // The data are downloaded before the library is locked, so that others do not wait for TMDB.
        let known = self.store.known_files(kind).await?.iter().any(|k| k.tmdb_id == Some(tmdb_id) && k.file.is_some());
        let ready = if known { None } else { Some(self.title_data(kind, tmdb_id).await?) };
        let _busy = files::free().await?;
        let place = self.root(kind, root).await?;
        let root = &place.dir;
        let at = inside(root, name)?;
        let info = at.symlink_metadata().ok().context("The folder was not found")?;
        ensure!(info.is_dir() || (info.is_file() && kind == Kind::Movie && files::is_video(name)), "This is not a title folder");
        ensure!(!self.store.known_files(kind).await?.iter().any(|k| place.holds(&k.job.path) && files::base(k.job.path.trim_end_matches('/')) == name), "The folder already belongs to another title");
        if let Some(own) = self.store.known_files(kind).await?.into_iter().find(|k| k.tmdb_id == Some(tmdb_id) && k.file.is_some()) {
            return match how {
                Some(how) if kind == Kind::Movie => Ok(Adopted { id: self.merge(&own, &place, name, how).await?, note: None }),
                Some(how) => self.merge_series(&own.job, &place, name, tmdb_id, how).await,
                _ => bail!("{} is already in the library and has a file", own.job.title),
            };
        }
        let (d, episodes) = match ready {
            Some(x) => x,
            None => self.title_data(kind, tmdb_id).await?,
        };
        let folder = if info.is_file() {
            // A loose file gets its own folder, as the other movies have.
            let folder = crate::store::folder(&d.title, d.year);
            let dir: PathBuf = inside(root, &folder)?;
            fs::create_dir_all(&dir).context("The folder could not be created")?;
            let to = dir.join(name);
            ensure!(to.symlink_metadata().is_err(), "Folder {folder} already has such a file");
            fs::rename(&at, to).context("The file could not be moved")?;
            folder
        } else {
            name.to_string()
        };
        let id = self.store.adopt(&d, &episodes, &format!("{}/{folder}", place.path)).await?;
        self.find_files(kind, &place, id).await?;
        Ok(Adopted { id, note: None })
    }

    async fn title_data(&self, kind: Kind, tmdb_id: i64) -> Result<(crate::tmdb::Details, Vec<EpisodeInfo>)> {
        let tmdb = self.tmdb.get().context("The TMDB token is missing")?;
        let d = self.details(kind, tmdb_id).await?;
        let episodes = if kind == Kind::Series { tmdb.episodes_in(crate::lang::tag(&d.lang), tmdb_id, &d.seasons).await? } else { vec![] };
        Ok((d, episodes))
    }

    /// Finds the files of a single title, without going through the whole library.
    async fn find_files(&self, kind: Kind, root: &Root, id: i64) -> Result<()> {
        let known: Vec<KnownFile> = self.store.known_files(kind).await?.into_iter().filter(|k| k.job.id == id).collect();
        let Some(name) = known.first().map(|k| files::base(k.job.path.trim_end_matches('/')).to_string()) else { return Ok(()) };
        let at = inside(&root.dir, &name)?;
        let videos = tokio::task::spawn_blocking(move || {
            let mut out = vec![];
            walk(&at, "", 4, &mut out).map(|()| out)
        }).await?.context("The folder cannot be read")?;
        for a in compare(known, &Tree::from([(name, (false, videos))]), &mut Report::default()) {
            self.apply(a).await?;
        }
        self.store.main_versions().await?;
        self.fill_quality(kind, Some(id)).await
    }

    /// Adds new episodes and dates from TMDB. Returns what was added.
    pub async fn refresh(&self, write: bool) -> Result<Vec<String>> {
        let news = self.refresh_some(write, None).await?;
        if write {
            self.store.say(Level::Info, "Data refresh", if news.is_empty() { "Nothing new".into() } else { news.join(". ") }).await;
        }
        Ok(news)
    }

    /// Refreshes the data of one title and checks its files on the disk.
    pub async fn refresh_title(&self, kind: Kind, id: i64) -> Result<Vec<String>> {
        let news = self.refresh_some(true, Some((kind, id))).await?;
        self.scan(Some(kind), true, false).await?;
        Ok(news)
    }

    async fn refresh_some(&self, write: bool, only: Option<(Kind, i64)>) -> Result<Vec<String>> {
        let _doing = doing("Refreshing title data");
        let mine = |kind: Kind, id: i64| only.is_none_or(|o| o == (kind, id));
        let tmdb = self.tmdb.get().context("The TMDB token is missing")?;
        let mut news = vec![];
        let settings = Settings::load(&self.store).await?;
        let lang = settings.lang();
        // Episode titles are rewritten only when the language changed. Imported series keep theirs.
        let named: Option<String> = sqlx::query_scalar("SELECT value FROM setting WHERE key = 'episode_lang'").fetch_optional(&self.store.db).await?;
        let rename = named.as_deref().unwrap_or("en") != lang;
        let mut complete = true;
        for s in self.store.series_to_refresh().await?.into_iter().filter(|s| mine(Kind::Series, s.id)) {
            let result = async {
                let d = tmdb.details(Kind::Series, s.tmdb_id, lang).await?;
                let known = self.store.known_episodes(s.id).await?;
                // Our own series are numbered by TMDB, there is nothing to compare.
                let (good, skipped) = if s.origin == "app" {
                    (tmdb.episodes_in(crate::lang::tag(lang), s.tmdb_id, &d.seasons).await?, vec![])
                } else {
                    let mut sources = vec![tmdb.episodes_in("en-US", s.tmdb_id, &d.seasons).await?];
                    let (good, open) = choose(&known, &sources);
                    match (&self.tvmaze, s.tvdb_id) {
                        (Some(maze), Some(tvdb)) if !open.is_empty() => {
                            sources.push(maze.episodes(tvdb).await.inspect_err(|e| eprintln!("tvmaze: {e:#}")).unwrap_or_default());
                            choose(&known, &sources)
                        }
                        _ => (good, open),
                    }
                };
                let new = good.iter().filter(|e| !known.iter().any(|k| k.season == e.season && k.number == e.number)).count();
                if write {
                    self.store.save_meta(&d).await?;
                    self.store.refresh_episodes(s.id, &good, d.ended, rename && s.origin == "app").await?;
                }
                let mut line = vec![];
                if new > 0 {
                    line.push(format!("new episodes: {new}"));
                }
                if !skipped.is_empty() {
                    line.push(format!("different numbering, season {} is not filled in", skipped.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")));
                }
                if !line.is_empty() {
                    news.push(format!("{}: {}", s.title, line.join("; ")));
                }
                anyhow::Ok(())
            };
            // One unavailable series must not stop the others.
            if let Err(e) = result.await {
                complete = false;
                self.store.say(Level::Warn, "Data refresh", format!("{}: {e:#}", s.title)).await;
            }
        }
        if rename && complete && write && only.is_none() {
            sqlx::query("INSERT OR REPLACE INTO setting (key, value) VALUES ('episode_lang', ?)").bind(lang).execute(&self.store.db).await?;
        }
        for (id, tmdb_id, title) in self.store.movies_to_refresh(only.is_some()).await?.into_iter().filter(|m| mine(Kind::Movie, m.0)) {
            match tmdb.details(Kind::Movie, tmdb_id, lang).await {
                Ok(d) if write => {
                    self.store.save_meta(&d).await?;
                    self.store.set_release(id, d.available.as_ref().or(d.date.as_ref())).await?;
                }
                Ok(d) => news.push(format!("{title}: available {:?}", d.available.or(d.date))),
                Err(e) => self.store.say(Level::Warn, "Data refresh", format!("{title}: {e:#}")).await,
            }
        }
        Ok(news)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(season: i64, number: i64, title: &str, date: &str) -> EpisodeInfo {
        EpisodeInfo { season, number, title: Some(title.into()), date: Some(format!("{date}T00:00:00Z")) }
    }

    #[test]
    fn choosing_the_episode_source() {
        let known = [ep(1, 1, "Pups and the Kitty", "2024-01-02"), ep(1, 2, "Pups & the Train", "2024-01-09"), ep(2, 1, "Bowling", "2025-01-01"), ep(2, 2, "The Diner", "2025-01-08")];
        // The first season matches by titles although the dates differ. In the second one the first source has another order.
        let a = vec![ep(0, 1, "Special", "2024-05-01"), ep(1, 1, "Pups and Kitty", "2020-01-01"), ep(1, 2, "Pups and the Train", "2020-01-08"), ep(1, 3, "New", "2024-01-15"),
            ep(2, 1, "America", "2024-06-01"), ep(2, 2, "Canyon", "2024-06-08"), ep(2, 3, "Bowling", "2024-06-15"), ep(3, 1, "Wrong", "2026-01-01")];
        let b = vec![ep(2, 1, "Bowling", "2025-01-01"), ep(2, 2, "The Diner", "2025-01-08"), ep(2, 3, "Right", "2025-01-15"), ep(3, 1, "TBA", "2026-01-01")];
        let list = |x: &(Vec<EpisodeInfo>, Vec<i64>)| x.0.iter().map(|e| (e.season, e.number)).collect::<Vec<_>>();
        let one = choose(&known, std::slice::from_ref(&a));
        assert_eq!((list(&one), one.1.clone()), (vec![(1, 1), (1, 2), (1, 3)], vec![2, 3]));
        let two = choose(&known, &[a, b]);
        assert_eq!((list(&two), two.1.clone()), (vec![(1, 1), (1, 2), (1, 3), (2, 1), (2, 2), (2, 3), (3, 1)], vec![]));
        assert_eq!(two.0[5].title.as_deref(), Some("Right"));
        // The same episodes in another order keep the number from the library, only the new one at the end is added.
        let ours = [ep(9, 1, "Bigger House", "2025-08-04"), ep(9, 2, "Jigsaw Festival", "2025-09-01"), ep(9, 3, "Hobbies", "2025-09-14"), ep(9, 4, "New Baby", "2025-08-12")];
        let theirs = vec![ep(9, 1, "Hobbies", "2020-01-01"), ep(9, 2, "New Baby", "2020-01-01"), ep(9, 3, "Bigger House", "2020-01-01"), ep(9, 4, "Jigsaw Festival", "2020-01-01"), ep(9, 5, "Fairyland", "2026-10-05"), ep(9, 6, "Episode 6", "2026-10-06")];
        let moved = choose(&ours, &[theirs]);
        assert_eq!((list(&moved), moved.1.clone()), (vec![(9, 3), (9, 4), (9, 1), (9, 2), (9, 5)], vec![]));
        // Shifted numbering: season 12 of the second source is not our next one.
        assert!(choose(&[ep(11, 1, "Our", "2026-01-01")], &[vec![ep(11, 1, "Other", "2023-01-01"), ep(12, 1, "Next", "2024-01-01")]]).0.is_empty());
    }

    #[test]
    fn episode_from_a_path() {
        assert_eq!(episode_of("Season 8/s08e07 - Lízino rande.mkv"), Some((8, vec![7])));
        assert_eq!(episode_of("Season 11/S11E22 Nedostatek.mkv"), Some((11, vec![22])));
        assert_eq!(episode_of("bonus.mkv"), None);
    }
}
