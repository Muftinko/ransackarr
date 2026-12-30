//! Jellyfin: signing in, refreshing the library after files change and what is watched there.
//!
//! It connects with an API key, with a name and a password, or with a code (Quick Connect). The password is not stored, only the access Jellyfin gives for it.

use crate::{plex::{Now, Play}, settings::Settings, sync::Ids, tmdb::Kind, tracker::time, watched::{Side, Stream}, web::App};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, Method, redirect::Policy};
use serde_json::{Value, json};
use std::time::Duration;

fn http() -> Result<Client> {
    // A redirect would turn a write into a read and the refresh would silently not happen.
    Ok(Client::builder().timeout(Duration::from_secs(15)).user_agent(crate::AGENT).redirect(Policy::none()).build()?)
}

fn address(url: &str) -> Result<String> {
    let url = url.trim().trim_end_matches('/');
    ensure!(reqwest::Url::parse(url).is_ok_and(|u| ["http", "https"].contains(&u.scheme()) && u.host().is_some()), "The Jellyfin address must start with http:// or https://");
    Ok(url.into())
}

impl App {
    /// A call before signing in, Jellyfin wants to know in it who is asking.
    async fn jellyfin_open(&self, url: &str, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let id = self.plex_client().await?;
        let who = format!("MediaBrowser Client=\"Ransackarr\", Device=\"Ransackarr\", DeviceId=\"{id}\", Version=\"{}\"", env!("CARGO_PKG_VERSION"));
        let req = http()?.request(method, format!("{url}{path}")).header("Authorization", who);
        let res = match body { Some(b) => req.json(&b), None => req }.send().await.map_err(|e| e.without_url()).context("Jellyfin does not answer")?;
        match res.status().as_u16() {
            200..=299 => res.json().await.map_err(|e| e.without_url()).context("Jellyfin returned an unknown answer"),
            300..=399 => bail!("Jellyfin redirects elsewhere, enter its final address"),
            401 | 403 if path.starts_with("/QuickConnect") => bail!("Quick Connect is turned off in Jellyfin"),
            400 | 401 | 403 => bail!("Jellyfin refused the sign-in"),
            503 => bail!("Jellyfin is still starting"),
            n => bail!("Jellyfin returned status {n}"),
        }
    }

    async fn jellyfin_save(&self, url: &str, v: &Value) -> Result<()> {
        // Only an administrator may refresh the library, otherwise the connection would look fine and do nothing.
        ensure!(v["User"]["Policy"]["IsAdministrator"] == true, "Sign in with an account that is an administrator in Jellyfin");
        let token = v["AccessToken"].as_str().filter(|t| !t.is_empty()).context("Jellyfin returned an unknown answer")?;
        let new = Settings::update(&self.store, json!({"jellyfin_url": url, "jellyfin_key": token})).await?;
        self.jellyfin_check(&new).await.map(|_| ())
    }

    pub async fn jellyfin_sign_in(&self, url: &str, who: Value) -> Result<()> {
        let url = address(url)?;
        let v = self.jellyfin_open(&url, Method::POST, "/Users/AuthenticateByName", Some(who)).await?;
        self.jellyfin_save(&url, &v).await
    }

    /// Starts a sign-in with a code and returns the code to confirm in Jellyfin.
    pub async fn jellyfin_code(&self, url: &str) -> Result<String> {
        let url = address(url)?;
        let v = self.jellyfin_open(&url, Method::POST, "/QuickConnect/Initiate", None).await?;
        let (Some(code), Some(secret)) = (v["Code"].as_str(), v["Secret"].as_str()) else { bail!("Jellyfin returned an unknown answer") };
        *self.quick.lock().await = Some((url, secret.into()));
        Ok(code.into())
    }

    pub async fn jellyfin_code_check(&self) -> Result<bool> {
        let mut quick = self.quick.lock().await;
        let (url, secret) = quick.clone().context("The sign-in has not started, try again")?;
        ensure!(secret.bytes().all(|b| b.is_ascii_alphanumeric()), "Jellyfin returned an unknown answer");
        let v = self.jellyfin_open(&url, Method::GET, &format!("/QuickConnect/Connect?secret={secret}"), None).await?;
        if v["Authenticated"] != true {
            return Ok(false);
        }
        *quick = None;
        let v = self.jellyfin_open(&url, Method::POST, "/Users/AuthenticateWithQuickConnect", Some(json!({"Secret": secret}))).await?;
        self.jellyfin_save(&url, &v).await?;
        Ok(true)
    }

    async fn jellyfin(&self, s: &Settings, method: Method, path: &str) -> Result<reqwest::Response> {
        self.jellyfin_in(s, method, path, 15).await
    }

