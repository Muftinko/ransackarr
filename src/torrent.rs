//! Torrent clients. All of them have the same interface, modelled on qBittorrent.
//!
//! States and field names are translated to those of qBittorrent, the rest of the app does not know the difference.

use crate::{prowlarr::Torrent, qbit::{File, Item, Qbit}, settings::Settings};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Client as Http, StatusCode, multipart::{Form, Part}, redirect::Policy};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Mutex, time::Duration};

pub const KINDS: [(&str, &str); 4] = [("qbittorrent", "qBittorrent"), ("transmission", "Transmission"), ("deluge", "Deluge"), ("utorrent", "uTorrent")];

pub fn name(kind: &str) -> &'static str {
    KINDS.iter().find(|k| k.0 == kind).map_or("qBittorrent", |k| k.1)
}

pub enum Client {
    Qbit(Qbit),
    Other(Other),
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Transmission,
    Deluge,
    Utorrent,
}

pub struct Other {
    kind: Kind,
    http: Http,
    url: String,
    user: String,
    password: String,
    /// The Transmission session number or the uTorrent token.
    token: Mutex<String>,
    cookie: Mutex<String>,
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn int(v: &Value) -> i64 {
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).unwrap_or(0)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn part(done: &Value, size: i64) -> f64 {
    if size > 0 { int(done) as f64 / size as f64 } else { 1.0 }
}

impl Client {
    pub async fn connect(s: &Settings) -> Result<Self> {
        let kind = match s.torrent_client.as_str() {
            "transmission" => Kind::Transmission,
            "deluge" => Kind::Deluge,
            "utorrent" => Kind::Utorrent,
            _ if s.qbit_auth == "key" => return Ok(Self::Qbit(Qbit::with_key(&s.qbit_url, &s.qbit_api_key)?)),
            _ => return Ok(Self::Qbit(Qbit::login(&s.qbit_url, &s.qbit_user, &s.qbit_password).await?)),
        };
        let base = s.qbit_url.trim().trim_end_matches('/');
        ensure!(base.starts_with("http://") || base.starts_with("https://"), "The torrent client address must start with http:// or https://");
        // The address the client's web page has in the browser is enough.
        let url = match kind {
            Kind::Transmission => format!("{}/transmission/rpc", base.trim_end_matches("/rpc").trim_end_matches("/web").trim_end_matches("/transmission")),
            Kind::Deluge => format!("{}/json", base.trim_end_matches("/json")),
            Kind::Utorrent => format!("{}/gui/", base.trim_end_matches("/gui")),
        };
        let http = Http::builder().timeout(Duration::from_secs(20)).redirect(Policy::none()).build()?;
        let me = Other { kind, http, url, user: s.qbit_user.clone(), password: s.qbit_password.clone(), token: Mutex::default(), cookie: Mutex::default() };
        me.open().await?;
        Ok(Self::Other(me))
    }

    pub async fn version(&self) -> Result<String> {
        match self {
            Self::Qbit(q) => q.version().await,
            Self::Other(o) => o.version().await,
        }
    }

    pub async fn add(&self, torrent: Torrent, hash: &str, category: &str) -> Result<()> {
        match self {
            Self::Qbit(q) => q.add(torrent, category).await,
            Self::Other(o) => {
                // A torrent added by somebody else must not be taken over, it would later be deleted together with its files.
                ensure!(!self.exists(hash).await?, "This torrent is already downloading");
                let result = o.add(torrent, hash, category).await;
                if result.is_err() && self.exists(hash).await.unwrap_or(false) {
                    o.delete(hash).await?;
                }
                result
            }
        }
    }

    pub async fn exists(&self, hash: &str) -> Result<bool> {
        match self {
            Self::Qbit(q) => q.exists(hash).await,
            Self::Other(o) => Ok(o.all().await?.iter().any(|i| i.0.hash.eq_ignore_ascii_case(hash))),
        }
    }

    /// Deletes the torrent together with the downloaded files.
    pub async fn delete(&self, hash: &str) -> Result<()> {
        match self {
            Self::Qbit(q) => q.delete(hash).await,
            Self::Other(o) => o.delete(hash).await,
        }
    }

    pub async fn files(&self, hash: &str) -> Result<Vec<File>> {
        match self {
            Self::Qbit(q) => q.files(hash).await,
            Self::Other(o) => o.files(hash).await,
        }
    }

    pub async fn list(&self, category: &str) -> Result<Vec<Item>> {
        match self {
            Self::Qbit(q) => q.list(category).await,
            Self::Other(o) => Ok(o.all().await?.into_iter().filter(|i| i.1.iter().any(|l| l.eq_ignore_ascii_case(category))).map(|i| i.0).collect()),
        }
    }

