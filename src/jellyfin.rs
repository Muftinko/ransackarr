//! Jellyfin: signing in and refreshing the library after files change.
//!
//! It connects with an API key, with a name and a password, or with a code (Quick Connect). The password is not stored, only the access Jellyfin gives for it.

use crate::{settings::Settings, web::App};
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
        ensure!(!s.jellyfin_url.is_empty() && !s.jellyfin_key.is_empty(), "Jellyfin is not set up");
        let res = http()?.request(method, format!("{}{path}", s.jellyfin_url.trim_end_matches('/'))).header("Authorization", format!("MediaBrowser Token=\"{}\"", s.jellyfin_key))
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
}