    async fn jellyfin_in(&self, s: &Settings, method: Method, path: &str, seconds: u64) -> Result<reqwest::Response> {
        ensure!(!s.jellyfin_url.is_empty() && !s.jellyfin_key.is_empty(), "Jellyfin is not set up");
        let res = http()?.request(method, format!("{}{path}", s.jellyfin_url.trim_end_matches('/'))).timeout(Duration::from_secs(seconds)).header("Authorization", format!("MediaBrowser Token=\"{}\"", s.jellyfin_key))
            .send().await.map_err(|e| e.without_url()).context("Jellyfin does not answer")?;
        match res.status().as_u16() {
            200..=299 => Ok(res),
            300..=399 => bail!("Jellyfin redirects elsewhere, enter its final address"),
            401 | 403 => bail!("Jellyfin refused the API key"),
            503 => bail!("Jellyfin is still starting"),
            n => bail!("Jellyfin returned status {n}"),
        }
    }

    /// Checks the connection and returns the number of libraries.
    pub async fn jellyfin_check(&self, s: &Settings) -> Result<usize> {
        let v: Value = self.jellyfin(s, Method::GET, "/Library/VirtualFolders").await?.json().await.map_err(|e| e.without_url()).context("Jellyfin returned an unknown answer")?;
        Ok(v.as_array().context("Jellyfin returned an unknown answer")?.len())
    }

    /// Goes through all libraries. Refreshing one is not enough: it does not find a new file in a library that was empty until then.
    pub async fn jellyfin_refresh(&self, s: &Settings) -> Result<()> {
        if s.jellyfin_url.is_empty() || s.jellyfin_key.is_empty() {
            return Ok(());
        }
        self.jellyfin(s, Method::POST, "/Library/Refresh").await.map(|_| ())
    }

    async fn jellyfin_read(&self, s: &Settings, path: &str, seconds: u64) -> Result<Value> {
        self.jellyfin_in(s, Method::GET, path, seconds).await?.json().await.map_err(|e| e.without_url()).context("Jellyfin returned an unknown answer")
    }

    /// All movies and series with their numbers.
    pub(crate) async fn jellyfin_titles(&self, s: &Settings) -> Result<Vec<(String, Kind, Ids)>> {
        let v = self.jellyfin_read(s, "/Items?recursive=true&includeItemTypes=Movie,Series&fields=ProviderIds&enableImages=false", 60).await?;
        Ok(items(&v)?.iter().filter_map(title).collect())
    }

    /// Jellyfin keeps no history, only the last play of every item for each user. Those since the given time, the newest first.
    pub(crate) async fn jellyfin_plays(&self, s: &Settings, since: i64) -> Result<Vec<Play>> {
        const PAGE: usize = 500;
        let users = self.jellyfin_read(s, "/Users", 15).await?;
        let mut out = vec![];
        for user in users.as_array().context("Jellyfin returned an unknown answer")?.iter().filter_map(|u| id(&u["Id"])) {
            for page in 0..200 {
                let path = format!("/Items?userId={user}&recursive=true&includeItemTypes=Movie,Episode&sortBy=DatePlayed&sortOrder=Descending&enableImages=false&limit={PAGE}&startIndex={}", page * PAGE);
                let v = self.jellyfin_read(s, &path, 60).await?;
                let list = items(&v)?;
                // Items nobody played have no date and come last.
                let played = list.iter().map_while(|x| Some((x, when(&x["UserData"]["LastPlayedDate"]).filter(|at| *at >= since)?))).collect::<Vec<_>>();
                out.extend(played.iter().filter_map(|(x, at)| play(x, *at)));
                if played.len() < PAGE {
                    break;
                }
            }
        }
        Ok(out)
    }

    pub(crate) async fn jellyfin_now(&self, s: &Settings) -> Result<Vec<Now>> {
        let v = self.jellyfin_read(s, "/Sessions", 4).await?;
        let mut out: Vec<Now> = vec![];
        for x in v.as_array().context("Jellyfin returned an unknown answer")? {
            let (item, state) = (&x["NowPlayingItem"], &x["PlayState"]);
            let Some((item_id, own, part)) = parts(item) else { continue };
            let length = seconds(&item["RunTimeTicks"]);
            let at = seconds(&state["PositionTicks"]);
            let at = if length > 0 { at.min(length) } else { at };
            let play = Play { id: item_id, title: own.clone(), part, at: 0 };
            let (kind, ids) = if part.is_none() {
                (Kind::Movie, numbers(item))
            } else {
                // An episode does not carry the numbers of its series.
                let v = self.jellyfin_read(s, &format!("/Items?ids={own}&fields=ProviderIds"), 4).await?;
                (Kind::Series, items(&v)?.first().map(numbers).unwrap_or_default())
            };
            out.push(Now { session: format!("jellyfin {} {}", x["Id"].as_str().unwrap_or_default(), play.id), play, kind, ids, at, length, paused: state["IsPaused"] == true, how: stream(x) });
        }
        Ok(out)
    }
}

