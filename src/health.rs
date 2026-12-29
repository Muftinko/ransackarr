//! Status overview: disks, qBittorrent, trackers and the other connections. Also the check for a new version.

use crate::{backup, events::Level, settings::{Note, Settings}, tmdb::Kind, tracker::time, web::App};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, future::Future, sync::Mutex, time::Duration};

pub(crate) const EVERY: i64 = 10 * 60;
const GB: u64 = 1_000_000_000;
/// Broken items from the last check.
pub type Bad = Mutex<BTreeMap<String, String>>;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Ok,
    Warn,
    Bad,
    /// Not set up or turned off.
    Off,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub key: String,
    pub name: String,
    pub state: State,
    pub text: String,
    /// The page where it can be fixed.
    pub page: &'static str,
}

fn item(key: &str, name: impl Into<String>, state: State, text: impl Into<String>, page: &'static str) -> Item {
    Item { key: key.into(), name: name.into(), state, text: text.into(), page }
}

/// An unavailable service must not hold up the whole overview.
async fn within<T>(f: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(Duration::from_secs(12), f).await.context("No answer")?
}

/// `min` is the limit from the settings in GB, below it automation does not download.
fn space(free: u64, min: f64) -> (State, String) {
    let text = if free >= 1000 * GB { format!("{:.1} TB free", free as f64 / 1e12) } else { format!("{} GB free", free / GB) };
    let limit = (min * 1e9) as u64;
    if free < limit {
        return (State::Bad, format!("{text}, automation waits until space is freed"));
    }
    (if free < 5 * GB { State::Bad } else if free < (50 * GB).max(limit.saturating_mul(2)) { State::Warn } else { State::Ok }, text)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Latest {
    pub version: String,
    pub url: String,
}

fn numbers(v: &str) -> Option<[u64; 3]> {
    let mut p = v.trim().trim_start_matches('v').split('.').map(|x| x.parse().ok());
    let out = [p.next()??, p.next()??, p.next()??];
    p.next().is_none().then_some(out)
}

pub fn newer(a: &str, than: &str) -> bool {
    numbers(a).zip(numbers(than)).is_some_and(|(a, b)| a > b)
}

/// The address of the repository on GitHub or Gitea and the address of its list of tags.
pub fn tags_url(repo: &str) -> Result<String> {
    let u = reqwest::Url::parse(repo.trim_end_matches('/')).ok().filter(|u| ["http", "https"].contains(&u.scheme()) && u.username().is_empty()).context("The repository address must start with http:// or https://")?;
    let parts: Vec<&str> = u.path().trim_matches('/').trim_end_matches(".git").split('/').collect();
    ensure!(parts.len() == 2 && parts.iter().all(|p| !p.is_empty()), "The repository address should look like https://git.example.com/name/project");
    Ok(if u.host_str() == Some("github.com") {
        format!("https://api.github.com/repos/{}/{}/tags", parts[0], parts[1])
    } else {
        format!("{}/api/v1/repos/{}/{}/tags", u.origin().ascii_serialization(), parts[0], parts[1])
    })
}

impl App {
    pub fn failing(&self) -> usize {
        self.bad.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Finds the latest version by the tags in the repository.
    pub async fn check_version(&self) -> Result<Option<Latest>> {
        let s = Settings::load(&self.store).await?;
        if s.update_url.is_empty() {
            return Ok(None);
        }
        // A redirect could carry the token elsewhere.
        let http = reqwest::Client::builder().timeout(Duration::from_secs(12)).user_agent(crate::AGENT).redirect(reqwest::redirect::Policy::none()).build()?;
        let mut req = http.get(tags_url(&s.update_url)?).query(&[("limit", "50")]);
        if !s.update_token.is_empty() {
            req = req.header("Authorization", format!("token {}", s.update_token));
        }
        let res = req.send().await.map_err(|e| e.without_url()).context("The repository does not answer")?;
        match res.status().as_u16() {
            200 => {}
            401 | 403 | 404 => bail!("The repository was not found, or it is private and needs a token"),
            n => bail!("The repository returned status {n}"),
        }
        let tags: Vec<serde_json::Value> = res.json().await.map_err(|e| e.without_url())?;
        let best = tags.iter().filter_map(|t| t["name"].as_str()).filter(|n| numbers(n).is_some()).max_by_key(|n| numbers(n));
        let Some(version) = best.map(|b| b.trim_start_matches('v').to_string()) else { bail!("The repository has no released version") };
        let found = Latest { version, url: s.update_url.clone() };
        let old: Option<Latest> = self.store.json("latest").await?;
        self.store.set_json("latest", &found).await?;
        if newer(&found.version, env!("CARGO_PKG_VERSION")) && old.is_none_or(|o| o.version != found.version) {
            self.notify(&s, Note::Version, &format!("A new version of Ransackarr is out: {}", found.version)).await;
        }
        Ok(Some(found))
    }

    /// A newer version than the one running.
    pub async fn update_ready(&self) -> Result<Option<Latest>> {
        let s = Settings::load(&self.store).await?;
        Ok(self.store.json::<Latest>("latest").await?.filter(|l| l.url == s.update_url && newer(&l.version, env!("CARGO_PKG_VERSION"))))
    }

    /// Everything in one place. Changes for the worse and back are written to the events.
    pub async fn health(&self) -> Result<Vec<Item>> {
        let s = Settings::load(&self.store).await?;
        let mut out = vec![];

        for kind in [Kind::Movie, Kind::Series] {
            for r in self.roots(kind).await? {
                // The path distinguishes only additional folders, there is a single main one.
                let what = if kind == Kind::Movie { "Movies" } else { "Series" };
                let name = if r.main { what.into() } else { format!("{what} {}", r.path) };
                let write = rustix::fs::access(&r.dir, rustix::fs::Access::WRITE_OK).is_ok();
                let (state, text) = match rustix::fs::statvfs(&r.dir) {
                    Err(_) => (State::Bad, "The folder is not available".into()),
                    Ok(_) if !write => (State::Bad, "Ransackarr cannot write here".into()),
                    Ok(v) => space(v.f_bavail * v.f_frsize, s.min_free_gb),
                };
                out.push(item(&format!("disk {}", r.path), name, state, text, "settings-library"));
            }
        }
        let (state, text) = rustix::fs::statvfs(&self.dirs.downloads).map_or((State::Bad, "The folder is not available".into()), |v| space(v.f_bavail * v.f_frsize, s.min_free_gb));
        out.push(item("downloads", "Downloaded files", state, text, "settings-downloading"));

        let client = crate::torrent::name(&s.torrent_client);
        let qbit = async {
            if s.qbit_url.is_empty() {
                return item("qbit", client, State::Off, "Not set up", "settings-downloading");
            }
            match within(async { self.qbit(&s).await?.version().await }).await {
                Ok(v) => item("qbit", client, State::Ok, format!("Version {}", v.trim_start_matches('v')), "downloads"),
                Err(e) => item("qbit", client, State::Bad, e.to_string(), "settings-downloading"),
            }
        };
        let plex = async {
            if s.plex_url.is_empty() {
                return item("plex", "Plex", State::Off, "Not connected", "settings-players");
            }
            match within(self.plex_refresh(&s, None)).await {
                Ok(n) => item("plex", "Plex", State::Ok, format!("Connected, libraries: {n}"), "settings-players"),
                Err(e) => item("plex", "Plex", State::Bad, e.to_string(), "settings-players"),
            }
        };
        let tmdb = async {
            let Some(t) = self.tmdb.get() else { return item("tmdb", "TMDB", State::Bad, "The token is missing, titles cannot be added", "settings-about") };
            match within(t.ping()).await {
                Ok(()) => item("tmdb", "TMDB", State::Ok, "Answers", "settings-about"),
                Err(e) if e.is::<reqwest::Error>() => item("tmdb", "TMDB", State::Bad, "No answer", "settings-about"),
                Err(e) => item("tmdb", "TMDB", State::Bad, e.to_string(), "settings-about"),
            }
        };
        let prowlarr = async {
            let p = self.prowlarr(&s).ok().flatten().filter(|_| s.use_prowlarr)?;
            Some(match within(p.indexers()).await {
                Ok(_) => item("prowlarr", "Prowlarr", State::Ok, "Answers", "indexers"),
                Err(_) => item("prowlarr", "Prowlarr", State::Bad, "No answer", "settings-sources"),
            })
        };
        let jellyfin = async {
            if s.jellyfin_url.is_empty() {
                return None;
            }
            Some(match within(self.jellyfin_check(&s)).await {
                Ok(n) => item("jellyfin", "Jellyfin", State::Ok, format!("Connected, libraries: {n}"), "settings-players"),
                Err(e) => item("jellyfin", "Jellyfin", State::Bad, e.to_string(), "settings-players"),
            })
        };
        let (a, b, c, d, e) = tokio::join!(qbit, plex, tmdb, jellyfin, prowlarr);
        out.extend([a, b, c]);
        out.extend(d);
        out.extend(e);

        if s.sync_on {
            let last = self.store.json::<crate::sync::Report>("sync_report").await?;
            out.push(match last {
                _ if self.sync_link(&s).await? == crate::sync::Link::Lost => item("trakt", "Plex and Trakt", State::Warn, "Trakt revoked the access, sign in again", "settings-players"),
                Some(crate::sync::Report { problem: Some(p), .. }) => item("trakt", "Plex and Trakt", State::Bad, p, "settings-players"),
                Some(_) => item("trakt", "Plex and Trakt", State::Ok, "In sync", "settings-players"),
                None => item("trakt", "Plex and Trakt", State::Ok, "Waiting for the first run", "settings-players"),
            });
        }

        let trackers = self.store.trackers().await?;
        if trackers.is_empty() && !out.iter().any(|i| i.key == "prowlarr") {
            out.push(item("trackers", "Trackers", State::Warn, "None added, there is nowhere to search", "indexers"));
        }
        for t in trackers {
            let (state, text) = match (t.enabled, t.problem) {
                (false, _) => (State::Off, "Off".into()),
                (true, Some(p)) => (State::Bad, p),
                (true, None) => (State::Ok, "No error".into()),
            };
            out.push(item(&format!("tracker {}", t.id), format!("Tracker {}", t.name), state, text, "indexers"));
        }

        let stuck: i64 = sqlx::query_scalar("SELECT count(*) FROM download WHERE problem IS NOT NULL").fetch_one(&self.store.db).await?;
        out.push(if stuck > 0 { item("queue", "Downloads", State::Warn, format!("Waiting for you: {stuck}"), "downloads") } else { item("queue", "Downloads", State::Ok, "None needs your attention", "downloads") });

        let size: i64 = sqlx::query_scalar("SELECT page_count * page_size FROM pragma_page_count, pragma_page_size").fetch_one(&self.store.db).await?;
        let last = match backup::dir(&self.store.db).await { Ok(d) => backup::list(&d).into_iter().next(), Err(_) => None };
        let age = last.as_ref().and_then(|b| time::guess(&b.date, time::now())).map(|t| (time::now() - t) / 86400);
        let (state, text) = match (s.backup_days, age) {
            (0, None) => (State::Warn, "Automatic backup is off and there is no backup".into()),
            (0, Some(d)) => (State::Warn, format!("Automatic backup is off, the last one was {d} days ago")),
            (_, None) => (State::Warn, "The first backup is yet to be made".into()),
            (n, Some(d)) if d > n + 1 => (State::Bad, format!("The last backup is {d} days old")),
            (_, Some(d)) => (State::Ok, if d == 0 { "Last backup today".into() } else { format!("Last backup {d} days ago") }),
        };
        let check = self.store.json::<backup::Check>("backup_check").await?.filter(|c| last.as_ref().is_some_and(|l| l.name == c.name));
        let (state, text) = match check {
            Some(backup::Check { problem: Some(p), .. }) => (State::Bad, format!("The last backup cannot be restored: {p}")),
            Some(_) => (state, format!("{text}, verified")),
            None => (state, text),
        };
        out.push(item("backup", "Database backup", state, format!("{text}, the database is {} MB", (size as f64 / 1e6).ceil()), "settings-backups"));

        if !s.backup_copy.is_empty() {
            let there = std::path::Path::new(&s.backup_copy);
            let (state, text) = if !there.is_dir() {
                (State::Bad, "The folder is not available")
            } else if last.is_some_and(|l| !backup::list(there).iter().any(|b| b.name == l.name && b.size == l.size)) {
                (State::Warn, "It does not have the last backup yet")
            } else {
                (State::Ok, "It has the last backup too")
            };
            out.push(item("backupcopy", "Second backup copy", state, text, "settings-backups"));
        }

        out.push(match self.update_ready().await? {
            Some(l) => item("version", "Ransackarr version", State::Warn, format!("{} is out, {} is running", l.version, env!("CARGO_PKG_VERSION")), "settings-about"),
            None if s.update_url.is_empty() => item("version", "Ransackarr version", State::Off, format!("Running {}, new versions are not checked", env!("CARGO_PKG_VERSION")), "settings-about"),
            None => item("version", "Ransackarr version", State::Ok, format!("Running {}, there is no newer one", env!("CARGO_PKG_VERSION")), "settings-about"),
        });

        let bad: BTreeMap<String, String> = out.iter().filter(|i| i.state == State::Bad).map(|i| (i.key.clone(), i.name.clone())).collect();
        let old = std::mem::replace(&mut *self.bad.lock().unwrap_or_else(|e| e.into_inner()), bad.clone());
        for i in out.iter().filter(|i| i.state == State::Bad && !old.contains_key(&i.key)) {
            let text = format!("{}: {}", i.name, i.text);
            self.store.say(Level::Error, "Status", &text).await;
            // A full disk and a bad backup are serious and go to Discord too. Services tend to be unavailable only for a while.
            if i.key == "downloads" || i.key.starts_with("disk ") {
                self.tell(&s, Note::Space, &text).await;
            } else if i.key.starts_with("backup") {
                self.tell(&s, Note::Trouble, &text).await;
            }
        }
        for name in old.iter().filter(|(k, _)| !bad.contains_key(*k)).map(|(_, n)| n) {
            self.store.say(Level::Info, "Status", format!("{name}: fine again")).await;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison() {
        assert!(newer("0.10.0", "0.9.9") && newer("v1.0.0", "0.9.9") && !newer("0.8.0", "0.8.0") && !newer("0.7.9", "0.8.0") && !newer("1.0.0-beta", "0.8.0") && !newer("zle", "0.1.0"));
        assert_eq!(tags_url("https://github.com/a/b.git").unwrap(), "https://api.github.com/repos/a/b/tags");
        assert_eq!(tags_url("http://10.0.0.10:3000/a/b/").unwrap(), "http://10.0.0.10:3000/api/v1/repos/a/b/tags");
        for bad in ["ftp://x/a/b", "https://x/a", "https://meno:heslo@x/a/b", "nic"] {
            assert!(tags_url(bad).is_err(), "{bad}");
        }
        assert_eq!((space(3 * GB, 0.0).0, space(20 * GB, 0.0).0, space(2500 * GB, 50.0)), (State::Bad, State::Warn, (State::Ok, "2.5 TB free".into())));
        assert_eq!((space(99 * GB, 100.0), space(150 * GB, 100.0).0), ((State::Bad, "99 GB free, automation waits until space is freed".into()), State::Warn));
    }
}
