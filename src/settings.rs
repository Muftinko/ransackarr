//! Settings stored in the database. Passwords are never sent to the interface.

use crate::{names, profile::Rule, store::Store};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A kind of notification, each can be turned off.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Note {
    Grab,
    Done,
    Trouble,
    Space,
    Version,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Regularly goes through the latest releases.
    pub automation: bool,
    /// The interface language, a code from `lang`. An empty one is set by the browser when first opened.
    pub language: String,
    /// The API Read Access Token. An empty one means the file from the container is used.
    pub tmdb_token: String,
    /// The introduction was finished or skipped.
    pub welcomed: bool,
    /// Regularly searches for missing titles.
    pub auto_missing: bool,
    pub upgrades: bool,
    /// Search through Prowlarr too, if it is set up.
    pub use_prowlarr: bool,
    pub prowlarr_url: String,
    pub prowlarr_api_key: String,
    pub min_seeders: i64,
    pub max_movie_gb: f64,
    pub max_episode_gb: f64,
    pub preferred: Vec<String>,
    /// Codes of the audio languages, the most wanted first.
    pub audio: Vec<String>,
    /// Extra points by words, language, codec and HDR.
    pub rules: Vec<Rule>,
    /// How many hours from the release to wait for a better version, 0 means right away.
    pub delay_hours: f64,
    /// The Trakt Client ID for import lists.
    pub trakt_id: String,
    pub banned: Vec<String>,
    /// The proxy for trackers that have it turned on. It can contain a password.
    pub proxy_url: String,
    pub flaresolverr_url: String,
    /// Which torrent client is used, `torrent::KINDS`. The `qbit_` fields apply to all of them.
    pub torrent_client: String,
    /// What the client calls the folder that Ransackarr has as `/downloads`.
    pub torrent_path: String,
    pub qbit_url: String,
    /// `key` (API key) or `password` (name and password).
    pub qbit_auth: String,
    pub qbit_api_key: String,
    pub qbit_user: String,
    pub qbit_password: String,
    pub qbit_category: String,
    pub discord_webhook: String,
    pub telegram_token: String,
    /// The number of the chat the bot writes to.
    pub telegram_chat: String,
    /// The address with the topic. Whoever knows it can read it, so it counts as a secret.
    pub ntfy_url: String,
    pub ntfy_token: String,
    pub mail_host: String,
    pub mail_port: u16,
    /// `starttls`, `tls` or `none`.
    pub mail_security: String,
    pub mail_user: String,
    pub mail_password: String,
    pub mail_from: String,
    /// One or more addresses separated by commas.
    pub mail_to: String,
    /// What is sent.
    pub tell_grab: bool,
    pub tell_done: bool,
    pub tell_trouble: bool,
    pub tell_space: bool,
    pub tell_version: bool,
    /// Store finished files in the library.
    pub import_files: bool,
    pub rename: bool,
    pub movie_pattern: String,
    pub episode_pattern: String,
    /// After how many days the trash is emptied, 0 means never.
    pub trash_days: i64,
    /// The default choice: let the torrent seed, or delete it with its files after storing.
    pub seed: bool,
    /// Automatically delete seeding torrents once they reach their ratio or time goal.
    pub seed_auto_stop: bool,
    /// Default target ratio for seeding (0 means no goal). Overridden by tracker settings.
    pub seed_ratio: f64,
    /// Default target seeding duration in hours (0 means no goal). Overridden by tracker settings.
    pub seed_hours: f64,
    pub plex_url: String,
    pub plex_token: String,
    /// The server name from signing in with a Plex account.
    pub plex_name: String,
    pub jellyfin_url: String,
    pub jellyfin_key: String,
    /// Brings Plex and Trakt into line every hour.
    /// Reads from Plex when titles were watched.
    pub watched: bool,
    /// After how many months without watching a title is suggested for cleaning up.
    pub idle_months: i64,
    pub sync_on: bool,
    pub sync_watched: bool,
    pub sync_ratings: bool,
    pub sync_watchlist: bool,
    /// Plex libraries to skip.
    pub sync_skip: Vec<String>,
    /// After how many days the database is backed up, 0 means never.
    pub backup_days: i64,
    /// How many automatic backups are kept.
    pub backup_keep: i64,
    /// The folder for the second copy of the backups. An empty one turns it off.
    pub backup_copy: String,
    /// Below this limit of free space automation does not download, 0 means no guarding.
    pub min_free_gb: f64,
    /// Asks once a day whether a new version is out.
    pub update_check: bool,
    /// The repository with the versions. Only for those who build their own, it is not in the interface.
    pub update_url: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            automation: false,
            language: String::new(),
            tmdb_token: String::new(),
            welcomed: false,
            auto_missing: false,
            upgrades: false,
            use_prowlarr: true,
            prowlarr_url: String::new(),
            prowlarr_api_key: String::new(),
            min_seeders: 1,
            max_movie_gb: 60.0,
            max_episode_gb: 15.0,
            preferred: vec![],
            audio: vec!["en".into()],
            rules: vec![],
            delay_hours: 0.0,
            trakt_id: String::new(),
            banned: vec![],
            proxy_url: String::new(),
            flaresolverr_url: String::new(),
            torrent_client: "qbittorrent".into(),
            torrent_path: "/downloads".into(),
            qbit_url: String::new(),
            qbit_auth: "key".into(),
            qbit_api_key: String::new(),
            qbit_user: String::new(),
            qbit_password: String::new(),
            qbit_category: "ransackarr".into(),
            discord_webhook: String::new(),
            telegram_token: String::new(),
            telegram_chat: String::new(),
            ntfy_url: String::new(),
            ntfy_token: String::new(),
            mail_host: String::new(),
            mail_port: 587,
            mail_security: "starttls".into(),
            mail_user: String::new(),
            mail_password: String::new(),
            mail_from: String::new(),
            mail_to: String::new(),
            tell_grab: true,
            tell_done: true,
            tell_trouble: true,
            tell_space: true,
            tell_version: true,
            import_files: false,
            rename: false,
            movie_pattern: names::MOVIE.into(),
            episode_pattern: names::EPISODE.into(),
            trash_days: 30,
            seed: true,
            seed_auto_stop: false,
            seed_ratio: 0.0,
            seed_hours: 0.0,
            plex_url: String::new(),
            plex_token: String::new(),
            plex_name: String::new(),
            jellyfin_url: String::new(),
            jellyfin_key: String::new(),
            watched: true,
            idle_months: 6,
            sync_on: false,
            sync_watched: true,
            sync_ratings: true,
            sync_watchlist: true,
            sync_skip: vec![],
            backup_days: 1,
            backup_keep: 7,
            backup_copy: String::new(),
            min_free_gb: 50.0,
            update_check: true,
            update_url: crate::health::REPO.into(),
        }
    }
}

