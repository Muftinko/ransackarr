//! Connects searching, deciding and downloading. Runs on request and automatically.

use crate::{
    decide::{self, Decision, Target},
    matcher::{self, Known},
    prowlarr::{Found, Prowlarr},
    qbit,
    torrent::Client,
    settings::{Note, Settings},
    store::Scope,
    tmdb::Kind,
    tracker::Use,
    events::{Level, doing},
    profile,
    web::App,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

const KEEP: Duration = Duration::from_secs(1800);
/// More found releases are not kept, the oldest go first.
const MOST: usize = 5000;
pub(crate) const RSS_EVERY: i64 = 15 * 60;
pub(crate) const MISSING_EVERY: i64 = 6 * 3600;
pub(crate) const DAILY: i64 = 24 * 3600;
pub(crate) const LISTS_EVERY: i64 = 12 * 3600;
const MISSING_BATCH: usize = 8;

/// The found releases stay on the server, the interface knows only their number.
#[derive(Default)]
pub struct Cache {
    next: u64,
    items: HashMap<u64, (Instant, Found, Target)>,
}

impl Cache {
    fn put(&mut self, found: Found, target: Target) -> u64 {
        self.next += 1;
        let oldest = self.next.saturating_sub(MOST as u64);
        self.items.retain(|id, (at, ..)| *id > oldest && at.elapsed() < KEEP);
        self.items.insert(self.next, (Instant::now(), found, target));
        self.next
    }
}

#[derive(Debug, Serialize)]
pub struct Candidate {
    pub id: u64,
    pub title: String,
    pub indexer: String,
    pub size: i64,
    pub seeders: i64,
    pub leechers: i64,
    pub published: Option<String>,
    pub info_url: Option<String>,
    #[serde(skip)]
    priority: i64,
    #[serde(flatten)]
    pub decision: Decision,
}

fn category(kind: Kind) -> &'static str {
    if kind == Kind::Movie { "2000" } else { "5000" }
}

/// A tracker searches literally, punctuation from the title would rule out the results.
fn query_text(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '\'' { c } else { ' ' }).collect();
    clean.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn queries(t: &Target, episode: Option<i64>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for name in t.names.iter().map(|n| query_text(n)).filter(|n| !n.is_empty()) {
        let texts = match (t.season, episode) {
            (Some(s), Some(e)) => vec![format!("{name} S{s:02}E{e:02}")],
            (Some(s), None) => vec![format!("{name} S{s:02}")],
            _ => vec![name],
        };
        for q in texts {
            if !out.iter().any(|x| matcher::key(x) == matcher::key(&q)) {
                out.push(q);
            }
        }
    }
    out.truncate(3);
    out
}

impl App {
    async fn library(&self, kind: Kind) -> Result<Vec<Known>> {
        if kind == Kind::Movie { self.store.known_movies().await } else { self.store.known_series().await }
    }

    /// Prowlarr is optional, without an address and a key it is not used.
    pub fn prowlarr(&self, s: &Settings) -> Result<Option<Prowlarr>> {
        if s.prowlarr_url.is_empty() || s.prowlarr_api_key.is_empty() {
            return Ok(None);
        }
        Prowlarr::new(&s.prowlarr_url, &s.prowlarr_api_key).map(Some)
    }

