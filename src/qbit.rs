//! qBittorrent: sending a torrent and the state of the queue.

use crate::prowlarr::Torrent;
use anyhow::{Context, Result, bail};
use reqwest::{
    Method, RequestBuilder,
    multipart::{Form, Part},
};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::{collections::HashSet, time::Duration};

pub struct Qbit {
    http: reqwest::Client,
    base: String,
    cookie: String,
    key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub hash: String,
    pub name: String,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub eta: i64,
    #[serde(default)]
    pub dlspeed: i64,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub ratio: f64,
    #[serde(default)]
    pub uploaded: i64,
    /// In seconds.
    #[serde(default)]
    pub seeding_time: i64,
    #[serde(default, skip_serializing)]
    pub save_path: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct File {
    /// The path from `save_path`.
    pub name: String,
    pub size: i64,
    pub progress: f64,
    #[serde(default)]
    pub priority: i64,
}

/// The end of the bencode value that starts at `i`.
fn bencode_end(b: &[u8], mut i: usize, depth: u8) -> Option<usize> {
    if depth > 64 {
        return None;
    }
    match *b.get(i)? {
        b'i' => Some(i + b[i..].iter().position(|c| *c == b'e')? + 1),
        b'l' | b'd' => {
            i += 1;
            while *b.get(i)? != b'e' {
                i = bencode_end(b, i, depth + 1)?;
            }
            Some(i + 1)
        }
        b'0'..=b'9' => {
            let colon = i + b[i..].iter().take(12).position(|c| *c == b':')?;
            let len: usize = std::str::from_utf8(&b[i..colon]).ok()?.parse().ok()?;
            let end = (colon + 1).checked_add(len)?;
            (end <= b.len()).then_some(end)
        }
        _ => None,
    }
}

/// The torrent hash (BitTorrent v1), by which a download is recognised even after renaming.
pub fn info_hash(torrent: &Torrent) -> Option<String> {
    match torrent {
        Torrent::Magnet(url) => {
            let lower = url.to_lowercase();
            let hash: String = lower.split("btih:").nth(1)?.chars().take_while(char::is_ascii_alphanumeric).collect();
            (hash.len() == 40 && hash.chars().all(|c| c.is_ascii_hexdigit())).then_some(hash)
        }
        Torrent::File(b) => {
            if b.first() != Some(&b'd') {
                return None;
            }
            let mut i = 1;
            while *b.get(i)? != b'e' {
                let value = bencode_end(b, i, 0)?;
                let end = bencode_end(b, value, 0)?;
                if &b[i..value] == b"4:info" {
                    return Some(Sha1::digest(&b[value..end]).iter().map(|x| format!("{x:02x}")).collect());
                }
                i = end;
            }
            None
        }
    }
}

impl Qbit {
    /// Signing in with an API key, supported by qBittorrent since version 5.2.
    pub fn with_key(base: &str, key: &str) -> Result<Self> {
        if key.trim().is_empty() {
            bail!("The qBittorrent API key is missing");
        }
        Ok(Self { key: key.trim().into(), ..Self::new(base)? })
    }

    fn new(base: &str) -> Result<Self> {
        let base = base.trim().trim_end_matches('/').to_string();
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            bail!("The qBittorrent address must start with http:// or https://");
        }
        let http = reqwest::Client::builder().timeout(Duration::from_secs(20)).redirect(reqwest::redirect::Policy::none()).build()?;
        Ok(Self { http, base, cookie: String::new(), key: String::new() })
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let req = self.http.request(method, format!("{}{path}", self.base)).header("Referer", &self.base);
        match (&self.key, &self.cookie) {
            (key, _) if !key.is_empty() => req.bearer_auth(key),
            (_, cookie) if !cookie.is_empty() => req.header("Cookie", cookie),
            _ => req,
        }
    }

    pub async fn login(base: &str, user: &str, password: &str) -> Result<Self> {
        let mut me = Self::new(base)?;
        // An empty name means that qBittorrent lets this address in without a password.
        if !user.is_empty() {
            let res = me.http.post(format!("{}/api/v2/auth/login", me.base)).header("Referer", &me.base)
                .form(&[("username", user), ("password", password)]).send().await.map_err(|e| e.without_url()).context("qBittorrent does not answer")?;
            let ok = res.status().is_success();
            let cookies: Vec<String> = res.headers().get_all("set-cookie").iter()
                .filter_map(|c| c.to_str().ok()?.split(';').next().map(String::from)).collect();
            if !ok || cookies.is_empty() {
                bail!("qBittorrent refused the sign-in");
            }
            me.cookie = cookies.join("; ");
        }
        Ok(me)
    }

    pub async fn version(&self) -> Result<String> {
        let res = self.request(Method::GET, "/api/v2/app/version").send().await.map_err(|e| e.without_url()).context("qBittorrent does not answer")?;
        if !res.status().is_success() {
            let what = if self.key.is_empty() { "requires a sign-in" } else { "refused the API key" };
            bail!("qBittorrent {what} (stav {})", res.status().as_u16());
        }
        Ok(res.text().await?)
    }