    /// Moves our own torrents to another category. Foreign ones stay in it.
    pub async fn move_category(&self, from: &str, to: &str, own: &HashSet<String>) -> Result<()> {
        let Self::Other(o) = self else {
            let Self::Qbit(q) = self else { unreachable!() };
            return q.move_category(from, to, own).await;
        };
        for i in self.list(from).await?.iter().filter(|i| own.contains(&i.hash.to_lowercase())) {
            o.label(&i.hash, to).await?;
        }
        Ok(())
    }
}

impl Other {
    fn name(&self) -> &'static str {
        match self.kind { Kind::Transmission => "Transmission", Kind::Deluge => "Deluge", Kind::Utorrent => "uTorrent" }
    }

    fn check(&self, status: StatusCode) -> Result<()> {
        match status.as_u16() {
            200..=299 => Ok(()),
            401 | 403 => bail!("{} refused the sign-in", self.name()),
            n => bail!("{} returned status {n}", self.name()),
        }
    }

    fn get(m: &Mutex<String>) -> String {
        m.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set(m: &Mutex<String>, v: String) {
        *m.lock().unwrap_or_else(|e| e.into_inner()) = v;
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<reqwest::Response> {
        let req = if self.kind == Kind::Deluge || self.user.is_empty() { req } else { req.basic_auth(&self.user, Some(&self.password)) };
        let cookie = Self::get(&self.cookie);
        let req = if cookie.is_empty() { req } else { req.header("Cookie", cookie) };
        // The uTorrent address contains a token, it must not get into an error.
        req.send().await.map_err(|e| e.without_url()).with_context(|| format!("{} does not answer", self.name()))
    }

    async fn json(&self, res: reqwest::Response) -> Result<Value> {
        self.check(res.status())?;
        res.json().await.map_err(|e| e.without_url()).with_context(|| format!("{} returned an unknown answer", self.name()))
    }

    fn remember(&self, res: &reqwest::Response) {
        let c: Vec<_> = res.headers().get_all("set-cookie").iter().filter_map(|c| c.to_str().ok()?.split(';').next().map(String::from)).collect();
        if !c.is_empty() {
            Self::set(&self.cookie, c.join("; "));
        }
    }

    async fn open(&self) -> Result<()> {
        match self.kind {
            Kind::Transmission => {}
            Kind::Deluge => {
                let res = self.send(self.http.post(&self.url).json(&json!({"method": "auth.login", "params": [self.password], "id": 1}))).await?;
                self.remember(&res);
                ensure!(self.json(res).await?["result"] == true, "{} refused the sign-in", self.name());
                // The Deluge web connects to the program itself only on request.
                if self.call("web.connected", json!([])).await? != true {
                    let hosts = self.call("web.get_hosts", json!([])).await?;
                    let host = hosts[0][0].as_str().context("Deluge has no server connected")?.to_string();
                    self.call("web.connect", json!([host])).await?;
                }
                let plugins = self.call("core.get_enabled_plugins", json!([])).await?;
                ensure!(list(&plugins).iter().any(|p| p == "Label"), "Enable the Label plugin in Deluge, without it the torrents cannot be told apart");
            }
            Kind::Utorrent => {
                let res = self.send(self.http.get(format!("{}token.html", self.url))).await?;
                self.check(res.status())?;
                self.remember(&res);
                let page = res.text().await?;
                let token: String = page.split('>').map(|p| p.split('<').next().unwrap_or_default().trim()).find(|t| t.len() > 20).unwrap_or_default().into();
                ensure!(!token.is_empty(), "{} returned an unknown answer", self.name());
                Self::set(&self.token, token);
            }
        }
        Ok(())
    }

    /// A Transmission or Deluge call.
    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        if self.kind == Kind::Deluge {
            let mut v = self.json(self.send(self.http.post(&self.url).json(&json!({"method": method, "params": params, "id": 1}))).await?).await?;
            if !v["error"].is_null() {
                bail!("Deluge reports: {}", text(&v["error"]["message"]));
            }
            return Ok(v["result"].take());
        }
        for _ in 0..2 {
            let req = self.http.post(&self.url).header("X-Transmission-Session-Id", Self::get(&self.token)).json(&json!({"method": method, "arguments": params}));
            let res = self.send(req).await?;
            if res.status() == StatusCode::CONFLICT {
                // The first answer gives a session number, the call is repeated with it.
                Self::set(&self.token, res.headers().get("X-Transmission-Session-Id").and_then(|h| h.to_str().ok()).unwrap_or_default().into());
                continue;
            }
            let mut v = self.json(res).await?;
            ensure!(v["result"] == "success", "Transmission reports: {}", text(&v["result"]));
            return Ok(v["arguments"].take());
        }
        bail!("{} refused the sign-in", self.name())
    }

    async fn gui(&self, query: &[(&str, &str)], form: Option<Form>) -> Result<Value> {
        let token = Self::get(&self.token);
        let mut url = reqwest::Url::parse(&self.url)?;
        // The token has to be first.
        url.query_pairs_mut().append_pair("token", &token).extend_pairs(query);
        let req = match form { Some(f) => self.http.post(url).multipart(f), None => self.http.get(url) };
        let v = self.json(self.send(req).await?).await?;
        if let Some(e) = v["error"].as_str() {
            bail!("uTorrent reports: {e}");
        }
        Ok(v)
    }

    async fn version(&self) -> Result<String> {
        Ok(match self.kind {
            Kind::Transmission => text(&self.call("session-get", json!({"fields": ["version"]})).await?["version"]),
            Kind::Deluge => match self.call("daemon.get_version", json!([])).await {
                Ok(v) => text(&v),
                Err(_) => text(&self.call("daemon.info", json!([])).await?),
            },
            Kind::Utorrent => int(&self.gui(&[("list", "1")], None).await?["build"]).to_string(),
        })
    }

    async fn add(&self, torrent: Torrent, hash: &str, category: &str) -> Result<()> {
        match self.kind {
            Kind::Transmission => {
                let mut args = match torrent { Torrent::Magnet(m) => json!({"filename": m}), Torrent::File(b) => json!({"metainfo": STANDARD.encode(b)}) };
                args["labels"] = json!([category]);
                args["paused"] = json!(false);
                self.call("torrent-add", args).await?;
            }
            Kind::Deluge => {
                match torrent {
                    Torrent::Magnet(m) => self.call("core.add_torrent_magnet", json!([m, {}])).await?,
                    Torrent::File(b) => self.call("core.add_torrent_file", json!(["ransackarr.torrent", STANDARD.encode(b), {}])).await?,
                };
            }
            Kind::Utorrent => {
                match torrent {
                    Torrent::Magnet(m) => self.gui(&[("action", "add-url"), ("s", &m)], None).await?,
                    Torrent::File(b) => {
                        let form = Form::new().part("torrent_file", Part::bytes(b).file_name("ransackarr.torrent").mime_str("application/x-bittorrent")?);
                        self.gui(&[("action", "add-file")], Some(form)).await?
                    }
                };
            }
        }
        // uTorrent shows the torrent only after a while. Without a label the app would never find it again.
        let mut result = Ok(());
        for wait in [0, 500, 1500, 3000] {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            result = match self.all().await {
                Ok(l) if l.iter().any(|i| i.0.hash.eq_ignore_ascii_case(hash)) => self.label(hash, category).await,
                Ok(_) => Err(anyhow::anyhow!("{} did not accept the torrent", self.name())),
                Err(e) => Err(e),
            };
            if result.is_ok() {
                break;
            }
        }
        result
    }

    async fn label(&self, hash: &str, category: &str) -> Result<()> {
        match self.kind {
            Kind::Transmission => self.call("torrent-set", json!({"ids": [hash.to_lowercase()], "labels": [category]})).await.map(|_| ()),
            Kind::Deluge => {
                let label = category.to_lowercase();
                if !list(&self.call("label.get_labels", json!([])).await?).iter().any(|l| *l == label.as_str()) {
                    self.call("label.add", json!([label])).await?;
                }
                self.call("label.set_torrent", json!([hash.to_lowercase(), label])).await.map(|_| ())
            }
            Kind::Utorrent => self.gui(&[("action", "setprops"), ("hash", &hash.to_uppercase()), ("s", "label"), ("v", category)], None).await.map(|_| ()),
        }
    }

    async fn delete(&self, hash: &str) -> Result<()> {
        match self.kind {
            Kind::Transmission => self.call("torrent-remove", json!({"ids": [hash.to_lowercase()], "delete-local-data": true})).await.map(|_| ()),
            Kind::Deluge => {
                ensure!(self.call("core.remove_torrent", json!([hash.to_lowercase(), true])).await? == true, "{} did not delete the torrent", self.name());
                Ok(())
            }
            Kind::Utorrent => self.gui(&[("action", "removedatatorrent"), ("hash", &hash.to_uppercase())], None).await.map(|_| ()),
        }
    }

    async fn files(&self, hash: &str) -> Result<Vec<File>> {
        Ok(match self.kind {
            Kind::Transmission => {
                let v = self.call("torrent-get", json!({"ids": [hash.to_lowercase()], "fields": ["files", "fileStats"]})).await?;
                let t = &v["torrents"][0];
                list(&t["files"]).iter().enumerate().map(|(i, f)| File {
                    name: text(&f["name"]), size: int(&f["length"]), progress: part(&f["bytesCompleted"], int(&f["length"])), priority: i64::from(t["fileStats"][i]["wanted"] != false),
                }).collect()
            }
            Kind::Deluge => {
                let v = self.call("core.get_torrent_status", json!([hash.to_lowercase(), ["files", "file_progress", "file_priorities"]])).await?;
                list(&v["files"]).iter().enumerate().map(|(i, f)| File {
                    name: text(&f["path"]), size: int(&f["size"]), progress: v["file_progress"][i].as_f64().unwrap_or(0.0), priority: v["file_priorities"][i].as_i64().unwrap_or(1),
                }).collect()
            }
            Kind::Utorrent => {
                let v = self.gui(&[("action", "getfiles"), ("hash", &hash.to_uppercase())], None).await?;
                list(&v["files"][1]).iter().map(|f| File { name: text(&f[0]).replace('\\', "/"), size: int(&f[1]), progress: part(&f[2], int(&f[1])), priority: int(&f[3]) }).collect()
            }
        })
    }

    /// All torrents and their labels.
    async fn all(&self) -> Result<Vec<(Item, Vec<String>)>> {
        Ok(match self.kind {
            Kind::Transmission => {
                let fields = ["hashString", "name", "percentDone", "status", "error", "eta", "rateDownload", "sizeWhenDone", "uploadRatio", "uploadedEver", "secondsSeeding", "downloadDir", "labels"];
                let v = self.call("torrent-get", json!({"fields": fields})).await?;
                list(&v["torrents"]).iter().map(|t| {
                    let state = match (int(&t["error"]), int(&t["status"])) { (3, _) => "error", (_, 0) => "stopped", (_, 1 | 2) => "checking", (_, 3) => "queued", (_, 4) => "downloading", _ => "uploading" };
                    // A magnet without data reports a zero size.
                    let progress = if int(&t["sizeWhenDone"]) > 0 { t["percentDone"].as_f64().unwrap_or(0.0) } else { 0.0 };
                    (Item {
                        hash: text(&t["hashString"]), name: text(&t["name"]), progress, state: state.into(), eta: int(&t["eta"]).max(0), dlspeed: int(&t["rateDownload"]), size: int(&t["sizeWhenDone"]),
                        ratio: t["uploadRatio"].as_f64().unwrap_or(0.0).max(0.0), uploaded: int(&t["uploadedEver"]), seeding_time: int(&t["secondsSeeding"]), save_path: text(&t["downloadDir"]),
                    }, list(&t["labels"]).iter().map(text).collect())
                }).collect()
            }
            Kind::Deluge => {
                let keys = ["name", "progress", "state", "eta", "download_payload_rate", "total_wanted", "ratio", "total_uploaded", "seeding_time", "save_path", "label"];
                let v = self.call("core.get_torrents_status", json!([{}, keys])).await?;
                v.as_object().into_iter().flatten().map(|(hash, t)| {
                    let state = match t["state"].as_str().unwrap_or_default() { "Paused" => "paused", "Queued" => "queued", "Checking" | "Allocating" => "checking", "Moving" => "moving", "Error" => "error", "Seeding" => "uploading", _ => "downloading" };
                    let progress = if int(&t["total_wanted"]) > 0 { t["progress"].as_f64().unwrap_or(0.0) / 100.0 } else { 0.0 };
                    (Item {
                        hash: hash.clone(), name: text(&t["name"]), progress, state: state.into(), eta: int(&t["eta"]).max(0), dlspeed: int(&t["download_payload_rate"]), size: int(&t["total_wanted"]),
                        ratio: t["ratio"].as_f64().unwrap_or(0.0).max(0.0), uploaded: int(&t["total_uploaded"]), seeding_time: int(&t["seeding_time"]), save_path: text(&t["save_path"]),
                    }, vec![text(&t["label"])])
                }).collect()
            }
            Kind::Utorrent => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() as i64;
                let v = self.gui(&[("list", "1")], None).await?;
                list(&v["torrents"]).iter().map(|t| {
                    let status = int(&t[1]);
                    let bit = |b: i64| status & b != 0;
                    let progress = int(&t[4]) as f64 / 1000.0;
                    let state = if bit(16) { "error" } else if bit(2) { "checking" } else if bit(32) { "paused" } else if !bit(1) { if bit(64) { "queued" } else { "stopped" } } else if progress >= 1.0 { "uploading" } else { "downloading" };
                    let done = int(&t[24]);
                    (Item {
                        hash: text(&t[0]), name: text(&t[2]), progress, state: state.into(), eta: int(&t[10]).max(0), dlspeed: int(&t[9]), size: int(&t[3]), ratio: int(&t[7]) as f64 / 1000.0, uploaded: int(&t[6]),
                        seeding_time: if done > 0 { (now - done).max(0) } else { 0 }, save_path: text(&t[26]),
                    }, vec![text(&t[11])])
                }).collect()
            }
        })
    }
}