    /// Searches all enabled sources at once. One failing does not stop the others.
    async fn search(&self, s: &Settings, query: &str, kind: Kind, why: Use) -> Result<Vec<Found>> {
        let (mut tasks, mut spent) = (tokio::task::JoinSet::new(), false);
        if s.use_prowlarr && let Some(p) = self.prowlarr(s)? {
            let q = query.to_string();
            tasks.spawn(async move { (None, 0, p.search(&q, category(kind)).await) });
        }
        for t in self.store.trackers().await?.into_iter().filter(|t| t.enabled) {
            let (tracker, q) = (self.trackers.open(&self.store, t).await?, query.to_string());
            if !tracker.options.allows(why) {
                continue;
            }
            if let Some(max) = tracker.options.searches_per_day && self.store.tracker_used(tracker.id).await?.0 >= max {
                spent = true;
                continue;
            }
            tasks.spawn(async move {
                let start = Instant::now();
                let result = tracker.search(&q, kind).await;
                (Some(tracker.id), start.elapsed().as_millis() as i64, result)
            });
        }
        if tasks.is_empty() {
            ensure!(!spent, "The daily search limit is used up");
            // For automation it is fine when no tracker is allowed to take part.
            if why != Use::Manual {
                return Ok(vec![]);
            }
            bail!("No tracker is turned on. Add one on the Indexers page.");
        }
        let (mut all, mut failed, mut ok) = (vec![], None, false);
        while let Some(done) = tasks.join_next().await {
            let (id, ms, result) = done?;
            if let Some(id) = id {
                let error = result.as_ref().err().map(ToString::to_string);
                self.store.tracker_log(id, why.name(), query, result.as_ref().map_or(0, Vec::len), ms, error.as_deref()).await?;
                self.store.tracker_problem(id, error.as_deref()).await?;
                // The warning comes once, on the third failure in a row.
                if let Some(e) = error && self.store.tracker_failing(id).await? == 3 && let Some(t) = self.store.tracker(id).await? {
                    self.notify(s, Note::Trouble, &format!("Tracker {} does not work: {e}", t.name)).await;
                }
            }
            match result {
                Ok(l) => {
                    ok = true;
                    all.extend(l);
                }
                Err(e) => {
                    self.store.trouble("Searching", &e).await;
                    failed = Some(e);
                }
            }
        }
        if let Some(e) = failed.filter(|_| !ok) {
            return Err(e);
        }
        // The same release can come both directly and through Prowlarr, our own tracker takes precedence.
        all.sort_by_key(|f| f.tracker.is_none());
        let mut seen = HashSet::new();
        all.retain(|f| seen.insert(f.guid.clone()));
        Ok(all)
    }

    /// Finds and rates releases, the best first.
    pub async fn find(&self, t: &Target, episode: Option<i64>, why: Use) -> Result<Vec<Candidate>> {
        let kind = t.kind.context("type missing")?;
        let what = format!("{}{}", t.title, t.season.map(|n| format!(", season {n}")).unwrap_or_default());
        let _doing = doing(format!("Searching for {what}"));
        let (settings, library, blocked) = (Settings::load(&self.store).await?, self.library(kind).await?, self.store.blocked().await?);
        let (mut seen, mut out) = (HashSet::new(), vec![]);
        for q in queries(t, episode) {
            for f in self.search(&settings, &q, kind, why).await? {
                if seen.insert(f.guid.clone()) {
                    out.push(self.judge(f, t, &library, &settings, &blocked).await);
                }
            }
        }
        let good = out.iter().filter(|c| c.decision.accepted).count();
        self.store.say(Level::Info, "Searching", format!("{what}: found {}, matching {good}", out.len())).await;
        out.sort_by_key(|c| (!c.decision.accepted, c.decision.rejections.len(), -c.decision.score, c.priority));
        Ok(out)
    }

    async fn judge(&self, f: Found, t: &Target, library: &[Known], s: &Settings, blocked: &HashSet<String>) -> Candidate {
        let r = decide::parse(&f);
        let decision = decide::decide(&f, &r, matcher::find(&r, library), t, s, blocked.contains(&f.guid));
        Candidate {
            title: f.title.clone(),
            indexer: f.indexer.clone(),
            size: f.size,
            seeders: f.seeders,
            leechers: f.leechers,
            published: f.published.clone(),
            info_url: f.info_url.clone(),
            priority: f.priority,
            decision,
            id: self.cache.lock().await.put(f, t.clone()),
        }
    }

    pub async fn cached(&self, id: u64) -> Result<(Found, Target)> {
        let cache = self.cache.lock().await;
        let item = cache.items.get(&id).filter(|(at, ..)| at.elapsed() < KEEP);
        item.map(|(_, f, t)| (f.clone(), t.clone())).context("The result has expired, search again")
    }

    /// After the category changes in the settings, moves the torrents added by the app to the new one.
    pub async fn recategorize(&self, s: &Settings, from: &str) -> Result<()> {
        let own = sqlx::query_scalar::<_, String>("SELECT lower(hash) FROM download UNION SELECT lower(hash) FROM seeding").fetch_all(&self.store.db).await?;
        self.qbit(s).await?.move_category(from, &s.qbit_category, &own.into_iter().collect()).await
    }

    pub async fn qbit(&self, s: &Settings) -> Result<Client> {
        if s.qbit_url.is_empty() {
            bail!("The torrent client is not set up");
        }
        Client::connect(s).await
    }