    pub async fn add(&self, torrent: Torrent, category: &str) -> Result<()> {
        let form = Form::new().text("category", category.to_string());
        let form = match torrent {
            Torrent::Magnet(url) => form.text("urls", url),
            Torrent::File(b) => form.part("torrents", Part::bytes(b).file_name("ransackarr.torrent").mime_str("application/x-bittorrent")?),
        };
        let res = self.request(Method::POST, "/api/v2/torrents/add")
            .multipart(form).send().await.map_err(|e| e.without_url()).context("qBittorrent does not answer")?;
        let status = res.status();
        if !status.is_success() || res.text().await?.starts_with("Fails") {
            bail!("qBittorrent did not accept the torrent (status {})", status.as_u16());
        }
        Ok(())
    }

    /// The torrent may have only changed its category, so it is looked for among all of them.
    pub async fn exists(&self, hash: &str) -> Result<bool> {
        let res = self.request(Method::GET, "/api/v2/torrents/info").query(&[("hashes", hash)]).send().await.map_err(|e| e.without_url()).context("qBittorrent does not answer")?;
        if !res.status().is_success() {
            bail!("qBittorrent returned status {}", res.status().as_u16());
        }
        Ok(res.json::<Vec<Item>>().await?.iter().any(|i| i.hash.eq_ignore_ascii_case(hash)))
    }

    /// Deletes the torrent together with the downloaded files.
    pub async fn delete(&self, hash: &str) -> Result<()> {
        let res = self.request(Method::POST, "/api/v2/torrents/delete").form(&[("hashes", hash), ("deleteFiles", "true")])
            .send().await.map_err(|e| e.without_url()).context("qBittorrent does not answer")?;
        if !res.status().is_success() {
            bail!("stav {}", res.status().as_u16());
        }
        Ok(())
    }

    pub async fn files(&self, hash: &str) -> Result<Vec<File>> {
        let res = self.request(Method::GET, "/api/v2/torrents/files").query(&[("hash", hash)]).send().await.map_err(|e| e.without_url()).context("qBittorrent does not answer")?;
        if !res.status().is_success() {
            bail!("qBittorrent did not return the files (status {})", res.status().as_u16());
        }
        Ok(res.json().await?)
    }

    pub async fn list(&self, category: &str) -> Result<Vec<Item>> {
        let res = self.request(Method::GET, "/api/v2/torrents/info")
            .query(&[("category", category)]).send().await.map_err(|e| e.without_url()).context("qBittorrent does not answer")?;
        if !res.status().is_success() {
            bail!("qBittorrent returned status {}", res.status().as_u16());
        }
        Ok(res.json().await?)
    }

    async fn post(&self, path: &str, form: &[(&str, &str)], what: &str) -> Result<()> {
        let status = self.request(Method::POST, path).form(form).send().await.map_err(|e| e.without_url()).context("qBittorrent does not answer")?.status();
        if !status.is_success() {
            bail!("qBittorrent {what} (stav {})", status.as_u16());
        }
        Ok(())
    }

    /// Moves our own torrents to another category and removes the original one when empty. Foreign ones stay in it.
    pub async fn move_category(&self, from: &str, to: &str, own: &HashSet<String>) -> Result<()> {
        let res = self.request(Method::GET, "/api/v2/torrents/categories").send().await.map_err(|e| e.without_url()).context("qBittorrent does not answer")?;
        if !res.status().is_success() {
            bail!("qBittorrent did not return the categories (status {})", res.status().as_u16());
        }
        let known: serde_json::Value = res.json().await?;
        if known.get(to).is_none() {
            // The same folder, so that qBittorrent does not move the files needlessly.
            let path = known[from]["savePath"].as_str().unwrap_or_default();
            self.post("/api/v2/torrents/createCategory", &[("category", to), ("savePath", path)], "did not create the category").await?;
        }
        let hashes: Vec<String> = self.list(from).await?.into_iter().map(|i| i.hash).filter(|h| own.contains(&h.to_lowercase())).collect();
        if !hashes.is_empty() {
            self.post("/api/v2/torrents/setCategory", &[("hashes", &hashes.join("|")), ("category", to)], "torrenty nepresunul").await?;
        }
        if known.get(from).is_some() && self.list(from).await?.is_empty() {
            self.post("/api/v2/torrents/removeCategories", &[("categories", from)], "did not remove the old category").await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn torrent_hash() {
        let info = b"d4:name4:testi1ei2ee";
        // The key "info" inside the value of another field must not be mistaken for the real one.
        let file = [b"d7:comment6:4:info4:info".as_slice(), b"d4:name4:teste", b"e"].concat();
        let want: String = Sha1::digest(b"d4:name4:teste").iter().map(|x| format!("{x:02x}")).collect();
        assert_eq!(info_hash(&Torrent::File(file)), Some(want));
        let hash = "a".repeat(40);
        assert_eq!(info_hash(&Torrent::Magnet(format!("magnet:?xt=urn:btih:{}&dn=x", hash.to_uppercase()))), Some(hash));
        for bad in [&b""[..], b"d", b"<html>", b"d4:info", b"d99999999999:a", b"d4:infod", info] {
            assert_eq!(info_hash(&Torrent::File(bad.to_vec())), None);
        }
        assert_eq!(info_hash(&Torrent::File([b"d".to_vec(), vec![b'l'; 100_000]].concat())), None);
    }
}