const SECRETS: [&str; 13] = ["tmdb_token", "jellyfin_key", "trakt_id", "proxy_url", "prowlarr_api_key", "plex_token", "qbit_api_key", "qbit_password", "discord_webhook", "telegram_token", "ntfy_url", "ntfy_token", "mail_password"];

impl Settings {
    /// Whether this kind of notification is turned on.
    pub fn tells(&self, note: Note) -> bool {
        match note {
            Note::Grab => self.tell_grab,
            Note::Done => self.tell_done,
            Note::Trouble => self.tell_trouble,
            Note::Space => self.tell_space,
            Note::Version => self.tell_version,
        }
    }

    /// The interface language. English until one is chosen.
    pub fn lang(&self) -> &str {
        if self.language.is_empty() { "en" } else { &self.language }
    }

    pub async fn load(store: &Store) -> Result<Self> {
        let raw: Option<String> = sqlx::query_scalar("SELECT value FROM setting WHERE key = 'settings'").fetch_optional(&store.db).await?;
        let Some(raw) = raw else { return Ok(Self::default()) };
        let mut v: Value = serde_json::from_str(&raw)?;
        // Up to version 0.5.1 there was one switch for both.
        if v.get("auto_missing").is_none() {
            v["auto_missing"] = json!(v["automation"] == true);
        }
        // Up to version 1.0.0 the address had to be entered, an empty one turned the check off.
        if v["update_url"].as_str().is_none_or(str::is_empty) {
            v["update_url"] = json!(crate::health::REPO);
        }
        // Whoever used the app before the introduction existed does not need it.
        if v.get("welcomed").is_none() {
            v["welcomed"] = json!(true);
        }
        Ok(serde_json::from_value(v)?)
    }

    /// The version for the interface: instead of a secret only whether it is filled in.
    pub fn public(&self) -> Value {
        let mut v = json!(self);
        for key in SECRETS {
            v[key] = json!(v[key].as_str().is_some_and(|s| !s.is_empty()));
        }
        v
    }