    /// Sends a release to the torrent client.
    pub async fn grab(&self, id: u64, seed: Option<bool>) -> Result<()> {
        let (found, target) = self.cached(id).await?;
        let s = Settings::load(&self.store).await?;
        let r = decide::parse(&found);
        // A single episode is recorded exactly, a pack only as a season.
        let episode = if r.episodes.len() == 1 { Some(i64::from(r.episodes[0])) } else { None };
        let client = self.qbit(&s).await?;
        let torrent = match found.tracker {
            Some(id) => {
                let tracker = self.trackers.get(&self.store, id).await?;
                if let Some(max) = tracker.options.grabs_per_day {
                    ensure!(self.store.tracker_used(id).await?.1 < max, "The daily download limit of {} is used up", tracker.name);
                }
                let start = Instant::now();
                let result = tracker.torrent(&found).await;
                self.store.tracker_log(id, "grab", &found.title, usize::from(result.is_ok()), start.elapsed().as_millis() as i64, result.as_ref().err().map(ToString::to_string).as_deref()).await?;
                result?
            }
            None => self.prowlarr(&s)?.context("Prowlarr is not set up")?.torrent(&found).await?,
        };
        let hash = qbit::info_hash(&torrent).context("The downloaded file is not a valid torrent")?;
        if !self.store.start_download(&hash, &found.guid, &target, &r.episodes, &found.title, seed.unwrap_or(s.seed), found.tracker).await? {
            bail!("This torrent is already downloading");
        }
        if let Err(e) = client.add(torrent, &hash, &s.qbit_category).await {
            self.store.drop_download(&hash).await?;
            return Err(e);
        }
        self.store.log(&target, episode, "grabbed", &found.title, &decide_quality(&r)).await?;
        self.notify(&s, Note::Grab, &format!("Downloading {}: {}", target.title, found.title)).await;
        Ok(())
    }

    /// Cancels an unfinished download, blocks it and sends the next best version. Returns its name.
    pub async fn try_other(&self, hash: &str) -> Result<Option<String>> {
        let (job, guid) = self.store.job(hash).await?.context("Ransackarr does not know this download")?;
        let s = Settings::load(&self.store).await?;
        let client = self.qbit(&s).await?;
        if let Some(item) = client.list(&s.qbit_category).await?.iter().find(|i| i.hash.eq_ignore_ascii_case(hash)) {
            if item.progress >= 1.0 {
                bail!("The download is already finished");
            }
            client.delete(hash).await.context("The torrent could not be deleted")?;
        }
        if let Some(guid) = guid {
            self.store.block(&guid, &job.name).await?;
        }
        let episode = if job.episodes.len() == 1 { job.episodes.first().copied() } else { None };
        let gone = Target { kind: Some(job.kind), id: job.id, season: job.season, ..Default::default() };
        self.store.log(&gone, episode, "downloadFailed", &job.name, "").await?;
        self.store.drop_download(hash).await?;
        let scope = if job.replace { Scope::All } else { Scope::Missing };
        let Some(t) = self.store.target(job.kind, job.id, job.season, episode, scope).await? else { return Ok(None) };
        for c in self.find(&t, episode, Use::Manual).await?.into_iter().filter(|c| c.decision.accepted) {
            if !self.store.already_picked(&c.title).await? {
                self.grab(c.id, Some(job.seed)).await?;
                return Ok(Some(c.title));
            }
        }
        Ok(None)
    }

    /// A notification is an extra, its failure stops nothing.
    pub(crate) async fn notify(&self, s: &Settings, note: Note, text: &str) {
        let level = if ["failed", "does not work", "stuck"].iter().any(|w| text.contains(w)) { Level::Error } else { Level::Info };
        self.store.say(level, "Downloads", text).await;
        self.tell(s, note, text).await;
    }

    /// Sends a notification to Discord if this kind is turned on.
    pub(crate) async fn tell(&self, s: &Settings, note: Note, text: &str) {
        if s.tells(note) && let Err(e) = self.discord(s, text).await {
            self.store.trouble("Discord", &e).await;
        }
    }

    pub async fn discord(&self, s: &Settings, text: &str) -> Result<()> {
        if s.discord_webhook.is_empty() {
            bail!("The Discord webhook is not set up");
        }
        let text = crate::lang::tr(s.lang(), text);
        let body = serde_json::json!({"username": "Ransackarr", "content": text, "allowed_mentions": {"parse": []}});
        let client = reqwest::Client::builder().timeout(Duration::from_secs(15)).build()?;
        // The webhook address is secret and must not get into an error.
        let res = client.post(&s.discord_webhook).json(&body).send().await.map_err(|e| e.without_url())?;
        if !res.status().is_success() {
            bail!("Discord returned status {}", res.status().as_u16());
        }
        Ok(())
    }

