//! Moving finished files to the library. An existing file is never overwritten,
//! a replaced one goes to the trash and the original stays in qBittorrent.

use crate::{
    decide::Target,
    events::{Level, doing},
    manage, names,
    parser::{self, Release},
    profile,
    qbit::Item,
    torrent::Client,
    settings::{Note, Settings},
    store::{Job, Have},
    tmdb::Kind,
    web::App,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const TRASH: &str = ".ransackarr-trash";
const VIDEO: [&str; 8] = ["mkv", "mp4", "avi", "m4v", "ts", "mov", "wmv", "m2ts"];
pub(crate) const SUBTITLES: [&str; 4] = ["srt", "ass", "ssa", "sub"];

/// A move and a disk check must not run at once, the check would see a half-finished state.
pub(crate) static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Short work is waited for, during a long one the user is told why.
pub(crate) async fn free() -> Result<tokio::sync::MutexGuard<'static, ()>> {
    tokio::time::timeout(std::time::Duration::from_secs(10), BUSY.lock()).await.context("Another change in the library is still running, try again in a moment")
}

/// Where the folders that qBittorrent calls `/downloads` and the library `/movies` and `/tv` are on this machine.
#[derive(Debug, Clone)]
pub struct Dirs {
    pub downloads: PathBuf,
    pub movies: PathBuf,
    pub tv: PathBuf,
}

/// A path inside a root. Names from a torrent are foreign input, neither `..` nor an absolute path gets through.
pub(crate) fn inside(root: &Path, rest: &str) -> Result<PathBuf> {
    let rest = Path::new(rest.trim_end_matches('/'));
    ensure!(
        rest.components().count() > 0 && rest.components().all(|c| matches!(c, Component::Normal(_))),
        "Invalid path {}", rest.display()
    );
    Ok(root.join(rest))
}

pub(crate) fn ext(name: &str) -> String {
    Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub(crate) fn is_video(name: &str) -> bool {
    VIDEO.contains(&ext(name).as_str())
}

pub(crate) fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |x| x.0)
}

pub(crate) fn base(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// One downloaded file: its path from the download folder and its size.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub path: String,
    pub size: i64,
}

fn videos(all: &[Source]) -> Result<Vec<&Source>> {
    let list: Vec<_> = all.iter().filter(|f| VIDEO.contains(&ext(&f.path).as_str()) && !base(&f.path).starts_with('.')).collect();
    // A sample is short and says so in its name. If it is the only one, it is not a sample.
    let real: Vec<_> = list.iter().copied()
        .filter(|f| list.len() == 1 || f.size > 300_000_000 || !f.path.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| w == "sample"))
        .collect();
    if real.is_empty() {
        let packed = all.iter().any(|f| ["rar", "zip", "7z"].contains(&ext(&f.path).as_str()));
        bail!(if packed { "The video is packed in an archive, unpack it yourself" } else { "There is no video in the download" });
    }
    Ok(real)
}

pub(crate) fn pick_movie(all: &[Source]) -> Result<&Source> {
    let mut list = videos(all)?;
    list.sort_by_key(|f| -f.size);
    ensure!(list.len() == 1 || list[1].size * 2 < list[0].size, "It contains several large videos, pick the right one yourself");
    Ok(list[0])
}

type Picked<'a> = (&'a Source, i64, Vec<i64>);

/// Which file is which episode. The second value holds the videos that could not be identified.
fn pick_episodes<'a>(all: &'a [Source], season: i64, asked: &[i64]) -> Result<(Vec<Picked<'a>>, Vec<&'a str>)> {
    let list = videos(all)?;
    let (mut known, mut unknown): (Vec<Picked>, _) = (vec![], vec![]);
    for f in &list {
        let r = parser::parse(stem(base(&f.path)));
        let numbers: Vec<i64> = r.episodes.iter().map(|e| i64::from(*e)).collect();
        match (r.seasons.as_slice(), numbers.is_empty()) {
            ([s], false) => known.push((*f, i64::from(*s), numbers)),
            // A single video for a requested episode does not need a number in its name.
            ([], true) if list.len() == 1 && !asked.is_empty() => known.push((*f, season, asked.to_vec())),
            _ => unknown.push(base(&f.path)),
        }
    }
    Ok((known, unknown))
}