/// Jellyfin also says why it converts.
fn stream(session: &Value) -> Stream {
    let (item, t) = (&session["NowPlayingItem"], &session["TranscodingInfo"]);
    let all = item["MediaStreams"].as_array().map(Vec::as_slice).unwrap_or_default();
    let find = |kind: &str, index: &Value| all.iter().find(|x| x["Type"] == kind && x["Index"] == *index).or(all.iter().find(|x| x["Type"] == kind)).unwrap_or(&Value::Null);
    let (v, a) = (find("Video", &Value::Null), find("Audio", &session["PlayState"]["AudioStreamIndex"]));
    let rate: i64 = all.iter().filter(|x| x["Type"] == "Video" || x["Index"] == a["Index"]).filter_map(|x| x["BitRate"].as_i64()).sum();
    let source = Side::new(v["Width"].as_i64(), v["Height"].as_i64(), v["Codec"].as_str(), a["Codec"].as_str(), a["Channels"].as_i64(), Some(rate / 1000));
    if !t.is_object() || session["PlayState"]["PlayMethod"] != "Transcode" {
        return Stream { source, ..Stream::default() };
    }
    let reasons: Vec<String> = match &t["TranscodeReasons"] {
        Value::Array(l) => l.iter().filter_map(|r| r.as_str().map(String::from)).collect(),
        Value::String(s) => s.split(',').map(|r| r.trim().to_string()).filter(|r| !r.is_empty()).collect(),
        _ => vec![],
    };
    Stream {
        source, target: Some(Side::new(t["Width"].as_i64(), t["Height"].as_i64(), t["VideoCodec"].as_str(), t["AudioCodec"].as_str(), t["AudioChannels"].as_i64(), t["Bitrate"].as_i64().map(|b| b / 1000))),
        video: t["IsVideoDirect"] == false, audio: t["IsAudioDirect"] == false, subtitles: reasons.iter().any(|r| r == "SubtitleCodecNotSupported") && t["IsVideoDirect"] == false,
        hardware: t["HardwareAccelerationType"].as_str().is_some_and(|x| !["", "none"].contains(&x)), reasons,
    }
}

fn items(v: &Value) -> Result<&[Value]> {
    v["Items"].as_array().map(Vec::as_slice).context("Jellyfin returned an unknown answer")
}

/// The numbers go into addresses, nothing else than letters and digits may be in them.
fn id(v: &Value) -> Option<String> {
    v.as_str().filter(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')).map(String::from)
}

fn numbers(v: &Value) -> Ids {
    let get = |name: &str| v["ProviderIds"].as_object().and_then(|o| o.iter().find(|(k, _)| k.eq_ignore_ascii_case(name))).and_then(|(_, x)| x.as_str()).filter(|x| !x.is_empty());
    Ids { tmdb: get("tmdb").and_then(|x| x.parse().ok()), imdb: get("imdb").map(String::from), tvdb: get("tvdb").and_then(|x| x.parse().ok()) }
}

fn title(v: &Value) -> Option<(String, Kind, Ids)> {
    let kind = match v["Type"].as_str()? { "Movie" => Kind::Movie, "Series" => Kind::Series, _ => return None };
    Some((id(&v["Id"])?, kind, numbers(v)))
}

/// The number of the item, of the movie or series it belongs to, and the season with the episode.
type Parts = (String, String, Option<(i64, i64)>);

fn parts(v: &Value) -> Option<Parts> {
    let own = id(&v["Id"])?;
    match v["Type"].as_str()? {
        "Movie" => Some((own.clone(), own, None)),
        "Episode" => Some((own, id(&v["SeriesId"])?, Some((v["ParentIndexNumber"].as_i64()?, v["IndexNumber"].as_i64()?)))),
        _ => None,
    }
}

/// A title that was only opened for a moment is not a play. An unfinished one has a single record that moves with every continuation.
fn play(v: &Value, at: i64) -> Option<Play> {
    let (item, title, part) = parts(v)?;
    let done = v["UserData"]["Played"] == true;
    (done || v["UserData"]["PlaybackPositionTicks"].as_i64().unwrap_or(0) > 0)
        .then(|| Play { id: if done { format!("jellyfin:{item}:{at}") } else { unfinished(&item) }, title, part, at })
}

fn unfinished(item: &str) -> String {
    format!("jellyfin:{item}:part")
}

/// The record of the unfinished play that a newer play of the same item replaces.
pub(crate) fn replaced(play: &str) -> Option<String> {
    play.strip_prefix("jellyfin:")?.split(':').next().map(unfinished)
}

/// Jellyfin counts in tenths of a microsecond.
fn seconds(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0).max(0) / 10_000_000
}

/// The time is in UTC, with fractions of a second that vary in length.
fn when(v: &Value) -> Option<i64> {
    time::guess(v.as_str()?.get(..19)?, 0)
}