    /// Changes only the fields that were sent.
    pub async fn update(store: &Store, patch: Value) -> Result<Self> {
        let old = Self::load(store).await?;
        let mut all = json!(old);
        let Some(patch) = patch.as_object() else { bail!("Invalid settings") };
        for (key, value) in patch {
            if all.get(key).is_none() {
                bail!("Unknown setting {key}");
            }
            all[key.as_str()] = value.clone();
        }
        let Ok(mut new) = serde_json::from_value::<Self>(all) else { bail!("Invalid setting value") };
        for list in [&mut new.preferred, &mut new.banned] {
            list.retain(|w| !w.trim().is_empty());
        }
        new.audio.retain(|a| !a.is_empty());
        let mut seen = std::collections::HashSet::new();
        new.audio.retain(|a| seen.insert(a.clone()));
        if new.audio.is_empty() || !new.audio.iter().all(|a| crate::parser::LANGUAGES.iter().any(|l| l.0 == a)) {
            bail!("Choose at least one known audio language");
        }
        if new.min_seeders < 0 || !(1..=120).contains(&new.idle_months) || !(0..=3650).contains(&new.trash_days) || new.max_movie_gb < 0.0 || new.max_episode_gb < 0.0 || !(0.0..=100_000.0).contains(&new.min_free_gb)
            || !new.seed_ratio.is_finite() || !(0.0..=1000.0).contains(&new.seed_ratio)
            || !new.seed_hours.is_finite() || !(0.0..=87_600.0).contains(&new.seed_hours)
        {
            bail!("The value must not be negative or too large");
        }
        if !(0.0..=720.0).contains(&new.delay_hours) {
            bail!("The delay must be 0 to 720 hours");
        }
        if !(0..=30).contains(&new.backup_days) || !(1..=100).contains(&new.backup_keep) {
            bail!("A backup can run every 0 to 30 days and 1 to 100 can be kept");
        }
        // Only a new value is checked, an unavailable disk must not block the other settings.
        if new.backup_copy.trim() != old.backup_copy && !new.backup_copy.trim().is_empty() {
            let own = crate::backup::dir(&store.db).await.ok();
            new.backup_copy = crate::backup::check_copy(new.backup_copy.trim(), own.as_deref())?;
        } else {
            new.backup_copy = new.backup_copy.trim().into();
        }
        crate::health::tags_url(&new.update_url)?;
        new.tmdb_token = new.tmdb_token.trim().into();
        if !new.language.is_empty() && !crate::lang::known(&new.language) {
            bail!("Unknown language");
        }
        names::check(&new.movie_pattern, true)?;
        names::check(&new.episode_pattern, false)?;
        if new.rules.len() > 100 {
            bail!("There can be at most 100 rules");
        }
        for r in &new.rules {
            r.check()?;
        }
        if !["key", "password"].contains(&new.qbit_auth.as_str()) {
            bail!("Unknown way to sign in to qBittorrent");
        }
        if !crate::torrent::KINDS.iter().any(|k| k.0 == new.torrent_client) {
            bail!("Unknown torrent client");
        }
        new.torrent_path = new.torrent_path.trim().into();
        if new.torrent_path.is_empty() {
            bail!("The folder the torrent client saves to is missing");
        }
        // A stored secret must not go to another address than the one it was entered for.
        if new.qbit_url.trim_end_matches('/') != old.qbit_url.trim_end_matches('/') || new.torrent_client != old.torrent_client {
            for (key, secret) in [("qbit_api_key", &mut new.qbit_api_key), ("qbit_password", &mut new.qbit_password)] {
                if patch.get(key).is_none() {
                    secret.clear();
                }
            }
        }
        if new.prowlarr_url.trim_end_matches('/') != old.prowlarr_url.trim_end_matches('/') && patch.get("prowlarr_api_key").is_none() {
            new.prowlarr_api_key.clear();
        }
        new.jellyfin_url = new.jellyfin_url.trim().into();
        if new.jellyfin_url.trim_end_matches('/') != old.jellyfin_url.trim_end_matches('/') && patch.get("jellyfin_key").is_none() {
            new.jellyfin_key.clear();
        }
        // FlareSolverr also gets the proxy address, which can contain a password.
        if new.flaresolverr_url.trim_end_matches('/') != old.flaresolverr_url.trim_end_matches('/') && !new.flaresolverr_url.is_empty() && patch.get("proxy_url").is_none()
            && reqwest::Url::parse(&new.proxy_url).is_ok_and(|u| u.password().is_some())
        {
            bail!("When changing the FlareSolverr address, enter the proxy again too, it contains a password");
        }
        let scheme = |u: &str| reqwest::Url::parse(u).ok().filter(|u| u.host().is_some()).map(|u| u.scheme().to_string());
        if !new.proxy_url.is_empty() && !scheme(&new.proxy_url).is_some_and(|s| ["http", "https", "socks5", "socks5h"].contains(&s.as_str())) {
            bail!("The proxy address must start with http://, https://, socks5:// or socks5h://");
        }
        if !new.flaresolverr_url.is_empty() && !scheme(&new.flaresolverr_url).is_some_and(|s| ["http", "https"].contains(&s.as_str())) {
            bail!("The FlareSolverr address must start with http:// or https://");
        }
        if !new.jellyfin_url.is_empty() && !scheme(&new.jellyfin_url).is_some_and(|s| ["http", "https"].contains(&s.as_str())) {
            bail!("The Jellyfin address must start with http:// or https://");
        }
        if !new.prowlarr_url.is_empty() && !reqwest::Url::parse(&new.prowlarr_url).is_ok_and(|u| ["http", "https"].contains(&u.scheme())) {
            bail!("The Prowlarr address must start with http:// or https://");
        }
        if new.plex_url.trim_end_matches('/') != old.plex_url.trim_end_matches('/') && patch.get("plex_token").is_none() {
            new.plex_token.clear();
        }
        // Access entered by hand no longer belongs to the server from the sign-in.
        if (patch.contains_key("plex_url") || patch.contains_key("plex_token")) && !patch.contains_key("plex_name") && (new.plex_url != old.plex_url || new.plex_token != old.plex_token) {
            new.plex_name.clear();
        }
        if new.qbit_category.trim().is_empty() {
            bail!("The torrent category must not be empty");
        }
        if !new.discord_webhook.is_empty() && !new.discord_webhook.starts_with("https://discord.com/api/webhooks/") {
            bail!("The Discord webhook address must start with https://discord.com/api/webhooks/");
        }
        for x in [&mut new.telegram_token, &mut new.telegram_chat, &mut new.ntfy_url, &mut new.ntfy_token, &mut new.mail_host, &mut new.mail_user, &mut new.mail_from, &mut new.mail_to] {
            *x = x.trim().into();
        }
        if new.telegram_token != old.telegram_token && new.telegram_chat == old.telegram_chat {
            // Another bot does not know the old chat.
            new.telegram_chat.clear();
        }
        if !new.telegram_token.is_empty() && !new.telegram_token.split_once(':').is_some_and(|(id, key)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && key.len() >= 20 && key.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))) {
            bail!("The Telegram bot token is not valid, it looks like 123456:ABC…");
        }
        if new.ntfy_url != old.ntfy_url && !patch.contains_key("ntfy_token") {
            new.ntfy_token.clear();
        }
        if !new.ntfy_url.is_empty() && !reqwest::Url::parse(&new.ntfy_url).is_ok_and(|u| ["http", "https"].contains(&u.scheme()) && u.path().len() > 1) {
            bail!("The ntfy address must contain the topic too, for example https://ntfy.sh/my-topic");
        }
        if new.mail_host != old.mail_host && !patch.contains_key("mail_password") {
            new.mail_password.clear();
        }
        if !["starttls", "tls", "none"].contains(&new.mail_security.as_str()) {
            bail!("Unknown encryption of e-mail");
        }
        if !new.mail_host.is_empty() {
            if new.mail_port == 0 || !new.mail_host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b)) {
                bail!("The mail server address is not valid, enter only its name without http://");
            }
            crate::notify::mailboxes(&new.mail_to)?;
            if crate::notify::mailboxes(&new.mail_from)?.iter().count() != 1 {
                bail!("The e-mail address is not valid");
            }
            if new.mail_security == "none" && !new.mail_password.is_empty() {
                bail!("A password is never sent without encryption, choose STARTTLS or TLS");
            }
        }
        sqlx::query("INSERT OR REPLACE INTO setting (key, value) VALUES ('settings', ?)").bind(serde_json::to_string(&new)?).execute(&store.db).await?;
        Ok(new)
    }
}