#[derive(Debug, PartialEq)]
pub enum Placed {
    Linked,
    Copied,
    Already,
}

fn explain(e: io::Error, what: &str) -> anyhow::Error {
    let text = match e.kind() {
        io::ErrorKind::ReadOnlyFilesystem => "The library folder is mounted read-only".into(),
        io::ErrorKind::PermissionDenied => format!("Permission missing: {what}"),
        io::ErrorKind::StorageFull => "The disk is full".into(),
        io::ErrorKind::NotFound => format!("Not found: {what}"),
        _ => format!("{what}: {e}"),
    };
    anyhow::anyhow!(text)
}

/// Puts a file into the library with a hardlink, and if that is not possible, by copying through a temporary file.
pub fn place(src: &Path, src_root: &Path, dest: &Path, root: &Path) -> Result<Placed> {
    let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let real = src.canonicalize().map_err(|e| explain(e, &name(src)))?;
    let from = src_root.canonicalize().map_err(|e| explain(e, "download folder"))?;
    ensure!(real.starts_with(from) && real.is_file(), "The file is outside the download folder");
    // A missing root means an unmounted disk, it must not be silently created then.
    let top = root.canonicalize().map_err(|e| explain(e, "library folder"))?;
    let dir = dest.parent().context("invalid target")?;
    fs::create_dir_all(dir).map_err(|e| explain(e, &name(dir)))?;
    ensure!(dir.canonicalize()?.starts_with(top), "The target is outside the library");

    let size = real.metadata()?.len();
    if let Ok(old) = dest.symlink_metadata() {
        ensure!(old.is_file() && old.len() == size, "{} already exists in the library and is different", name(dest));
        return Ok(Placed::Already);
    }
    if fs::hard_link(&real, dest).is_ok() {
        return Ok(Placed::Linked);
    }
    let tmp = dir.join(format!(".ransackarr-{}.part", std::process::id()));
    let copy = || -> io::Result<()> {
        fs::copy(&real, &tmp)?;
        let f = fs::OpenOptions::new().write(true).open(&tmp)?;
        f.sync_all()?;
        if f.metadata()?.len() != size {
            return Err(io::Error::other("the copy is incomplete"));
        }
        if dest.symlink_metadata().is_ok() {
            return Err(io::Error::other("the target appeared in the meantime"));
        }
        fs::rename(&tmp, dest)
    };
    if let Err(e) = copy() {
        let _ = fs::remove_file(&tmp);
        return Err(explain(e, &name(dest)));
    }
    Ok(Placed::Copied)
}

/// Moves a replaced file to the trash in the same library.
/// Subtitles that belong to the video and their new place next to it.
pub(crate) fn sidecars(video: &Path, to: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (own, mut out) = (name(video), vec![]);
    for e in fs::read_dir(video.parent().context("invalid path")?)? {
        let sub = e?.file_name().to_string_lossy().into_owned();
        if SUBTITLES.contains(&ext(&sub).as_str()) && sub.strip_prefix(stem(&own)).is_some_and(|t| t.starts_with('.')) {
            out.push((video.with_file_name(&sub), to.with_file_name(&sub)));
        }
    }
    Ok(out)
}

/// The name of an item in the trash is the time of the move in milliseconds.
pub(crate) fn stamp() -> Result<u128> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())
}

pub(crate) fn trash(root: &Path, file: &Path) -> Result<()> {
    trash_at(root, file, stamp()?)
}

/// Files with the same time are one item in the trash.
pub(crate) fn trash_at(root: &Path, file: &Path, now: u128) -> Result<()> {
    let to = root.join(TRASH).join(now.to_string()).join(file.strip_prefix(root)?);
    fs::create_dir_all(to.parent().context("invalid trash")?).map_err(|e| explain(e, "trash"))?;
    let subs = sidecars(file, &to)?;
    fs::rename(file, &to).map_err(|e| explain(e, "moving to the trash"))?;
    // Subtitles stay if another video uses them under the same name.
    let own = stem(base(&file.to_string_lossy())).to_string();
    let shared = fs::read_dir(file.parent().context("invalid path")?)?.flatten().any(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        is_video(&n) && stem(&n) == own
    });
    if !shared {
        for (a, b) in subs {
            fs::rename(a, b).map_err(|e| explain(e, "moving subtitles to the trash"))?;
        }
    }
    Ok(())
}