    /// Goes through the latest releases and picks what the library is missing.
    pub async fn rss(&self) -> Result<usize> {
        let _doing = doing("Checking the latest releases");
        let (settings, blocked) = (Settings::load(&self.store).await?, self.store.blocked().await?);
        let (mut picked, mut seen) = (0, 0);
        for kind in [Kind::Movie, Kind::Series] {
            let library = self.library(kind).await?;
            let mut best: HashMap<(i64, Option<i64>, Vec<u16>), Candidate> = HashMap::new();
            for f in self.search(&settings, "", kind, Use::Rss).await? {
                seen += 1;
                let r = decide::parse(&f);
                let Some((id, _)) = matcher::find(&r, &library) else { continue };
                let season = r.seasons.first().map(|s| i64::from(*s));
                let Some(t) = self.store.target(kind, id, season, None, Scope::Wanted).await? else { continue };
                let c = self.judge(f, &t, &library, &settings, &blocked).await;
                let slot = (id, season, r.episodes.clone());
                if c.decision.accepted && best.get(&slot).is_none_or(|b| (b.decision.score, -b.priority) < (c.decision.score, -c.priority)) {
                    best.insert(slot, c);
                }
            }
            for c in best.into_values() {
                picked += usize::from(self.consider(&c, true).await?);
            }
        }
        self.store.say(Level::Info, "Latest", format!("Releases checked: {seen}, picked: {picked}")).await;
        Ok(picked)
    }

    /// Searches for missing titles, only a few at a time so as not to burden the tracker.
    pub async fn missing(&self) -> Result<usize> {
        let _doing = doing("Searching for missing titles");
        let mut picked = 0;
        for (i, (kind, id, season)) in self.store.missing_batch(MISSING_BATCH as i64).await?.into_iter().enumerate() {
            if i > 0 {
                tokio::time::sleep(Duration::from_secs(4)).await;
            }
            let Some(t) = self.store.target(kind, id, season, None, Scope::Wanted).await? else { continue };
            let found = self.find(&t, None, Use::Auto).await?;
            self.store.searched(kind, id, season).await?;
            picked += self.take(kind, &found, true).await?;
        }
        Ok(picked)
    }

    /// Downloads the best of the rated releases, for a series as many as cover the missing episodes.
    async fn take(&self, kind: Kind, found: &[Candidate], may_wait: bool) -> Result<usize> {
        let mut picked = 0;
        let mut covered: HashSet<u16> = HashSet::new();
        for c in found.iter().filter(|c| c.decision.accepted) {
            let r = crate::parser::parse(&c.title);
            // A series may need several releases, but each episode only once.
            if !covered.is_empty() && (r.is_full_season() || r.episodes.iter().any(|e| covered.contains(e))) {
                continue;
            }
            picked += usize::from(if may_wait { self.consider(c, false).await? } else { self.auto_grab(c).await? });
            if kind == Kind::Movie || r.is_full_season() {
                break;
            }
            covered.extend(r.episodes);
        }
        Ok(picked)
    }

    /// Whether the free space would stay above the limit from the settings after the download. Applies only to automation.
    pub(crate) async fn room(&self, s: &Settings, title: Option<(Kind, i64)>, size: i64) -> Result<bool> {
        if s.min_free_gb <= 0.0 {
            return Ok(true);
        }
        let mut dirs = vec![self.dirs.downloads.clone()];
        if let Some((kind, id)) = title {
            let query = if kind == Kind::Movie { "SELECT path FROM movie WHERE id = ?" } else { "SELECT path FROM series WHERE id = ?" };
            if let Some(path) = sqlx::query_scalar::<_, String>(query).bind(id).fetch_optional(&self.store.db).await? {
                dirs.push(self.place(kind, &path).await?.0.dir);
            }
        }
        // Downloads in progress have yet to take their space.
        let mut need = size.max(0) as f64;
        if !s.qbit_url.is_empty() && let Ok(list) = self.qbit(s).await?.list(&s.qbit_category).await {
            need += list.iter().map(|i| i.size as f64 * (1.0 - i.progress).max(0.0)).sum::<f64>();
        }
        // The Status page reports an unavailable folder, it is not judged here.
        Ok(dirs.iter().filter_map(|d| rustix::fs::statvfs(d).ok()).all(|v| (v.f_bavail * v.f_frsize) as f64 - need >= s.min_free_gb * 1e9))
    }

