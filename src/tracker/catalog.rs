//! The list of trackers and the prepared connections. The definitions are downloaded from the same package Prowlarr uses,
//! they are not part of Ransackarr.

use super::{Net, Options, client::{Captcha, Tracker, fields, secret}, filters::html_decode, list, load, pairs, text};
use crate::{settings::Settings, store::{Store, TrackerRow}};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

pub const PACKAGE: &str = "https://indexers.prowlarr.com/master/11/package.zip";
/// Our own definition for Jackett and similar sources, it is not in the downloaded list.
const TORZNAB: &str = include_str!("torznab.yml");
const MAX_PACKAGE: usize = 30 << 20;
const MAX_FILE: u64 = 2 << 20;

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub language: String,
    pub privacy: String,
    pub description: String,
    pub movies: bool,
    pub series: bool,
    #[serde(skip)]
    source: String,
}

type Waiting = (Instant, Arc<Tracker>, TrackerRow);

pub struct Pool {
    file: PathBuf,
    url: String,
    http: reqwest::Client,
    entries: Mutex<Option<Arc<Vec<Entry>>>>,
    open: Mutex<HashMap<i64, Arc<Tracker>>>,
    /// Sign-ins that wait for an image to be typed out.
    waiting: Mutex<HashMap<u64, Waiting>>,
}

/// The result of saving or testing.
#[derive(Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Tried {
    Done { id: i64, found: Option<usize> },
    Captcha { captcha: String, token: u64 },
}

fn unpack(zip: &[u8]) -> Result<Vec<Entry>> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip)).context("The tracker list is not a valid archive")?;
    let mut out = vec![];
    ensure!(zip.len() < 5000, "The tracker list is too large");
    for i in 0..zip.len() {
        let f = zip.by_index(i)?;
        if !f.name().is_ok_and(|n| n.ends_with(".yml")) {
            continue;
        }
        let mut source = String::new();
        if f.take(MAX_FILE).read_to_string(&mut source).is_err() {
            continue;
        }
        // One bad definition must not hide the others.
        let Ok(d) = load(&source) else { continue };
        let s = |k: &str| d[k].as_str().unwrap_or_default().to_string();
        let cats = super::parse::categories(&d);
        let has = |root: &str| cats.iter().any(|c| c.1.split('/').next() == Some(root));
        out.push(Entry { id: s("id"), name: s("name"), language: s("language"), privacy: s("type"), description: s("description"), movies: has("Movies"), series: has("TV"), source });
    }
    ensure!(!out.is_empty(), "The tracker list is empty");
    out.sort_by_key(|e| e.name.to_lowercase());
    Ok(out)
}