pub(crate) fn quality(r: &Release) -> String {
    [r.source.map(String::from), r.resolution.map(|x| format!("{x}p"))].into_iter().flatten().collect::<Vec<_>>().join("-")
}

pub(crate) fn languages(r: &Release) -> String {
    let names: Vec<_> = r.audio.iter().map(|l| crate::parser::language_name(l)).collect();
    serde_json::to_string(&names).unwrap_or_default()
}

struct Done {
    count: usize,
    unknown: Vec<String>,
}

/// Effective seeding goal: tracker settings override the global default so private tracker rules stay intact.
pub(crate) fn seed_goal(s: &Settings, x: &crate::store::Seeding) -> (Option<f64>, Option<f64>) {
    if x.goal_ratio.is_some() || x.goal_hours.is_some() {
        (x.goal_ratio.filter(|&r| r > 0.0), x.goal_hours.filter(|&h| h > 0.0))
    } else {
        ((s.seed_ratio > 0.0).then_some(s.seed_ratio), (s.seed_hours > 0.0).then_some(s.seed_hours))
    }
}

/// Whether a finished, healthy seeding torrent has reached its ratio or time goal.
pub(crate) fn seed_done(item: &Item, ratio: Option<f64>, hours: Option<f64>) -> bool {
    if item.progress < 1.0 || ["error", "missingFiles", "checking", "moving"].iter().any(|w| item.state.starts_with(w)) {
        return false;
    }
    ratio.is_some_and(|r| item.ratio >= r) || hours.is_some_and(|h| item.seeding_time as f64 >= h * 3600.0)
}

impl App {
    /// Goes through finished torrents and stores them in the library. Returns the number of moved videos.
    pub async fn import_done(&self) -> Result<usize> {
        let s = Settings::load(&self.store).await?;
        if s.qbit_url.is_empty() {
            return Ok(0);
        }
        // The Status page reports an unavailable qBittorrent.
        let _ = self.forget_seeds(&s).await;
        let jobs = self.store.jobs().await?;
        if jobs.is_empty() {
            return Ok(0);
        }
        let client = self.qbit(&s).await?;
        let live = client.list(&s.qbit_category).await?;
        let playing = self.playing().await?;
        let _busy = BUSY.lock().await;
        let mut total = 0;
        for job in jobs {
            let item = live.iter().find(|i| i.hash.eq_ignore_ascii_case(&job.hash));
            if self.store.absent(&job.hash, item.is_none()).await? && !client.exists(&job.hash).await? {
                // The title stays monitored, but the same release is no longer picked automatically.
                let t = Target { kind: Some(job.kind), id: job.id, season: job.season, ..Default::default() };
                self.store.log(&t, None, "torrentGone", &job.name, "").await?;
                self.store.drop_download(&job.hash).await?;
                self.notify(&s, Note::Trouble, &format!("The torrent was deleted in the torrent client, {}: {}", job.title, job.name)).await;
            }
            let Some(item) = item else { continue };
            if item.progress < 1.0 {
                let waiting = ["paused", "stopped", "queued", "checking"].iter().any(|w| item.state.starts_with(w));
                // A qBittorrent error is usually a full disk, another version would not help then.
                let broken = item.state == "error" || item.state == "missingFiles";
                if self.store.progress(&job.hash, item.progress, waiting).await? && (s.automation || s.auto_missing) && !broken && self.store.has_release(&job.hash).await? && self.room(&s, Some((job.kind, job.id)), 0).await? {
                    match self.try_other(&job.hash).await {
                        Ok(next) => self.notify(&s, Note::Trouble, &format!("The download was stuck, {}: {}", job.title, next.map_or("no other version found".into(), |n| format!("trying {n}")))).await,
                        Err(e) => self.store.trouble("Downloads", &e).await,
                    }
                }
                continue;
            }
            if !s.import_files || item.state.starts_with("checking") || item.state == "moving" {
                continue;
            }
            // It would replace the file under their hands. The next minute asks again.
            if crate::watched::is_playing(&playing, job.kind, job.id, job.season, &job.episodes) {
                if self.store.due(&format!("held_{}", job.hash), 6 * 3600).await? {
                    self.store.say(Level::Info, "Downloads", format!("Saving waits until someone finishes watching: {}", job.title)).await;
                }
                continue;
            }
            let _doing = doing(format!("Saving to the library: {}", job.title));
            match self.import_one(&s, &client, &job, item).await {
                Ok(done) => {
                    total += done.count;
                    if done.count > 0 {
                        self.notify(&s, Note::Done, &format!("In the library: {}", job.title)).await;
                        self.tell_players(job.kind).await?;
                    }
                    // Deleted only after everything is stored, the files would be lost otherwise.
                    if done.unknown.is_empty() && !job.seed && let Err(e) = client.delete(&job.hash).await {
                        self.store.problem(&job.hash, Some(&format!("It is in the library, but the torrent could not be deleted: {e}"))).await?;
                        continue;
                    }
                    if done.unknown.is_empty() && job.seed {
                        self.store.keep_seeding(&job.hash).await?;
                    } else if done.unknown.is_empty() {
                        self.removed(job.kind, job.id, job.season, &job.name).await?;
                        self.store.drop_download(&job.hash).await?;
                    } else {
                        self.store.problem(&job.hash, Some(&format!("Unidentified files: {}", done.unknown.join(", ")))).await?;
                    }
                }
                Err(e) => {
                    self.store.problem(&job.hash, Some(&e.to_string())).await?;
                    self.notify(&s, Note::Trouble, &format!("The move failed, {}: {e}", job.title)).await;
                }
            }
        }
        Ok(total)
    }