    /// Downloads a release right away, or waits by the delay setting for a better one.
    async fn consider(&self, c: &Candidate, fresh: bool) -> Result<bool> {
        let s = Settings::load(&self.store).await?;
        let (f, t) = self.cached(c.id).await?;
        if !self.room(&s, t.kind.map(|k| (k, t.id)), f.size).await? {
            // The title is put off and tried again, it might never come back from RSS.
            let kind = t.kind.context("type missing")?;
            let episodes = crate::parser::parse(&c.title).episodes;
            if !self.store.waits(kind, t.id, t.season).await? && !self.store.already_picked(&c.title).await? && !self.store.downloading(&t, &episodes).await? {
                self.store.wait(kind, t.id, t.season, &c.title, 6 * 3600).await?;
                self.store.say(Level::Warn, "Automation", format!("{}: too little disk space, not downloading {}", t.title, c.title)).await;
            }
            return Ok(false);
        }
        let kind = t.kind.context("type missing")?;
        let r = crate::parser::parse(&c.title);
        let tier = profile::tier(r.resolution.map_or(0, i64::from), r.source);
        if s.delay_hours > 0.0 && !t.profile.as_ref().is_some_and(|p| p.enough(tier)) {
            if self.store.waits(kind, t.id, t.season).await? {
                return Ok(false);
            }
            let age = match &f.published { Some(p) => self.store.age(p).await?, None => None }.unwrap_or(if fresh { 0 } else { i64::MAX });
            let left = ((s.delay_hours * 3600.0) as i64).saturating_sub(age);
            if left > 0 && !self.store.already_picked(&c.title).await? && !self.store.downloading(&t, &r.episodes).await? {
                self.store.wait(kind, t.id, t.season, &c.title, left).await?;
                self.store.say(Level::Info, "Delay", format!("{}: waiting for a better version than {}", t.title, c.title)).await;
                return Ok(false);
            }
        }
        let done = self.auto_grab(c).await?;
        if done {
            self.store.stop_waiting(kind, t.id, t.season).await?;
        }
        Ok(done)
    }

    /// The delay has passed: finds and downloads the best of what came out in the meantime.
    pub async fn after_wait(&self) -> Result<usize> {
        let mut picked = 0;
        let s = Settings::load(&self.store).await?;
        for w in self.store.waiting(true).await? {
            if !self.room(&s, Some((if w.kind == "movie" { Kind::Movie } else { Kind::Series }, w.id)), 0).await? {
                continue;
            }
            picked += self.finish_wait(&w, true).await?;
        }
        Ok(picked)
    }

    pub async fn finish_wait(&self, w: &crate::store::Waiting, auto: bool) -> Result<usize> {
        let (kind, season) = (if w.kind == "movie" { Kind::Movie } else { Kind::Series }, (w.season >= 0).then_some(w.season));
        self.store.stop_waiting(kind, w.id, season).await?;
        let Some(t) = self.store.target(kind, w.id, season, None, Scope::Wanted).await? else { return Ok(0) };
        let mut found = self.find(&t, None, Use::Auto).await?;
        found.retain(|c| c.decision.accepted);
        if auto {
            let s = Settings::load(&self.store).await?;
            let mut fits = vec![];
            for c in &found {
                fits.push(self.room(&s, Some((kind, w.id)), c.size).await?);
            }
            // Nothing fits, the title keeps waiting.
            if !found.is_empty() && !fits.contains(&true) {
                self.store.wait(kind, w.id, season, &w.name, 6 * 3600).await?;
                return Ok(0);
            }
            let mut fits = fits.into_iter();
            found.retain(|_| fits.next().unwrap_or(false));
        }
        self.take(kind, &found, false).await
    }

