//! Deleting titles and files. Files go to the trash, from where they can be put back.

use crate::{
    events::Level,
    files::{self, inside},
    library::prune,
    settings::Settings,
    store::KnownFile,
    tmdb::Kind,
    web::App,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{collections::HashSet, fs};

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    /// The title and the files.
    All,
    /// Only the files, the title stays unmonitored.
    Files,
    /// Only the title, the files stay on the disk.
    Title,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Removal {
    pub what: What,
    /// Only with `files`.
    pub season: Option<i64>,
    pub episode: Option<i64>,
    #[serde(default)]
    pub seeding: bool,
    #[serde(default)]
    pub exclude: bool,
}

impl App {
    /// Returns the number of files moved to the trash.
    pub async fn remove_title(&self, kind: Kind, id: i64, how: &Removal) -> Result<usize> {
        let _busy = files::free().await?;
        let known = self.store.known_files(kind).await?;
        let rows: Vec<&KnownFile> = known.iter().filter(|k| k.job.id == id).collect();
        let job = rows.first().context("This title is no longer in the library")?.job.clone();
        let whole = how.season.is_none();
        ensure!(whole || (kind == Kind::Series && how.what == What::Files), "A season can only be deleted with its files");
        if how.what != What::Title {
            self.not_playing(kind, id, how.season, how.episode).await?;
        }
        let s = Settings::load(&self.store).await?;

        // Torrents first: if qBittorrent does not answer, nothing has changed on the disk yet.
        let mine = |season: Option<i64>| whole || season == how.season;
        let mut torrents: Vec<(String, bool)> = vec![];
        if how.episode.is_none() {
            for d in self.store.all_jobs().await?.into_iter().filter(|d| d.kind == kind && d.id == id && mine(d.season)) {
                torrents.push((d.hash, false));
            }
            if how.seeding {
                for x in self.store.seeding().await? {
                    if (if kind == Kind::Movie { x.movie_id } else { x.series_id }) == Some(id) && mine(x.season) {
                        torrents.push((x.hash, true));
                    }
                }
            }
        }
        if !torrents.is_empty() && !s.qbit_url.is_empty() {
            let client = self.qbit(&s).await?;
            for (hash, seeding) in &torrents {
                client.delete(hash).await.context("The torrent could not be deleted, nothing else was changed")?;
                if *seeding { self.store.drop_seeding(hash).await? } else { self.store.drop_download(hash).await? }
            }
        }

        let mut count = 0;
        if how.what != What::Title {
            let (root, dir) = self.place(kind, &job.path).await?;
            ensure!(dir.starts_with(&root.dir) && dir != root.dir, "Invalid title folder");
            if dir.symlink_metadata().is_ok() {
                ensure!(dir.canonicalize()?.starts_with(root.dir.canonicalize()?), "The title folder is outside the library");
                let own = dir.to_string_lossy().into_owned();
                let shared = known.iter().any(|k| k.job.id != id && (k.job.path.trim_end_matches('/') == job.path.trim_end_matches('/') || k.job.path.starts_with(&format!("{}/", job.path.trim_end_matches('/')))));
                let stamp = files::stamp()?;
                if how.what == What::All && !shared {
                    count = rows.iter().filter_map(|k| k.file.as_ref()).collect::<HashSet<_>>().len();
                    let to = root.dir.join(files::TRASH).join(stamp.to_string()).join(dir.strip_prefix(&root.dir)?);
                    fs::create_dir_all(to.parent().context("invalid trash")?).context("The trash could not be created")?;
                    fs::rename(&dir, &to).with_context(|| format!("Folder {own} could not be moved to the trash"))?;
                } else {
                    let picked: HashSet<&String> = rows.iter().filter(|k| (whole || Some(k.season) == how.season) && how.episode.is_none_or(|e| e == k.number)).filter_map(|k| k.file.as_ref()).collect();
                    let versions = if kind == Kind::Movie { self.store.versions(id).await? } else { vec![] };
                    for f in picked.into_iter().chain(versions.iter().map(|v| &v.file)) {
                        let path = inside(&dir, f)?;
                        if path.is_file() {
                            files::trash_at(&root.dir, &path, stamp)?;
                            count += 1;
                        }
                        self.store.forget_file(kind, id, f).await?;
                    }
                    prune(&dir);
                }
            } else if how.what == What::Files {
                // The whole folder is missing. It may be an unmounted disk, the records do not change.
                ensure!(false, "The title folder is not on the disk");
            }
        }
        let season = how.season.map(|n| format!(", season {n}")).unwrap_or_default();
        let part = how.episode.map(|n| format!(", episode {n}")).unwrap_or_default();
        if how.what == What::Files {
            self.note(&job, how.season.unwrap_or(0), how.episode, if kind == Kind::Movie { "movieFileDeleted" } else { "episodeFileDeleted" }, "Deleted in Ransackarr").await?;
            self.store.unwatch(kind, id, how.season, how.episode).await?;
        } else {
            if let Some(tmdb) = rows[0].tmdb_id.filter(|_| how.exclude) {
                self.store.exclude(kind, tmdb, &job.title).await?;
            }
            self.store.erase_title(kind, id, &job.path).await?;
        }
        let text = match how.what { What::All if count == 0 => "title", What::All => "title and files", What::Files => "files", What::Title => "title, the files stayed on the disk" };
        self.store.say(Level::Info, "Library", format!("{}{season}{part}: deleted {text}{}", job.title, if count > 0 { format!(" (to trash: {count})") } else { String::new() })).await;
        if count > 0 {
            self.tell_players(kind).await?;
        }
        Ok(count)
    }
}