    /// Forgets seeded torrents deleted right in the client, and optionally stops those that reached their goal.
    async fn forget_seeds(&self, s: &Settings) -> Result<()> {
        let seeds = self.store.seeding().await?;
        if seeds.is_empty() {
            return Ok(());
        }
        let client = self.qbit(s).await?;
        let live = client.list(&s.qbit_category).await?;
        for x in seeds {
            let item = live.iter().find(|i| i.hash.eq_ignore_ascii_case(&x.hash));
            if self.store.seed_absent(&x.hash, item.is_none()).await? && !client.exists(&x.hash).await? {
                self.store.drop_seeding(&x.hash).await?;
                continue;
            }
            if s.seed_auto_stop && let Some(item) = item {
                let (gr, gh) = seed_goal(s, &x);
                if seed_done(item, gr, gh) {
                    match client.delete(&x.hash).await {
                        Ok(()) => {
                            if let Some((kind, id)) = x.movie_id.map(|m| (Kind::Movie, m)).or(x.series_id.map(|i| (Kind::Series, i))) {
                                self.removed(kind, id, x.season, &x.name).await?;
                            }
                            self.store.drop_seeding(&x.hash).await?;
                            self.store.say(Level::Info, "Downloads", format!("Seeding goal reached, torrent deleted: {}", x.name)).await;
                        }
                        Err(e) => self.store.trouble("Downloads", &e).await,
                    }
                }
            }
        }
        Ok(())
    }

    /// Stops and deletes every seeded torrent whose goal has been reached. Returns how many were removed.
    pub async fn stop_done_seeding(&self) -> Result<usize> {
        let s = Settings::load(&self.store).await?;
        let seeds = self.store.seeding().await?;
        if seeds.is_empty() || s.qbit_url.is_empty() {
            return Ok(0);
        }
        let client = self.qbit(&s).await?;
        let live = client.list(&s.qbit_category).await?;
        let mut count = 0;
        for x in seeds {
            let Some(item) = live.iter().find(|i| i.hash.eq_ignore_ascii_case(&x.hash)) else { continue };
            let (gr, gh) = seed_goal(&s, &x);
            if !seed_done(item, gr, gh) {
                continue;
            }
            client.delete(&x.hash).await.context("The torrent could not be deleted")?;
            if let Some((kind, id)) = x.movie_id.map(|m| (Kind::Movie, m)).or(x.series_id.map(|i| (Kind::Series, i))) {
                self.removed(kind, id, x.season, &x.name).await?;
            }
            self.store.drop_seeding(&x.hash).await?;
            count += 1;
        }
        Ok(count)
    }

    /// Deleting a torrent belongs to the history, so that it is clear who removed it.
    async fn removed(&self, kind: Kind, id: i64, season: Option<i64>, name: &str) -> Result<()> {
        let t = Target { kind: Some(kind), id, season, ..Default::default() };
        self.store.log(&t, None, "torrentRemoved", name, "").await
    }