    /// Searches for a title and downloads the best version right away, for a series in every season that misses something.
    pub async fn search_title(&self, kind: Kind, id: i64) -> Result<usize> {
        let seasons = if kind == Kind::Movie { vec![None] } else { self.store.missing_seasons(id).await?.into_iter().map(Some).collect() };
        ensure!(!seasons.is_empty(), "Nothing monitored is missing here");
        let mut picked = 0;
        for season in seasons {
            let scope = if kind == Kind::Movie { Scope::Missing } else { Scope::Wanted };
            let Some(t) = self.store.target(kind, id, season, None, scope).await? else { continue };
            ensure!(kind != Kind::Movie || t.have.is_none(), "You already have the movie, pick another version in Interactive search");
            let found = self.find(&t, None, Use::Manual).await?;
            picked += self.take(kind, &found, false).await?;
        }
        Ok(picked)
    }

    async fn auto_grab(&self, c: &Candidate) -> Result<bool> {
        let (_, t) = self.cached(c.id).await?;
        let r = crate::parser::parse(&c.title);
        if self.store.already_picked(&c.title).await? || self.store.downloading(&t, &r.episodes).await? {
            return Ok(false);
        }
        self.grab(c.id, None).await?;
        Ok(true)
    }

    /// The background loop. With automation off it sends nothing.
    pub async fn automation(self) {
        tokio::spawn(self.clone().watch_streams());
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            if let Err(e) = self.tick().await {
                self.store.trouble("Automation", &e).await;
            }
        }
    }

    async fn tick(&self) -> Result<()> {
        // Finished downloads are stored even when new ones are picked only by hand.
        if let Err(e) = self.import_done().await {
            self.store.trouble("Downloads", &e).await;
        }
        if self.store.due("scan", DAILY).await? && let Err(e) = self.scan(None, true, false).await {
            self.store.trouble("Disk check", &e).await;
        }
        if self.store.due("trash", DAILY).await? && let Err(e) = self.trash_expire().await {
            self.store.trouble("Trash", &e).await;
        }
        if self.tmdb.get().is_some() && self.store.due("refresh", DAILY).await? && let Err(e) = self.refresh(true).await {
            self.store.trouble("Data refresh", &e).await;
        }
        if self.store.due("definitions", DAILY).await? && let Err(e) = self.trackers.refresh(&self.store).await {
            self.store.trouble("Tracker list", &e).await;
        }
        if self.store.due("collections", 3600).await? && let Err(e) = self.load_collections().await {
            self.store.trouble("Collections", &e).await;
        }
        if let Err(e) = self.probe_library().await {
            self.store.trouble("Reading video", &e).await;
        }
        if self.store.due("health", crate::health::EVERY).await? {
            // The status check that follows reports an unavailable folder.
            let _ = self.copy_backups().await;
            if let Err(e) = self.health().await {
                self.store.trouble("Status", &e).await;
            }
        }
        let s = Settings::load(&self.store).await?;
        // It can take minutes, storing finished downloads does not wait for it.
        self.sync_tick(&s).await?;
        self.watched_tick(&s).await?;
        if s.backup_days > 0 && self.store.due("backup", s.backup_days * DAILY).await? && let Err(e) = self.backup("daily").await {
            self.store.trouble("Backup", &e).await;
        }
        // The Status page shows and reports the error.
        if self.store.due("backup_check", DAILY).await? && let Err(e) = self.check_newest().await {
            self.store.trouble("Backup", &e).await;
        }
        if s.update_check && self.store.due("version", DAILY).await? && let Err(e) = self.check_version().await {
            self.store.trouble("New version", &e).await;
        }
        // The time is written beforehand so that a failure does not cause a search every minute.
        let room = (s.automation || s.auto_missing) && self.room(&s, None, 0).await?;
        if s.automation && room && self.store.due("rss", RSS_EVERY).await? {
            self.rss().await?;
        }
        if self.store.due("lists", LISTS_EVERY).await? {
            self.import_lists(None).await?;
        }
        if s.automation || s.auto_missing {
            self.after_wait().await?;
        }
        if s.auto_missing && room && self.store.due("missing", MISSING_EVERY).await? {
            self.missing().await?;
        }
        Ok(())
    }
}

fn decide_quality(r: &crate::parser::Release) -> String {
    [r.source.map(String::from), r.resolution.map(|x| format!("{x}p"))].into_iter().flatten().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_queries() {
        let mut t = Target { names: vec!["WALL·E".into(), "Wall-E".into(), "Vall-I".into()], ..Default::default() };
        assert_eq!(queries(&t, None), ["WALL E", "Vall-I"]);
        t.season = Some(3);
        assert_eq!(queries(&t, Some(7))[0], "WALL E S03E07");
        assert_eq!(queries(&t, None)[0], "WALL E S03");
    }
}
