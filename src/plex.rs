//! Signing in with a Plex account, refreshing libraries, watched state, ratings and the Watchlist.
//!
//! The user enters the password on the Plex page. Ransackarr gets only its own access, which can be
//! revoked in Plex at any time among the authorised devices.

use crate::{settings::Settings, sync::{self, Ids, Item, Wanted}, tmdb::Kind, web::App};
use crate::watched::{Side, Stream, codec, sound};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, Method, RequestBuilder, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Duration};
use tokio::sync::Mutex;

/// A sign-in in progress.
#[derive(Default)]
struct Pending {
    pin: Option<(i64, String)>,
    servers: Vec<Server>,
}

pub struct Login {
    base: String,
    /// The Plex catalogue that holds the Watchlist.
    discover: String,
    pending: Mutex<Pending>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Server {
    name: String,
    client_identifier: String,
    #[serde(default)]
    provides: String,
    #[serde(default)]
    owned: bool,
    access_token: Option<String>,
    #[serde(default)]
    connections: Vec<Connection>,
}

#[derive(Debug, Clone, Deserialize)]
struct Connection {
    uri: String,
    #[serde(default)]
    address: String,
    #[serde(default)]
    port: u16,
    #[serde(default)]
    local: bool,
    #[serde(default)]
    relay: bool,
}

/// The sign-in state for the interface, without tokens.
#[derive(Debug, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Progress {
    Waiting,
    Choose { servers: Vec<Choice> },
    Done { name: String },
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Choice {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Pin {
    id: i64,
    code: String,
}

fn client(seconds: u64) -> Result<Client> {
    Ok(Client::builder().timeout(Duration::from_secs(seconds)).redirect(Policy::none()).build()?)
}

/// A server that lets the Ransackarr address in without signing in needs no token.
fn signed(req: RequestBuilder, token: &str) -> RequestBuilder {
    if token.is_empty() { req } else { req.header("X-Plex-Token", token) }
}

impl Login {
    pub fn new(base: &str, discover: &str) -> Self {
        Self { base: base.trim_end_matches('/').into(), discover: discover.trim_end_matches('/').into(), pending: Mutex::default() }
    }

    fn request(&self, method: Method, path: &str, id: &str) -> Result<RequestBuilder> {
        Ok(client(15)?.request(method, format!("{}{path}", self.base)).header("Accept", "application/json")
            .header("X-Plex-Product", "Ransackarr").header("X-Plex-Device-Name", "Ransackarr").header("X-Plex-Client-Identifier", id))
    }
}

impl App {
    /// A permanent number of this installation by which Plex recognises it.
    pub(crate) async fn plex_client(&self) -> Result<String> {
        sqlx::query("INSERT OR IGNORE INTO setting (key, value) VALUES ('plex_client', 'ransackarr-' || lower(hex(randomblob(16))))").execute(&self.store.db).await?;
        Ok(sqlx::query_scalar("SELECT value FROM setting WHERE key = 'plex_client'").fetch_one(&self.store.db).await?)
    }

    /// Starts a sign-in and returns the address of the Plex page.
    pub async fn plex_login(&self) -> Result<String> {
        let id = self.plex_client().await?;
        let res = self.plex.request(Method::POST, "/api/v2/pins", &id)?.query(&[("strong", "true")]).send().await.context("plex.tv does not answer")?;
        ensure!(res.status().is_success(), "plex.tv did not start the sign-in (status {})", res.status().as_u16());
        let pin: Pin = res.json().await.context("plex.tv returned an unknown answer")?;
        let mut url = reqwest::Url::parse("https://app.plex.tv/auth")?;
        url.query_pairs_mut().append_pair("clientID", &id).append_pair("code", &pin.code).append_pair("context[device][product]", "Ransackarr");
        *self.plex.pending.lock().await = Pending { pin: Some((pin.id, pin.code)), servers: vec![] };
        // Plex reads the parameters only after the hash sign.
        Ok(format!("https://app.plex.tv/auth#?{}", url.query().unwrap_or_default()))
    }

    /// Finds out whether the user has signed in already. A single server is connected right away.
    pub async fn plex_check(&self) -> Result<Progress> {
        let mut pending = self.plex.pending.lock().await;
        if let Some((pin, code)) = pending.pin.clone() {
            let id = self.plex_client().await?;
            let res = self.plex.request(Method::GET, &format!("/api/v2/pins/{pin}"), &id)?.query(&[("code", &code)]).send().await.context("plex.tv does not answer")?;
            if res.status() == reqwest::StatusCode::NOT_FOUND {
                pending.pin = None;
                bail!("The sign-in has expired, try again");
            }
            ensure!(res.status().is_success(), "plex.tv returned status {}", res.status().as_u16());
            let body: serde_json::Value = res.json().await.context("plex.tv returned an unknown answer")?;
            let Some(token) = body["authToken"].as_str().filter(|t| !t.is_empty()) else { return Ok(Progress::Waiting) };
            let res = self.plex.request(Method::GET, "/api/v2/resources", &id)?.query(&[("includeHttps", "1")]).header("X-Plex-Token", token)
                .send().await.context("plex.tv does not answer")?;
            ensure!(res.status().is_success(), "plex.tv did not return the servers (status {})", res.status().as_u16());
            let all: Vec<Server> = res.json().await.context("plex.tv returned an unknown answer")?;
            pending.pin = None;
            // Only the owner of the server may refresh the library.
            pending.servers = all.into_iter().filter(|s| s.owned && s.access_token.is_some() && s.provides.split(',').any(|p| p == "server")).collect();
            ensure!(!pending.servers.is_empty(), "This account does not own a Plex server");
            // The Watchlist belongs to the account, access to the server is not enough for it.
            self.store.set_json("plex_account", &token).await?;
        }
        match pending.servers.as_slice() {
            [] => bail!("The sign-in has not started, try again"),
            [one] => {
                let one = one.clone();
                let name = self.plex_connect(&one).await?;
                pending.servers.clear();
                Ok(Progress::Done { name })
            }
            many => Ok(Progress::Choose { servers: many.iter().map(|s| Choice { id: s.client_identifier.clone(), name: s.name.clone() }).collect() }),
        }
    }

    pub async fn plex_choose(&self, id: &str) -> Result<Progress> {
        let mut pending = self.plex.pending.lock().await;
        let server = pending.servers.iter().find(|s| s.client_identifier == id).cloned().context("The sign-in has expired, try again")?;
        let name = self.plex_connect(&server).await?;
        pending.servers.clear();
        Ok(Progress::Done { name })
    }

    /// Finds the address where the chosen server really is and stores it together with the access.
    async fn plex_connect(&self, server: &Server) -> Result<String> {
        let s = Settings::load(&self.store).await?;
        let mut urls = vec![s.plex_url.trim_end_matches('/').to_string(), "http://plex:32400".into()];
        for local in [true, false] {
            for c in server.connections.iter().filter(|c| c.local == local && !c.relay) {
                if local && !c.address.is_empty() && !c.address.contains(':') {
                    urls.push(format!("http://{}:{}", c.address, c.port));
                }
                urls.push(c.uri.trim_end_matches('/').to_string());
            }
        }
        let http = client(4)?;
        for url in urls.into_iter().filter(|u| u.starts_with("http://") || u.starts_with("https://")) {
            // First the identity without a token, so that it does not go to a foreign server.
            let Ok(res) = http.get(format!("{url}/identity")).header("Accept", "application/json").send().await else { continue };
            let Ok(body) = res.json::<serde_json::Value>().await else { continue };
            if body["MediaContainer"]["machineIdentifier"] != server.client_identifier.as_str() {
                continue;
            }
            let patch = json!({"plex_url": url, "plex_token": server.access_token, "plex_name": server.name});
            let new = Settings::update(&self.store, patch).await?;
            self.plex_refresh(&new, None).await?;
            return Ok(server.name.clone());
        }
        bail!("Server {} cannot be reached from Ransackarr, enter its address manually and sign in again", server.name)
    }

    /// Tells Plex to go through the libraries of a kind. Without a kind it only checks the connection.
    pub async fn plex_refresh(&self, s: &Settings, kind: Option<Kind>) -> Result<usize> {
        if s.plex_url.is_empty() {
            ensure!(kind.is_some(), "Plex is not set up");
            return Ok(0);
        }
        let http = client(15)?;
        let url = s.plex_url.trim_end_matches('/');
        let get = |path: String| signed(http.get(format!("{url}{path}")), &s.plex_token).header("Accept", "application/json").send();
        let res = get("/library/sections".into()).await.context("Plex does not answer")?;
        ensure!(res.status().is_success(), "Plex refused access (status {})", res.status().as_u16());
        let body: serde_json::Value = res.json().await.context("Plex returned an unknown answer")?;
        let sections = body["MediaContainer"]["Directory"].as_array().cloned().unwrap_or_default();
        let Some(kind) = kind else { return Ok(sections.len()) };
        let want = if kind == Kind::Movie { "movie" } else { "show" };
        let mut done = 0;
        for key in sections.iter().filter(|d| d["type"] == want).filter_map(|d| d["key"].as_str()).filter(|k| k.chars().all(|c| c.is_ascii_digit())) {
            let res = get(format!("/library/sections/{key}/refresh")).await.context("Plex does not answer")?;
            ensure!(res.status().is_success(), "Plex did not refresh the library (status {})", res.status().as_u16());
            done += 1;
        }
        Ok(done)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Library {
    key: String,
    kind: Kind,
    pub title: String,
}

/// One record of the history.
#[derive(Debug, PartialEq)]
pub(crate) struct Play {
    pub id: String,
    /// The number of the movie or series on the media server.
    pub title: String,
    pub part: Option<(i64, i64)>,
    pub at: i64,
}

impl Play {
    /// A title already deleted from Plex has no number and is left out.
    fn from(v: &Value) -> Option<Self> {
        let number = |a: &str, b: &str| Some(text(&v[a])).filter(|k| !k.is_empty()).or_else(|| v[b].as_str()?.rsplit('/').next().map(String::from));
        let at = v["viewedAt"].as_i64()?;
        let (title, part) = match v["type"].as_str()? {
            "movie" => (number("ratingKey", "key")?, None),
            "episode" => (number("grandparentRatingKey", "grandparentKey")?, Some((v["parentIndex"].as_i64()?, v["index"].as_i64()?))),
            _ => return None,
        };
        let id = v["historyKey"].as_str()?.rsplit('/').next()?;
        Some(Self { id: format!("plex:{id}:{at}"), title, part, at })
    }
}

/// What is playing. The position and the length are in seconds.
pub(crate) struct Now {
    pub play: Play,
    pub kind: Kind,
    pub ids: Ids,
    pub at: i64,
    pub length: i64,
    pub paused: bool,
    /// Tells apart two people playing the same title. It is never stored.
    pub session: String,
    pub how: Stream,
}

/// The source file and what a conversion makes of it. Without a TranscodeSession the file goes out as it is.
fn stream(session: &Value, file: &Value) -> Stream {
    let side = |m: &Value| Side::new(m["width"].as_i64(), m["height"].as_i64(), m["videoCodec"].as_str(), m["audioCodec"].as_str(), m["audioChannels"].as_i64(), m["bitrate"].as_i64());
    let (t, sent) = (&session["TranscodeSession"], &session["Media"][0]);
    if !t.is_object() {
        return Stream { source: side(sent), ..Stream::default() };
    }
    let converted = |name: &str| t[name] == "transcode";
    let on = |name: &str| t[name] == true || t[name].as_str().is_some_and(|x| !x.is_empty() && x != "0");
    let mut target = side(sent);
    target.video = codec(t["videoCodec"].as_str()).or(target.video);
    target.sound = sound(t["audioCodec"].as_str(), t["audioChannels"].as_i64().or(sent["audioChannels"].as_i64())).or(target.sound);
    Stream {
        source: side(file), target: Some(target), video: converted("videoDecision"), audio: converted("audioDecision"), subtitles: t["subtitleDecision"] == "burn",
        hardware: on("transcodeHwEncoding") || on("transcodeHwFullPipeline"), reasons: vec![],
    }
}

/// A connection to a Plex server.
pub(crate) struct Plex {
    http: Client,
    url: String,
    token: String,
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

impl Plex {
    pub fn new(s: &Settings) -> Result<Self> {
        ensure!(!s.plex_url.is_empty(), "Plex is not set up");
        Ok(Self { http: client(60)?, url: s.plex_url.trim_end_matches('/').into(), token: s.plex_token.clone() })
    }

    /// For questions somebody waits for.
    pub fn quick(s: &Settings) -> Result<Self> {
        Ok(Self { http: client(4)?, ..Self::new(s)? })
    }

    /// What is playing now.
    pub async fn now(&self) -> Result<Vec<Now>> {
        let get = async |path: &str, query: &[(&str, String)]| -> Result<Value> {
            self.send(Method::GET, path, query).await?.json().await.map_err(|e| e.without_url()).context("Plex returned an unknown answer")
        };
        let v = get("/status/sessions", &[]).await?;
        let mut out = vec![];
        for m in list(&v["MediaContainer"]["Metadata"]) {
            // A session has no record in the history yet.
            let mut m = m.clone();
            (m["historyKey"], m["viewedAt"]) = (json!("now"), json!(0));
            let Some(p) = Play::from(&m).filter(|p| !p.title.is_empty() && p.title.bytes().all(|b| b.is_ascii_digit())) else { continue };
            let title = get(&format!("/library/metadata/{}", p.title), &[("includeGuids", "1".into())]).await?;
            let kind = if p.part.is_some() { Kind::Series } else { Kind::Movie };
            let seconds = |name: &str| m[name].as_i64().unwrap_or(0).max(0) / 1000;
            let (at, length) = (seconds("viewOffset"), seconds("duration"));
            // During a conversion the session describes the result, the original file is only in the library.
            let own = text(&m["ratingKey"]);
            let file = if m["TranscodeSession"].is_object() && !own.is_empty() && own.bytes().all(|b| b.is_ascii_digit()) {
                let v = get(&format!("/library/metadata/{own}"), &[]).await.unwrap_or_default();
                let files = v["MediaContainer"]["Metadata"][0]["Media"].as_array().cloned().unwrap_or_default();
                files.iter().find(|f| text(&f["id"]) == text(&m["Media"][0]["id"])).or(files.first()).cloned().unwrap_or_default()
            } else {
                Value::Null
            };
            out.push(Now {
                kind, ids: Ids::plex(&title["MediaContainer"]["Metadata"][0]), at: if length > 0 { at.min(length) } else { at }, length, paused: m["Player"]["state"] == "paused",
                session: format!("plex {} {own}", text(&m["sessionKey"])), how: stream(&m, &file), play: p,
            });
        }
        Ok(out)
    }

    async fn send(&self, method: Method, path: &str, query: &[(&str, String)]) -> Result<reqwest::Response> {
        let res = self.http.request(method, format!("{}{path}", self.url)).query(query).header("Accept", "application/json");
        let res = signed(res, &self.token).send().await.map_err(|e| e.without_url()).context("Plex does not answer")?;
        ensure!(res.status().is_success(), "Plex refused access (status {})", res.status().as_u16());
        Ok(res)
    }

    pub async fn libraries(&self) -> Result<Vec<Library>> {
        let v: Value = self.send(Method::GET, "/library/sections", &[]).await?.json().await.map_err(|e| e.without_url()).context("Plex returned an unknown answer")?;
        Ok(list(&v["MediaContainer"]["Directory"]).iter().filter_map(|d| {
            let kind = match d["type"].as_str()? { "movie" => Kind::Movie, "show" => Kind::Series, _ => return None };
            let key = text(&d["key"]);
            (!key.is_empty() && key.bytes().all(|b| b.is_ascii_digit())).then(|| Library { key, kind, title: text(&d["title"]) })
        }).collect())
    }

    /// All items of one kind: 1 movie, 2 series, 4 episode.
    async fn section(&self, key: &str, what: u8) -> Result<Vec<Value>> {
        let (mut out, mut total) = (vec![], None);
        for _ in 0..1000 {
            let query = [("type", what.to_string()), ("includeGuids", "1".into()), ("X-Plex-Container-Start", out.len().to_string()), ("X-Plex-Container-Size", "500".into())];
            let v: Value = self.send(Method::GET, &format!("/library/sections/{key}/all"), &query).await?.json().await.map_err(|e| e.without_url()).context("Plex returned an unknown answer")?;
            let c = &v["MediaContainer"];
            ensure!(c.is_object(), "Plex returned an unknown answer");
            total = c["totalSize"].as_i64().or(total);
            let page = list(&c["Metadata"]);
            out.extend(page.iter().cloned());
            if page.is_empty() || total.is_none_or(|t| out.len() as i64 >= t) {
                break;
            }
        }
        sync::complete(out.len(), total)?;
        Ok(out)
    }

    /// Movies, series and episodes from all libraries except the skipped ones.
    pub async fn items(&self, skip: &[String]) -> Result<Vec<Item>> {
        let mut out = vec![];
        for l in self.libraries().await?.into_iter().filter(|l| !skip.contains(&l.title)) {
            let make = |v: &Value| Item {
                kind: l.kind, key: text(&v["ratingKey"]), ids: Ids::plex(v), part: None, title: text(&v["title"]), guid: text(&v["guid"]),
                seen: v["viewCount"].as_i64().unwrap_or(0) > 0, seen_at: v["lastViewedAt"].as_i64(),
                // Half stars are odd numbers, Trakt knows 1 to 10.
                rating: v["userRating"].as_f64().map(|r| r.round() as i64).filter(|r| (1..=10).contains(r)),
            };
            if l.kind == Kind::Movie {
                out.extend(self.section(&l.key, 1).await?.iter().map(make));
                continue;
            }
            let shows: HashMap<String, Item> = self.section(&l.key, 2).await?.iter().map(make).map(|i| (i.key.clone(), i)).collect();
            for e in self.section(&l.key, 4).await? {
                let (Some(show), Some(season), Some(number)) = (shows.get(&text(&e["grandparentRatingKey"])), e["parentIndex"].as_i64(), e["index"].as_i64()) else { continue };
                out.push(Item { ids: show.ids.clone(), part: Some((season, number)), title: show.title.clone(), ..make(&e) });
            }
            // A watched series consists of episodes.
            out.extend(shows.into_values().map(|i| Item { seen: false, seen_at: None, ..i }));
        }
        out.retain(|i| !i.key.is_empty() && i.ids != Ids::default());
        Ok(out)
    }

    /// Movies and series of all libraries: the Plex number, the kind and the numbers of the title.
    pub async fn titles(&self) -> Result<Vec<(String, Kind, Ids)>> {
        let mut out = vec![];
        for l in self.libraries().await? {
            let what = if l.kind == Kind::Movie { 1 } else { 2 };
            out.extend(self.section(&l.key, what).await?.iter().map(|v| (text(&v["ratingKey"]), l.kind, Ids::plex(v))));
        }
        Ok(out)
    }

    /// The history of everyone on the server, the newest first, back to the given time. Who watched is not read.
    pub async fn plays(&self, since: i64) -> Result<Vec<Play>> {
        let (mut out, mut read) = (vec![], 0);
        for _ in 0..1000 {
            let query = [("sort", "viewedAt:desc".to_string()), ("X-Plex-Container-Start", read.to_string()), ("X-Plex-Container-Size", "500".into())];
            let v: Value = self.send(Method::GET, "/status/sessions/history/all", &query).await?.json().await.map_err(|e| e.without_url()).context("Plex returned an unknown answer")?;
            let c = &v["MediaContainer"];
            ensure!(c.is_object(), "Plex returned an unknown answer");
            let page = list(&c["Metadata"]);
            read += page.len();
            let before = out.len();
            out.extend(page.iter().filter_map(Play::from).filter(|p| p.at >= since));
            let older = page.iter().any(|m| m["viewedAt"].as_i64().is_some_and(|t| t < since));
            if page.is_empty() || older || (out.len() == before && since > 0) || c["totalSize"].as_i64().is_none_or(|t| read as i64 >= t) {
                break;
            }
        }
        Ok(out)
    }

    pub async fn mark(&self, key: &str) -> Result<()> {
        self.send(Method::GET, "/:/scrobble", &[("key", key.into()), ("identifier", "com.plexapp.plugins.library".into())]).await.map(|_| ())
    }

    pub async fn rate(&self, key: &str, rating: i64) -> Result<()> {
        self.send(Method::PUT, "/:/rate", &[("key", key.into()), ("identifier", "com.plexapp.plugins.library".into()), ("rating", rating.to_string())]).await.map(|_| ())
    }
}

impl App {
    /// Access to the account, needed only for the Watchlist.
    pub(crate) async fn plex_account(&self) -> Result<Option<String>> {
        self.store.json("plex_account").await
    }

    pub(crate) async fn plex_forget(&self) -> Result<()> {
        sqlx::query("DELETE FROM setting WHERE key = 'plex_account'").execute(&self.store.db).await?;
        Ok(())
    }

    async fn discover(&self, method: Method, path: &str, query: &[(&str, String)]) -> Result<reqwest::Response> {
        let token = self.plex_account().await?.context("The Watchlist needs you to sign in with Plex again")?;
        let id = self.plex_client().await?;
        let res = client(30)?.request(method, format!("{}{path}", self.plex.discover)).query(query).header("Accept", "application/json")
            .header("X-Plex-Product", "Ransackarr").header("X-Plex-Client-Identifier", id).header("X-Plex-Token", token)
            .send().await.map_err(|e| e.without_url()).context("The Plex Watchlist does not answer")?;
        ensure!(![401, 403].contains(&res.status().as_u16()), "The Watchlist needs you to sign in with Plex again");
        Ok(res)
    }

    /// The numbers of a title in the Plex catalogue. `None` if it cannot tell them right now.
    async fn plex_ids(&self, key: &str, known: &mut HashMap<String, Ids>) -> Result<Option<Ids>> {
        if let Some(i) = known.get(key) {
            return Ok(Some(i.clone()));
        }
        let res = self.discover(Method::GET, &format!("/library/metadata/{key}"), &[]).await?;
        if !res.status().is_success() {
            return Ok(None);
        }
        let v: Value = res.json().await.map_err(|e| e.without_url()).context("Plex returned an unknown answer")?;
        let ids = Ids::plex(&v["MediaContainer"]["Metadata"][0]);
        if ids != Ids::default() {
            known.insert(key.into(), ids.clone());
        }
        Ok(Some(ids))
    }

    /// The Watchlist from Plex, the newest first. The second value says whether it was loaded whole.
    pub(crate) async fn plex_wanted(&self) -> Result<(Vec<Wanted>, bool)> {
        let (mut raw, mut total) = (vec![], None);
        for _ in 0..200 {
            let query = [("includeCollections", "1".to_string()), ("includeExternalMedia", "1".into()), ("includeGuids", "1".into()), ("sort", "watchlistedAt:desc".into()),
                ("X-Plex-Container-Start", raw.len().to_string()), ("X-Plex-Container-Size", "50".into())];
            let res = self.discover(Method::GET, "/library/sections/watchlist/all", &query).await?;
            ensure!(res.status().is_success(), "The Plex Watchlist returned status {}", res.status().as_u16());
            let v: Value = res.json().await.map_err(|e| e.without_url()).context("Plex returned an unknown answer")?;
            let c = &v["MediaContainer"];
            ensure!(c.is_object(), "Plex returned an unknown answer");
            total = c["totalSize"].as_i64().or(total);
            let page = list(&c["Metadata"]);
            raw.extend(page.iter().cloned());
            if page.is_empty() || total.is_none_or(|t| raw.len() as i64 >= t) {
                break;
            }
        }
        let mut whole = total.is_none_or(|t| raw.len() as i64 >= t);
        let mut known: HashMap<String, Ids> = self.store.json("plex_ids").await?.unwrap_or_default();
        let (before, mut out) = (known.len(), vec![]);
        for m in &raw {
            let kind = match m["type"].as_str() { Some("movie") => Kind::Movie, Some("show") => Kind::Series, _ => continue };
            let key = text(&m["ratingKey"]);
            if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
                whole = false;
                continue;
            }
            let ids = match Ids::plex(m) { i if i != Ids::default() => Some(i), _ => self.plex_ids(&key, &mut known).await? };
            match ids {
                Some(ids) if ids != Ids::default() => out.push(Wanted { kind, ids, title: text(&m["title"]), year: m["year"].as_i64(), key }),
                _ => whole = false,
            }
        }
        if known.len() != before {
            self.store.set_json("plex_ids", &known).await?;
        }
        Ok((out, whole))
    }

    /// Finds a title in the catalogue by name. Only the same number confirms the match, not the name.
    pub(crate) async fn plex_lookup(&self, w: &Wanted) -> Result<Option<String>> {
        let (types, kind) = if w.kind == Kind::Movie { ("movies", "movie") } else { ("tv", "show") };
        let query = [("query", w.title.clone()), ("limit", "10".into()), ("searchTypes", types.into()), ("searchProviders", "discover".into()), ("includeMetadata", "1".into())];
        let res = self.discover(Method::GET, "/library/search", &query).await?;
        ensure!(res.status().is_success(), "The Plex Watchlist returned status {}", res.status().as_u16());
        let v: Value = res.json().await.map_err(|e| e.without_url()).context("Plex returned an unknown answer")?;
        let hits = list(&v["MediaContainer"]["SearchResults"]).iter().flat_map(|s| list(&s["SearchResult"])).map(|r| &r["Metadata"]);
        let near = |m: &&Value| m["type"] == kind && match (m["year"].as_i64(), w.year) { (Some(a), Some(b)) => (a - b).abs() <= 1, _ => true };
        let mut known = HashMap::new();
        for m in hits.filter(near).take(6) {
            let key = text(&m["ratingKey"]);
            if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
                continue;
            }
            if let Some(ids) = self.plex_ids(&key, &mut known).await?
                && ((ids.tmdb.is_some() && ids.tmdb == w.ids.tmdb) || (ids.imdb.is_some() && ids.imdb == w.ids.imdb) || (ids.tvdb.is_some() && ids.tvdb == w.ids.tvdb))
            {
                return Ok(Some(key));
            }
        }
        Ok(None)
    }

    pub(crate) async fn plex_want(&self, key: &str, add: bool) -> Result<()> {
        let path = if add { "/actions/addToWatchlist" } else { "/actions/removeFromWatchlist" };
        let res = self.discover(Method::PUT, path, &[("ratingKey", key.into())]).await?;
        ensure!(res.status().is_success(), "The Plex Watchlist returned status {}", res.status().as_u16());
        Ok(())
    }
}