    /// Only a torrent that Ransackarr itself stored in the library. Others cannot be deleted from here.
    pub async fn stop_seeding(&self, hash: &str) -> Result<()> {
        let x = self.store.seeding().await?.into_iter().find(|x| x.hash == hash).context("Ransackarr is not seeding this torrent")?;
        let s = Settings::load(&self.store).await?;
        self.qbit(&s).await?.delete(hash).await.context("The torrent could not be deleted")?;
        if let Some((kind, id)) = x.movie_id.map(|m| (Kind::Movie, m)).or(x.series_id.map(|i| (Kind::Series, i))) {
            self.removed(kind, id, x.season, &x.name).await?;
        }
        self.store.drop_seeding(hash).await
    }

    async fn import_one(&self, s: &Settings, client: &Client, job: &Job, item: &Item) -> Result<Done> {
        // The client can call the same folder differently, uTorrent on Windows even with backslashes.
        let saved = item.save_path.replace('\\', "/");
        let (saved, root) = (saved.trim_end_matches('/'), s.torrent_path.replace('\\', "/"));
        let source_dir = match saved.strip_prefix(root.trim_end_matches('/')) {
            Some("") => self.dirs.downloads.clone(),
            Some(rest) if rest.starts_with('/') => inside(&self.dirs.downloads, &rest[1..])?,
            _ => bail!("The torrent client saves to {saved}, the folder {root} was expected"),
        };
        // Files the user turned off in the torrent are not fully downloaded.
        let all: Vec<Source> = client.files(&job.hash).await?.into_iter().filter(|f| f.progress >= 1.0 && f.priority != 0)
            .map(|f| Source { path: f.name, size: f.size }).collect();
        let (root, dir) = self.place(job.kind, &job.path).await?;
        let root = root.dir;
        let release = parser::parse(&job.name);

        let mut unknown = vec![];
        let assigned = self.store.assigned(&job.hash).await?;
        let picks: Vec<Picked> = if let Some(list) = &assigned {
            manage::chosen(&all, list)?
        } else if job.kind == Kind::Movie {
            vec![(pick_movie(&all)?, 0, vec![])]
        } else {
            let (known, rest) = pick_episodes(&all, job.season.unwrap_or(0), &job.episodes)?;
            unknown.extend(rest.into_iter().map(String::from));
            known
        };
        let mut count = 0;
        for (file, season, numbers) in picks {
            let have = self.store.have(job, season, &numbers).await?;
            if have.is_empty() || (job.kind == Kind::Series && have.len() != numbers.len()) {
                unknown.push(base(&file.path).into());
                continue;
            }
            let own = parser::parse(stem(base(&file.path)));
            let mut found = release.clone();
            found.resolution = found.resolution.or(own.resolution);
            found.source = found.source.or(own.source);
            if found.audio.is_empty() {
                found.audio = own.audio;
            }
            let src = inside(&source_dir, &file.path)?;
            let promised = found.resolution;
            let media = crate::probe::complete(&mut found, src.clone()).await;
            // A file picked by hand can be a shorter cut too.
            if assigned.is_none() && job.kind == Kind::Movie && let Some(m) = &media && m.seconds > 0 && let Some(minutes) = self.store.runtime(job.id).await? {
                ensure!(m.seconds * 2 >= minutes * 60, "The video is only {} min, the movie is {minutes} min", m.seconds / 60);
            }
            let new_quality = quality(&found);

            let sub = if job.kind == Kind::Movie { None } else { Some(self.store.season_folder(job.id, season).await?) };
            let end = ext(&file.path);
            // An episode assigned by hand gets a name it can be recognised by at the next disk check too.
            let clear = job.kind == Kind::Movie || crate::library::episode_of(&format!("{}/{}", sub.as_deref().unwrap_or_default(), base(&file.path))) == Some((season, numbers.clone()));
            let name = if s.rename || !clear {
                let mut f = names::Fields { title: job.title.clone(), year: job.year, season, episodes: numbers.clone(), quality: new_quality.clone(), languages: languages(&found), ..Default::default() }.with(media.as_ref(), &job.name);
                if let (Kind::Series, Some(n)) = (job.kind, numbers.first()) {
                    f.name = self.store.episode_title(job.id, season, *n).await?;
                }
                format!("{}.{end}", names::render(if job.kind == Kind::Movie { &s.movie_pattern } else { &s.episode_pattern }, &f))
            } else {
                base(&file.path).to_string()
            };
            ensure!(name.len() <= 240, "The file name is too long");
            let relative = sub.map_or(name.clone(), |d| format!("{d}/{name}"));
            let dest = inside(&dir, &relative)?;

            // What is already on the disk is replaced only by a requested or a better file.
            let present: Vec<&Have> = have.iter().filter(|h| h.file.as_ref().is_some_and(|f| *f != relative && dir.join(f).is_file())).collect();
            let asked = assigned.is_some() || job.kind == Kind::Movie || job.replace || numbers.iter().any(|n| job.episodes.contains(n));
            let new = profile::worth(profile::tier(found.resolution.map_or(0, i64::from), found.source));
            let better = present.iter().all(|h| new > profile::worth(profile::tier_of(h.quality.as_deref().unwrap_or(""))));
            if !present.is_empty() && !asked && !better {
                continue;
            }
            // The name promised more than the file contains. Such a file does not replace a better or an equal version.
            if let (Some(want), Some(real)) = (promised, found.resolution) && real < want {
                self.store.say(Level::Warn, "Library", format!("{}: the name says {want}p, the video is {real}p", job.name)).await;
                ensure!(present.is_empty() || better, "The name says {want}p, the video is only {real}p. The file you already have stayed in place");
            }
            let downloads = self.dirs.downloads.clone();
            let (a, b, c, d) = (src.clone(), downloads.clone(), dest.clone(), root.clone());
            let placed = tokio::task::spawn_blocking(move || place(&a, &b, &c, &d)).await??;
            let was = have.iter().all(|h| h.file.as_deref() == Some(relative.as_str()));
            self.store.set_file(job, season, &numbers, &relative, file.size, &new_quality, &languages(&found)).await?;
            if let Some(m) = &media {
                self.store.set_media(&job.path, &relative, Some(file.size), m).await?;
            }
            if placed != Placed::Already || !was {
                let t = Target { kind: Some(job.kind), id: job.id, season: (job.kind == Kind::Series).then_some(season), ..Default::default() };
                self.store.log(&t, numbers.first().copied(), "downloadFolderImported", &name, &new_quality).await?;
                count += 1;
            }
            for sub in all.iter().filter(|x| SUBTITLES.contains(&ext(&x.path).as_str())) {
                let Some(tail) = base(&sub.path).strip_prefix(stem(base(&file.path))).filter(|t| t.starts_with('.')) else { continue };
                let to = dest.with_file_name(format!("{}{tail}", stem(&name)));
                // Subtitles are an extra, the move is still fine without them.
                if let Err(e) = inside(&source_dir, &sub.path).and_then(|p| place(&p, &downloads, &to, &root)) {
                    self.store.trouble("Subtitles", &e).await;
                }
            }
            let mut old: Vec<&String> = present.iter().filter_map(|h| h.file.as_ref()).collect();
            old.dedup();
            for f in old {
                // A double episode can also be used by an episode that was not replaced.
                if !self.store.uses_file(job, f).await? {
                    trash(&root, &inside(&dir, f)?)?;
                }
            }
        }
        ensure!(count > 0 || unknown.is_empty(), "The files could not be assigned: {}", unknown.join(", "));
        Ok(Done { count, unknown })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(list: &[(&str, i64)]) -> Vec<Source> {
        list.iter().map(|(p, mb)| Source { path: p.to_string(), size: mb * 1_000_000 }).collect()
    }

    #[test]
    fn picking_the_movie_file() {
        let a = src(&[("F/film.mkv", 4000), ("F/Sample/film-sample.mkv", 40), ("F/info.nfo", 0), ("F/bonus.mkv", 300)]);
        assert_eq!(pick_movie(&a).unwrap().path, "F/film.mkv");
        assert!(pick_movie(&src(&[("a.mkv", 4000), ("b.mkv", 3900)])).is_err());
        assert!(pick_movie(&src(&[("a.exe", 4000)])).is_err());
        assert!(pick_movie(&src(&[("a.r00", 4000), ("a.rar", 1)])).unwrap_err().to_string().contains("archive"));
    }

    #[test]
    fn picking_the_episodes() {
        let a = src(&[("S/Futurama S09E01.mkv", 900), ("S/s09e02 - Nieco.avi", 900), ("S/Futurama.S09E03E04.mkv", 900), ("S/bonus.mkv", 900)]);
        let (known, unknown) = pick_episodes(&a, 9, &[]).unwrap();
        let got: Vec<_> = known.iter().map(|k| (k.1, k.2.clone())).collect();
        assert_eq!(got, [(9, vec![1]), (9, vec![2]), (9, vec![3, 4])]);
        assert_eq!(unknown, ["bonus.mkv"]);
        assert_eq!(pick_episodes(&src(&[("bez cisla.mkv", 900)]), 2, &[5]).unwrap().0[0].2, [5]);
    }

    #[test]
    fn paths() {
        let root = Path::new("/x");
        for bad in ["../a", "/etc/passwd", "a/../../b", "", "."] {
            assert!(inside(root, bad).is_err(), "{bad}");
        }
        assert_eq!(inside(root, "a/b.mkv").unwrap(), Path::new("/x/a/b.mkv"));
    }

    #[test]
    fn seeding_goals() {
        let mut s = Settings::default();
        let seed = |gr, gh| crate::store::Seeding { hash: "a".into(), name: "n".into(), movie_id: Some(1), series_id: None, title: None, season: None, goal_ratio: gr, goal_hours: gh };
        assert_eq!(seed_goal(&s, &seed(None, None)), (None, None));
        s.seed_ratio = 1.2;
        s.seed_hours = 48.0;
        assert_eq!(seed_goal(&s, &seed(None, None)), (Some(1.2), Some(48.0)));
        // A tracker's own goal overrides the global one completely, so hit-and-run rules are not cut short.
        assert_eq!(seed_goal(&s, &seed(None, Some(72.0))), (None, Some(72.0)));
        assert_eq!(seed_goal(&s, &seed(Some(2.0), None)), (Some(2.0), None));

        let mut item = Item { hash: "a".into(), name: "n".into(), progress: 1.0, state: "uploading".into(), eta: 0, dlspeed: 0, size: 100, ratio: 1.1, uploaded: 110, seeding_time: 10 * 3600, save_path: String::new() };
        assert!(!seed_done(&item, Some(1.2), Some(24.0)));
        item.ratio = 1.2;
        assert!(seed_done(&item, Some(1.2), Some(24.0)));
        item.ratio = 0.5;
        item.seeding_time = 24 * 3600;
        assert!(seed_done(&item, Some(1.2), Some(24.0)));
        item.state = "checkingUP".into();
        assert!(!seed_done(&item, Some(1.2), Some(24.0)));
        item.state = "uploading".into();
        item.progress = 0.99;
        assert!(!seed_done(&item, Some(1.2), Some(24.0)));
    }

    #[test]
    fn storing_on_disk() {
        let t = std::env::temp_dir().join(format!("ransackarr-files-{}", std::process::id()));
        let (d, m) = (t.join("d"), t.join("m"));
        fs::create_dir_all(&d).unwrap();
        fs::create_dir_all(&m).unwrap();
        fs::write(d.join("a.mkv"), "video").unwrap();
        fs::write(t.join("tajne"), "video").unwrap();
        std::os::unix::fs::symlink(t.join("tajne"), d.join("odkaz.mkv")).unwrap();
        std::os::unix::fs::symlink(&t, m.join("von")).unwrap();
        let dest = m.join("Film/a.mkv");
        assert_eq!(place(&d.join("a.mkv"), &d, &dest, &m).unwrap(), Placed::Linked);
        assert_eq!(place(&d.join("a.mkv"), &d, &dest, &m).unwrap(), Placed::Already);
        fs::write(d.join("b.mkv"), "ine video").unwrap();
        assert!(place(&d.join("b.mkv"), &d, &dest, &m).is_err());
        assert_eq!(fs::read_to_string(&dest).unwrap(), "video");
        assert!(place(&d.join("odkaz.mkv"), &d, &m.join("x.mkv"), &m).is_err());
        assert!(place(&d.join("a.mkv"), &d, &m.join("von/x.mkv"), &m).is_err());
        assert!(place(&d.join("a.mkv"), &d, &t.join("nie/x.mkv"), &t.join("nie")).is_err());
        trash(&m, &dest).unwrap();
        assert!(!dest.exists() && d.join("a.mkv").exists());
        fs::remove_dir_all(t).unwrap();
    }
}
