//! The Trakt account: signing in with a code, renewing the access and API calls.

use crate::{settings::{Note, Settings}, tracker::time, web::App};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

struct Pending {
    client: String,
    code: String,
    until: Instant,
}

/// The service addresses and the sign-in in progress.
pub struct Login {
    auth: String,
    api: String,
    pending: Mutex<Option<Pending>>,
    /// The refresh key is valid only once, so only one job at a time renews the access.
    renew: Mutex<()>,
    /// At most one synchronisation runs.
    pub(crate) busy: Mutex<()>,
    pub(crate) preview: Mutex<Option<crate::sync::Report>>,
}

impl Login {
    pub fn new(auth: &str, api: &str) -> Self {
        Self { auth: auth.trim_end_matches('/').into(), api: api.trim_end_matches('/').into(), pending: Mutex::default(), renew: Mutex::default(), busy: Mutex::default(), preview: Mutex::default() }
    }
}

/// The stored access. Only the name goes to the interface.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Account {
    /// The Client ID the access was issued for.
    client: String,
    access: String,
    refresh: String,
    expires: i64,
    pub name: String,
    /// Trakt revoked the access, a new sign-in is needed.
    #[serde(default)]
    pub lost: bool,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    refresh_token: String,
    expires_in: i64,
}

fn http() -> Result<Client> {
    Ok(Client::builder().timeout(Duration::from_secs(60)).user_agent(crate::AGENT).redirect(reqwest::redirect::Policy::none()).build()?)
}

/// A connection with a signed-in account.
pub(crate) struct Trakt {
    http: Client,
    api: String,
    client: String,
    access: String,
    last_write: Mutex<Option<Instant>>,
}

impl Trakt {
    async fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<reqwest::Response> {
        let write = body.is_some();
        for again in [true, false] {
            if write {
                // Trakt allows one write per second.
                let mut last = self.last_write.lock().await;
                if let Some(rest) = last.and_then(|t| Duration::from_millis(1100).checked_sub(t.elapsed())) {
                    tokio::time::sleep(rest).await;
                }
                *last = Some(Instant::now());
            }
            let mut req = self.http.request(method.clone(), format!("{}/{path}", self.api)).header("trakt-api-version", "2").header("trakt-api-key", &self.client).bearer_auth(&self.access);
            if let Some(b) = body {
                req = req.json(b);
            }
            let res = req.send().await.map_err(|e| e.without_url()).context("Trakt does not answer")?;
            match res.status().as_u16() {
                200 | 201 | 204 => return Ok(res),
                429 if again => {
                    let wait = res.headers().get("retry-after").and_then(|h| h.to_str().ok()?.parse::<u64>().ok()).unwrap_or(10);
                    ensure!(wait <= 60, "Trakt is overloaded, try again later");
                    tokio::time::sleep(Duration::from_secs(wait.max(1))).await;
                }
                401 => bail!("Trakt revoked the access, sign in again"),
                403 => bail!("Trakt refused the Client ID"),
                420 => bail!("The Trakt account has reached its item limit"),
                423 => bail!("The Trakt account is locked"),
                429 => bail!("Trakt is overloaded, try again later"),
                n => bail!("Trakt returned status {n}"),
            }
        }
        bail!("Trakt is overloaded, try again later")
    }

    pub async fn get(&self, path: &str) -> Result<Value> {
        self.call(Method::GET, path, None).await?.json().await.map_err(|e| e.without_url()).context("Trakt returned an unknown answer")
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.call(Method::POST, path, Some(body)).await?.json().await.map_err(|e| e.without_url()).context("Trakt returned an unknown answer")
    }

    /// All pages of a list. `query` is for example `extended=progress&`.
    pub async fn all(&self, path: &str, query: &str, limit: usize) -> Result<Vec<Value>> {
        let mut out = vec![];
        for page in 1..=500 {
            let res = self.call(Method::GET, &format!("{path}?{query}page={page}&limit={limit}"), None).await?;
            let pages = res.headers().get("x-pagination-page-count").and_then(|h| h.to_str().ok()?.parse::<usize>().ok());
            let body: Value = res.json().await.map_err(|e| e.without_url()).context("Trakt returned an unknown answer")?;
            let Value::Array(list) = body else { bail!("Trakt returned an unknown answer") };
            let empty = list.is_empty();
            out.extend(list);
            // Without the page data everything came at once.
            if empty || pages.is_none_or(|n| page >= n) {
                return Ok(out);
            }
        }
        bail!("Trakt returned an unknown answer")
    }
}

impl App {
    /// The account that belongs to the Client ID set right now.
    pub(crate) async fn trakt_account(&self, s: &Settings) -> Result<Option<Account>> {
        Ok(self.store.json::<Account>("trakt").await?.filter(|a| a.client == s.trakt_id))
    }

