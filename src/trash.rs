//! The trash: overview, putting back, deleting and automatic emptying.

use crate::{
    files::{self, Source, TRASH, base, inside, is_video},
    library::{episode_of, prune},
    parser, probe,
    roots::Root,
    settings::Settings,
    store::KnownFile,
    tmdb::Kind,
    web::App,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const DAY: i64 = 86400;

#[derive(Debug, Serialize)]
pub struct Item {
    pub kind: Kind,
    /// The time of the move in milliseconds, also the name of the folder in the trash.
    pub id: String,
    pub files: Vec<String>,
    pub size: i64,
    /// When it is deleted by itself, in seconds.
    pub until: Option<i64>,
}

fn all(dir: &Path, prefix: &str, out: &mut Vec<Source>) -> std::io::Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        let path = format!("{prefix}{}", e.file_name().to_string_lossy());
        if e.file_type()?.is_dir() {
            all(&e.path(), &format!("{path}/"), out)?;
        } else {
            out.push(Source { path, size: e.metadata()?.len() as i64 });
        }
    }
    Ok(())
}

impl App {
    /// Every root folder has its own trash, a move between disks would take long.
    async fn bin_item(&self, kind: Kind, id: &str) -> Result<(Root, PathBuf)> {
        ensure!(!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()), "Invalid trash item");
        self.roots(kind).await?.into_iter().map(|r| { let d = r.dir.join(TRASH).join(id); (r, d) })
            .find(|x| x.1.symlink_metadata().is_ok_and(|m| m.is_dir())).context("It is no longer in the trash")
    }

    pub async fn trash_list(&self) -> Result<Vec<Item>> {
        let days = Settings::load(&self.store).await?.trash_days;
        let mut out = vec![];
        let mut places = vec![];
        for kind in [Kind::Movie, Kind::Series] {
            places.extend(self.roots(kind).await?.into_iter().map(|r| (kind, r.dir.join(TRASH))));
        }
        for (kind, bin) in places {
            // Until something is replaced, there is no trash.
            let Ok(list) = fs::read_dir(bin) else { continue };
            for e in list {
                let id = e?.file_name().to_string_lossy().into_owned();
                let Ok((_, dir)) = self.bin_item(kind, &id).await else { continue };
                let mut found = vec![];
                all(&dir, "", &mut found)?;
                let moved = id.parse::<i64>().unwrap_or(i64::MAX) / 1000;
                out.push(Item { kind, id, size: found.iter().map(|f| f.size).sum(), files: found.into_iter().map(|f| f.path).collect(), until: (days > 0).then(|| moved.saturating_add(days * DAY)) });
            }
        }
        out.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(out)
    }

    pub async fn trash_delete(&self, kind: Kind, id: &str) -> Result<()> {
        let _busy = files::free().await?;
        fs::remove_dir_all(self.bin_item(kind, id).await?.1).context("It could not be deleted from the trash")
    }

    pub async fn trash_empty(&self) -> Result<()> {
        for x in self.trash_list().await? {
            self.trash_delete(x.kind, &x.id).await?;
        }
        Ok(())
    }

    /// Deletes what has been in the trash longer than the setting allows.
    pub async fn trash_expire(&self) -> Result<usize> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;
        let mut count = 0;
        for x in self.trash_list().await?.into_iter().filter(|x| x.until.is_some_and(|u| u <= now)) {
            self.trash_delete(x.kind, &x.id).await?;
            count += 1;
        }
        Ok(count)
    }

    /// Puts files back in their original place. A movie that already has another file gets them as another version,
    /// for an episode the files swap places.
    pub async fn trash_restore(&self, kind: Kind, id: &str) -> Result<()> {
        let _busy = files::free().await?;
        let (place, dir) = self.bin_item(kind, id).await?;
        let root = &place.dir;
        let mut found = vec![];
        all(&dir, "", &mut found)?;
        let moves: Vec<_> = found.iter().map(|f| Ok((inside(&dir, &f.path)?, inside(root, &f.path)?))).collect::<Result<_>>()?;
        for (_, to) in &moves {
            ensure!(to.symlink_metadata().is_err(), "The file {} already exists in the original place", base(&to.to_string_lossy()));
        }
        for (from, to) in &moves {
            fs::create_dir_all(to.parent().context("invalid path")?).context("The folder could not be created")?;
            fs::rename(from, to).context("The file could not be restored")?;
        }
        prune(&dir);
        let known = self.store.known_files(kind).await?;
        for f in found.iter().filter(|f| is_video(&f.path)) {
            let Some((folder, file)) = f.path.split_once('/') else { continue };
            let rows: Vec<&KnownFile> = known.iter().filter(|k| place.holds(&k.job.path) && k.job.path.trim_end_matches('/').rsplit('/').next() == Some(folder)).collect();
            let Some(first) = rows.first() else { continue };
            let title = root.join(folder);
            let mut r = parser::parse(files::stem(base(file)));
            probe::complete(&mut r, title.join(file)).await;
            let (q, l) = (files::quality(&r), files::languages(&r));
            if kind == Kind::Movie {
                if first.file.as_ref().is_some_and(|m| title.join(m).is_file()) {
                    self.store.add_version(first.job.id, file, f.size, &q, &l).await?;
                } else {
                    self.store.set_file(&first.job, 0, &[], file, f.size, &q, &l).await?;
                }
                self.note(&first.job, 0, None, "fileRestored", base(file)).await?;
            } else if let Some((season, numbers)) = episode_of(file) {
                let mine: Vec<_> = rows.iter().filter(|k| k.season == season && numbers.contains(&k.number)).collect();
                if mine.is_empty() {
                    continue;
                }
                self.store.set_file(&first.job, season, &numbers, file, f.size, &q, &l).await?;
                self.note(&first.job, season, numbers.first().copied(), "fileRestored", base(file)).await?;
                self.drop_unused(root, &title, &first.job, mine.iter().filter_map(|k| k.file.clone())).await?;
            }
        }
        self.tell_players(kind).await
    }
}
