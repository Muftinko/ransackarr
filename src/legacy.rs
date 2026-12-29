//! Names that used to be Slovak in versions before the public release. Everything is renamed once at startup.

use crate::{files::TRASH, settings::Settings, tmdb::Kind, web::App};
use std::{fs, path::Path};

const REASONS: [(&str, &str); 4] = [("-denna.zip", "-daily.zip"), ("-rucna.zip", "-manual.zip"), ("-aktualizacia.zip", "-update.zip"), ("-obnova.zip", "-restore.zip")];

/// Renames only when nothing would be overwritten. A failure is not worth stopping the server.
fn rename(from: &Path, to: &Path) {
    if from.symlink_metadata().is_ok() && to.symlink_metadata().is_err() && let Err(e) = fs::rename(from, to) {
        eprintln!("rename {}: {e}", from.display());
    }
}

fn backups(dir: &Path) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some((old, new)) = REASONS.iter().find(|r| name.starts_with("ransackarr-") && name.ends_with(r.0)) {
            rename(&e.path(), &dir.join(name.replace(old, new)));
        }
    }
}

/// The folder next to the database. Runs before the database is opened, because opening may create a backup.
pub fn data(db: &Path) {
    let Some(dir) = db.parent() else { return };
    let new = dir.join(crate::backup::DIR);
    rename(&dir.join("zalohy"), &new);
    backups(&new);
    rename(&dir.join("trackery.zip"), &dir.join("trackers.zip"));
}

impl App {
    /// The trash in every library folder and the second copy of the backups.
    pub async fn rename_old(&self) {
        for kind in [Kind::Movie, Kind::Series] {
            for r in self.roots(kind).await.unwrap_or_default() {
                rename(&r.dir.join(".ransackarr-kos"), &r.dir.join(TRASH));
            }
        }
        if let Ok(s) = Settings::load(&self.store).await && !s.backup_copy.is_empty() {
            backups(Path::new(&s.backup_copy));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_names_are_renamed_once() {
        let dir = std::env::temp_dir().join(format!("ransackarr-legacy-{}", std::process::id()));
        fs::create_dir_all(dir.join("zalohy")).unwrap();
        fs::write(dir.join("zalohy/ransackarr-20261228T175100Z-0.8.0-aktualizacia.zip"), "a").unwrap();
        fs::write(dir.join("zalohy/other-denna.zip"), "b").unwrap();
        for _ in 0..2 {
            data(&dir.join("ransackarr.db"));
            assert_eq!(fs::read(dir.join("backups/ransackarr-20261228T175100Z-0.8.0-update.zip")).unwrap(), b"a");
            assert!(dir.join("backups/other-denna.zip").exists() && !dir.join("zalohy").exists());
        }
        // Nothing that already exists is overwritten.
        fs::create_dir_all(dir.join("zalohy")).unwrap();
        data(&dir.join("ransackarr.db"));
        assert!(dir.join("zalohy").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