    /// Asks for a code that the user enters on the Trakt page.
    pub async fn trakt_login(&self) -> Result<Value> {
        let s = Settings::load(&self.store).await?;
        ensure!(!s.trakt_id.is_empty(), "The Trakt Client ID is missing");
        let res = http()?.post(format!("{}/oauth/device/code", self.trakt.auth)).json(&json!({"client_id": s.trakt_id})).send().await.map_err(|e| e.without_url()).context("Trakt does not answer")?;
        match res.status().as_u16() {
            200 => {}
            400 | 401 | 403 | 404 => bail!("Trakt refused the Client ID"),
            n => bail!("Trakt returned status {n}"),
        }
        let v: Value = res.json().await.map_err(|e| e.without_url()).context("Trakt returned an unknown answer")?;
        let (Some(device), Some(user), Some(ends)) = (v["device_code"].as_str(), v["user_code"].as_str(), v["expires_in"].as_u64()) else { bail!("Trakt returned an unknown answer") };
        // Only a link that really leads to Trakt goes to the interface.
        let url = v["verification_url"].as_str().and_then(|u| reqwest::Url::parse(u).ok())
            .filter(|u| u.scheme() == "https" && u.host_str().is_some_and(|h| h == "trakt.tv" || h.ends_with(".trakt.tv")))
            .map_or("https://trakt.tv/activate".to_string(), String::from);
        *self.trakt.pending.lock().await = Some(Pending { client: s.trakt_id, code: device.into(), until: Instant::now() + Duration::from_secs(ends.min(3600)) });
        Ok(json!({"code": user, "url": url, "interval": v["interval"].as_u64().unwrap_or(5).clamp(1, 60)}))
    }

    /// Finds out whether the user has entered the code already.
    pub async fn trakt_check(&self) -> Result<Value> {
        let mut pending = self.trakt.pending.lock().await;
        let Some(p) = pending.as_ref() else { bail!("The sign-in has not started, try again") };
        if p.until < Instant::now() {
            *pending = None;
            bail!("The sign-in has expired, try again");
        }
        let res = http()?.post(format!("{}/oauth/device/token", self.trakt.auth)).json(&json!({"code": p.code, "client_id": p.client})).send().await.map_err(|e| e.without_url()).context("Trakt does not answer")?;
        match res.status().as_u16() {
            200 => {}
            400 | 429 => return Ok(json!({"state": "waiting"})),
            n => {
                *pending = None;
                match n {
                    418 => bail!("You declined the sign-in on Trakt"),
                    404 | 409 | 410 => bail!("The sign-in has expired, try again"),
                    n => bail!("Trakt returned status {n}"),
                }
            }
        }
        let t: Token = res.json().await.map_err(|e| e.without_url()).context("Trakt returned an unknown answer")?;
        let mut account = Account { client: p.client.clone(), access: t.access_token, refresh: t.refresh_token, expires: time::now() + t.expires_in, name: String::new(), lost: false };
        *pending = None;
        // Store first: the code cannot be used twice.
        self.store.set_json("trakt", &account).await?;
        let who = self.open_trakt(&account)?.get("users/settings").await?;
        let name = who["user"]["username"].as_str().unwrap_or("Trakt").to_string();
        // Another account has other contents, the common ground starts over.
        if self.store.json::<String>("trakt_owner").await?.is_some_and(|old| old != name) {
            sqlx::query("DELETE FROM synced").execute(&self.store.db).await?;
        }
        self.store.set_json("trakt_owner", &name).await?;
        account.name = name.clone();
        self.store.set_json("trakt", &account).await?;
        Ok(json!({"state": "done", "name": name}))
    }

    pub async fn trakt_off(&self) -> Result<()> {
        sqlx::query("DELETE FROM setting WHERE key = 'trakt'").execute(&self.store.db).await?;
        self.sync_stop().await
    }

    fn open_trakt(&self, a: &Account) -> Result<Trakt> {
        Ok(Trakt { http: http()?, api: self.trakt.api.clone(), client: a.client.clone(), access: a.access.clone(), last_write: Mutex::default() })
    }

    /// A connection to the account. The access is valid for a week and is renewed a day ahead.
    pub(crate) async fn trakt(&self, s: &Settings) -> Result<Trakt> {
        let _one = self.trakt.renew.lock().await;
        let mut a = self.trakt_account(s).await?.context("Trakt is not connected")?;
        ensure!(!a.lost, "Trakt revoked the access, sign in again");
        if a.expires < time::now() + 86400 {
            let body = json!({"refresh_token": a.refresh, "client_id": a.client, "grant_type": "refresh_token", "redirect_uri": "urn:ietf:wg:oauth:2.0:oob"});
            let res = http()?.post(format!("{}/oauth/token", self.trakt.auth)).json(&body).send().await;
            match res {
                Ok(r) if r.status() == StatusCode::OK => {
                    let t: Token = r.json().await.map_err(|e| e.without_url()).context("Trakt returned an unknown answer")?;
                    (a.access, a.refresh, a.expires) = (t.access_token, t.refresh_token, time::now() + t.expires_in);
                    self.store.set_json("trakt", &a).await?;
                }
                Ok(r) if [400, 401].contains(&r.status().as_u16()) => {
                    a.lost = true;
                    self.store.set_json("trakt", &a).await?;
                    self.tell(s, Note::Trouble, "Trakt revoked the access, sign in again").await;
                    bail!("Trakt revoked the access, sign in again");
                }
                // An outage does not matter while the old access is still valid.
                _ => ensure!(a.expires > time::now(), "Trakt does not answer"),
            }
        }
        self.open_trakt(&a)
    }
}