fn plain(html: &str) -> String {
    let doc = dom_query::Document::fragment(html.replace("<br", " <br").replace("<li", " <li"));
    html_decode(&doc.text()).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn hosts(def: &Value) -> Vec<String> {
    list(&def["links"]).iter().chain(list(&def["legacylinks"])).filter_map(|l| host(l.as_str()?)).collect()
}

fn host(url: &str) -> Option<String> {
    reqwest::Url::parse(url.trim()).ok()?.host_str().map(String::from)
}

/// What has to be filled in for a tracker. `row` adds the stored values, secret ones only as yes/no.
pub fn form(def: &Value, row: Option<&TrackerRow>) -> Value {
    let saved: Value = row.and_then(|r| serde_json::from_str(&r.settings).ok()).unwrap_or(Value::Null);
    let mut notes = vec![];
    let mut out = vec![];
    for f in fields(def) {
        let (name, kind) = (f["name"].as_str().unwrap_or_default(), f["type"].as_str().unwrap_or_default());
        match kind {
            "info_cookie" => notes.push("Copy the cookie from your browser: sign in to the tracker, open the developer tools, the Network tab, reload the page and copy the whole Cookie header from the first request.".to_string()),
            "info_flaresolverr" => notes.push("Cloudflare may protect this tracker. If the test fails, enter a FlareSolverr address in settings.".into()),
            _ if kind.starts_with("info_") => {}
            "info" => notes.push(plain(&text(&f["default"]).unwrap_or_default())),
            _ => {
                let value = saved.get(name).filter(|v| !v.is_null()).unwrap_or(&f["default"]);
                let hidden = secret(&f);
                let options: Vec<Value> = pairs(&f["options"]).map(|(k, v)| json!([k, text(v)])).collect();
                let kind = if hidden { "password" } else { kind };
                out.push(json!({"name": name, "type": kind, "label": plain(&text(&f["label"]).unwrap_or(name.into())), "options": options, "value": if hidden { json!(text(value).is_some_and(|v| !v.is_empty())) } else if kind == "checkbox" { json!(*value == true || *value == "true") } else { json!(text(value).unwrap_or_default()) }}));
            }
        }
    }
    notes.retain(|n| !n.is_empty());
    let cats: Vec<Value> = super::parse::categories(def).iter().filter(|c| c.1.starts_with("Movies") || c.1.starts_with("TV")).map(|c| json!([c.0, if c.2.is_empty() { &c.1 } else { &c.2 }])).collect();
    json!({"categories": cats, "options": Options::default(), "links": def["links"], "fields": out, "notes": notes, "captcha": def["login"]["captcha"].is_object()})
}

/// Merges the stored and the new values. A password not sent or empty stays as it was.
fn merge(def: &Value, old: &Value, new: &Value, keep_secrets: bool) -> Value {
    let mut out = Map::new();
    for f in fields(def) {
        let Some(name) = f["name"].as_str() else { continue };
        let sent = new.get(name).filter(|v| v.is_string() || v.is_boolean() || v.is_number());
        let value = if secret(&f) {
            sent.filter(|v| **v != "").or(old.get(name).filter(|_| keep_secrets))
        } else {
            sent.or(old.get(name))
        };
        if let Some(v) = value {
            out.insert(name.into(), v.as_str().map_or(v.clone(), |s| s.trim().into()));
        }
    }
    Value::Object(out)
}

#[derive(Debug, Default, serde::Deserialize)]
pub struct Edit {
    #[serde(default)]
    pub definition: String,
    pub name: Option<String>,
    pub url: Option<String>,
    #[serde(default)]
    pub settings: Value,
    pub enabled: Option<bool>,
    pub options: Option<Options>,
}

impl Pool {
    pub fn new(db: &Path, url: &str) -> Result<Self> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(60)).user_agent(crate::AGENT).build()?;
        Ok(Self { file: db.with_file_name("trackers.zip"), url: url.into(), http, entries: Default::default(), open: Default::default(), waiting: Default::default() })
    }

    async fn download(&self) -> Result<Vec<Entry>> {
        let mut res = self.http.get(&self.url).send().await.context("The tracker list cannot be downloaded")?;
        ensure!(res.status().is_success(), "The tracker list cannot be downloaded (status {})", res.status().as_u16());
        let mut zip = vec![];
        while let Some(c) = res.chunk().await? {
            ensure!(zip.len() + c.len() <= MAX_PACKAGE, "The tracker list is too large");
            zip.extend_from_slice(&c);
        }
        let file = self.file.clone();
        tokio::task::spawn_blocking(move || {
            // Only what can be read is stored, and all at once.
            let list = unpack(&zip)?;
            let part = file.with_extension("part");
            std::fs::write(&part, &zip).and_then(|()| std::fs::rename(&part, &file)).context("The tracker list cannot be saved")?;
            Ok(list)
        }).await?
    }

    pub async fn catalog(&self) -> Result<Arc<Vec<Entry>>> {
        let mut entries = self.entries.lock().await;
        if let Some(e) = &*entries {
            return Ok(e.clone());
        }
        let file = self.file.clone();
        let saved = tokio::task::spawn_blocking(move || unpack(&std::fs::read(file)?)).await?;
        let list = Arc::new(match saved {
            Ok(l) => l,
            Err(_) => self.download().await?,
        });
        *entries = Some(list.clone());
        Ok(list)
    }

    pub async fn definition(&self, id: &str) -> Result<(String, Value)> {
        if id == "torznab" {
            return Ok((TORZNAB.into(), load(TORZNAB)?));
        }
        let all = self.catalog().await?;
        let e = all.iter().find(|e| e.id == id).context("This tracker is not on the list")?;
        Ok((e.source.clone(), load(&e.source)?))
    }

    /// Downloads a new list and refreshes the definitions of the added trackers. Trackers change, old definitions stop working.
    pub async fn refresh(&self, store: &Store) -> Result<()> {
        let rows = store.trackers().await?;
        if rows.is_empty() && !self.file.exists() {
            return Ok(());
        }
        let list = Arc::new(self.download().await?);
        *self.entries.lock().await = Some(list.clone());
        for mut row in rows {
            let Some(e) = list.iter().find(|e| e.id == row.definition && e.source != row.source) else { continue };
            let def = load(&e.source)?;
            let old = host(&row.url);
            // An abandoned address is replaced by the current one, a custom one stays.
            if super::list(&def["legacylinks"]).iter().any(|l| l.as_str().and_then(host) == old) && !super::list(&def["links"]).iter().any(|l| l.as_str().and_then(host) == old) {
                row.url = def["links"][0].as_str().unwrap_or_default().into();
            }
            row.source = e.source.clone();
            store.save_tracker(&row).await?;
            self.open.lock().await.remove(&row.id);
        }
        Ok(())
    }

    async fn build(store: &Store, row: &TrackerRow) -> Result<Tracker> {
        let s = Settings::load(store).await?;
        let t = Tracker::new(row.id, &row.name, load(&row.source)?, &row.url, &serde_json::from_str(&row.settings)?, serde_json::from_str(&row.options)?, Net { proxy: s.proxy_url, flaresolverr: s.flaresolverr_url })?;
        if let Some(s) = &row.session {
            t.resume(s).await;
        }
        Ok(t)
    }

    /// After the proxy changes, the connections are created again.
    pub async fn reset(&self) {
        self.open.lock().await.clear();
    }

    /// A connection holds the sign-in, so it is created only once.
    pub async fn open(&self, store: &Store, row: TrackerRow) -> Result<Arc<Tracker>> {
        let mut open = self.open.lock().await;
        if let Some(t) = open.get(&row.id) {
            return Ok(t.clone());
        }
        let t = Arc::new(Self::build(store, &row).await?);
        open.insert(row.id, t.clone());
        Ok(t)
    }

    pub async fn get(&self, store: &Store, id: i64) -> Result<Arc<Tracker>> {
        self.open(store, store.tracker(id).await?.context("This tracker is no longer in Ransackarr")?).await
    }

    /// Adds or changes a tracker. It is saved only after both the sign-in and a search pass.
    /// A change that concerns neither the address nor the sign-in does not test the tracker and returns `None`.
    pub async fn save(&self, store: &Store, id: Option<i64>, e: Edit) -> Result<Tried> {
        let mut row = match id {
            Some(id) => store.tracker(id).await?.context("This tracker is no longer in Ransackarr")?,
            None => {
                let (source, def) = self.definition(&e.definition).await?;
                TrackerRow { id: 0, definition: e.definition, name: text(&def["name"]).unwrap_or_default(), url: text(&def["links"][0]).unwrap_or_default(), settings: "{}".into(), source, enabled: true, problem: None, options: "{}".into(), session: None }
            }
        };
        let def = load(&row.source)?;
        let before = (row.url.clone(), serde_json::from_str::<Value>(&row.settings)?);
        let mut same = true;
        if let Some(name) = e.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
            row.name = name.chars().take(60).collect();
        }
        if let Some(mut url) = e.url.filter(|u| !u.trim().is_empty()) {
            if row.definition == "torznab" {
                // The address tends to be copied with the ending that we add ourselves.
                let clean = url.trim().split('?').next().unwrap_or_default().trim_end_matches('/');
                url = format!("{}/", clean.strip_suffix("/api").unwrap_or(clean));
                ensure!(!url.contains("torznab.invalid"), "Enter the source address");
            }
            let new = host(&url).context("The tracker address is not valid")?;
            // A stored password must not go to an address that does not belong to the tracker.
            same = Some(&new) == host(&row.url).as_ref() || hosts(&def).contains(&new);
            row.url = url.trim().into();
        }
        let settings = merge(&def, &before.1, &e.settings, same);
        if let Some(o) = e.options {
            o.check()?;
            row.options = serde_json::to_string(&o)?;
        }
        let changed = id.is_none() || row.url != before.0 || settings != before.1;
        row.settings = settings.to_string();
        if changed {
            row.session = None;
            row.problem = None;
        }
        row.enabled = e.enabled.unwrap_or(row.enabled);
        let tracker = Arc::new(Self::build(store, &row).await?);
        if changed {
            let result = tracker.test().await;
            return self.finish(store, tracker, row, result).await;
        }
        let id = store.save_tracker(&row).await?;
        self.open.lock().await.remove(&id);
        Ok(Tried::Done { id, found: None })
    }

    /// Saves what passed the test. If the tracker wants an image typed out, the sign-in waits for the answer.
    async fn finish(&self, store: &Store, tracker: Arc<Tracker>, mut row: TrackerRow, result: Result<usize>) -> Result<Tried> {
        let found = match result {
            Ok(n) => n,
            Err(e) => {
                let captcha = e.downcast::<Captcha>()?.0;
                let mut waiting = self.waiting.lock().await;
                waiting.retain(|_, w| w.0.elapsed() < Duration::from_secs(600));
                let token = waiting.keys().max().map_or(1, |k| k + 1);
                waiting.insert(token, (Instant::now(), tracker, row));
                return Ok(Tried::Captcha { captcha, token });
            }
        };
        row.session = tracker.session();
        row.problem = None;
        let id = store.save_tracker(&row).await?;
        self.open.lock().await.remove(&id);
        Ok(Tried::Done { id, found: Some(found) })
    }

    pub async fn answer(&self, store: &Store, token: u64, text: &str) -> Result<Tried> {
        let (_, tracker, row) = self.waiting.lock().await.remove(&token).context("The image has expired, try again")?;
        let result = tracker.answer(text).await;
        self.finish(store, tracker, row, result).await
    }

    pub async fn enable(&self, store: &Store, id: i64, enabled: bool) -> Result<()> {
        let mut row = store.tracker(id).await?.context("This tracker is no longer in Ransackarr")?;
        row.enabled = enabled;
        store.save_tracker(&row).await?;
        Ok(())
    }

    pub async fn test(&self, store: &Store, id: i64) -> Result<Tried> {
        let row = store.tracker(id).await?.context("This tracker is no longer in Ransackarr")?;
        let tracker = self.open(store, row.clone()).await?;
        let result = tracker.test().await;
        store.tracker_problem(id, result.as_ref().err().map(ToString::to_string).as_deref()).await?;
        match result {
            // A working connection does not change, the sign-in would be thrown away needlessly.
            Ok(n) if row.session.is_none() => Ok(Tried::Done { id, found: Some(n) }),
            result => self.finish(store, tracker, row, result).await,
        }
    }

    pub async fn remove(&self, store: &Store, id: i64) -> Result<()> {
        store.drop_tracker(id).await?;
        self.open.lock().await.remove(&id);
        Ok(())
    }

    /// The added trackers for the interface, without passwords.
    pub async fn added(&self, store: &Store) -> Result<Vec<Value>> {
        store.trackers().await?.iter().map(|r| {
            let def = load(&r.source)?;
            let mut v = form(&def, Some(r));
            for (k, x) in [("id", json!(r.id)), ("name", json!(r.name)), ("url", json!(r.url)), ("enabled", json!(r.enabled)), ("problem", json!(r.problem)), ("options", json!(serde_json::from_str::<Options>(&r.options)?)), ("privacy", def["type"].clone())] {
                v[k] = x;
            }
            Ok(v)
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{super::client::tests::{def, site}, *};
    use std::io::Write;

    fn pack(files: &[(&str, String)]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        for (name, text) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(text.as_bytes()).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    #[tokio::test]
    async fn adding_editing_and_refreshing() {
        let (url, log) = site().await;
        let mut d = def();
        d["links"] = json!([url]);
        let body = Arc::new(std::sync::Mutex::new(pack(&[("a/x.yml", d.to_string()), ("zla.yml", "a: [".into()), ("cita.txt", "x".into())])));
        let served = body.clone();
        let app = axum::Router::new().route("/p.zip", axum::routing::get(move || async move { served.lock().unwrap().clone() }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let package = format!("http://{}/p.zip", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let dir = std::env::temp_dir().join(format!("ransackarr-trackery-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (pool, store) = (Pool::new(&dir.join("m.db"), &package).unwrap(), Store::memory().await.unwrap());
        let list = pool.catalog().await.unwrap();
        assert_eq!((list.len(), list[0].movies, list[0].series), (1, true, true));

        let edit = |v: Value| serde_json::from_value::<Edit>(v).unwrap();
        // A wrong password is not saved.
        assert!(pool.save(&store, None, edit(json!({"definition": "x", "settings": {"username": "ja", "password": "zle"}}))).await.is_err());
        assert!(store.trackers().await.unwrap().is_empty());
        let Tried::Done { id, found } = pool.save(&store, None, edit(json!({"definition": "x", "settings": {"username": "ja", "password": "dobre", "cudzie": 1}}))).await.unwrap() else { panic!() };
        assert_eq!(found, Some(1));
        let shown = json!(pool.added(&store).await.unwrap()).to_string();
        assert!(!shown.contains("dobre") && shown.contains("\"value\":true") && !shown.contains("cudzie"), "{shown}");

        // The stored password is not sent to a foreign address.
        let before = log.lock().unwrap().len();
        let e = pool.save(&store, Some(id), edit(json!({"url": url.replace("127.0.0.1", "localhost")}))).await.unwrap_err();
        assert_eq!((e.to_string().as_str(), log.lock().unwrap().len()), ("Sign-in details are missing", before));
        // Detailed settings do not test the tracker, nonsense does not get through.
        let hits = log.lock().unwrap().len();
        assert_eq!(pool.save(&store, Some(id), edit(json!({"options": {"priority": 3, "categories": ["5"], "searches_per_day": 2}}))).await.unwrap(), Tried::Done { id, found: None });
        assert!(pool.save(&store, Some(id), edit(json!({"options": {"priority": 0}}))).await.is_err());
        assert_eq!(log.lock().unwrap().len(), hits);
        let t = pool.get(&store, id).await.unwrap();
        // The result is from category 1, only 5 is allowed.
        assert!(t.search("x", crate::tmdb::Kind::Movie).await.unwrap().is_empty());
        assert!(log.lock().unwrap().last().unwrap().contains("category=5%3B&"));
        assert_eq!((t.options.priority, t.options.timeout), (3, 45));
        pool.save(&store, Some(id), edit(json!({"options": {}}))).await.unwrap();
        // Without a password in the edit the original one stays.
        pool.save(&store, Some(id), edit(json!({"settings": {"password": ""}, "enabled": false}))).await.unwrap();
        assert!(!store.trackers().await.unwrap()[0].enabled);

        d["search"]["fields"]["seeders"] = json!({"text": 9});
        *body.lock().unwrap() = pack(&[("x.yml", d.to_string())]);
        pool.refresh(&store).await.unwrap();
        assert_eq!(pool.get(&store, id).await.unwrap().search("", crate::tmdb::Kind::Movie).await.unwrap()[0].seeders, 9);
        *body.lock().unwrap() = b"nie je zip".to_vec();
        assert!(pool.refresh(&store).await.is_err());
        assert_eq!(unpack(&std::fs::read(&pool.file).unwrap()).unwrap().len(), 1);
        pool.remove(&store, id).await.unwrap();
        assert!(pool.get(&store, id).await.is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
