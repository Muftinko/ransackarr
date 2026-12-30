//! Watched state, ratings and the Watchlist between Plex and Trakt.
//!
//! The `synced` table holds what both sides last agreed on. It tells a deliberate change
//! from missing data and nothing is sent twice. Neither watched state nor ratings are ever deleted.

use crate::{events::{Level, doing}, plex::Plex, settings::Settings, tmdb::Kind, tracker::time, trakt::Trakt, web::App};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, HashMap, HashSet}, time::Duration};

pub(crate) const EVERY: i64 = 3600;
/// A title the other side does not know is tried again after a week.
const RETRY: i64 = 7 * 86400;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Ids {
    pub tmdb: Option<i64>,
    pub imdb: Option<String>,
    pub tvdb: Option<i64>,
}

impl Ids {
    /// From the Plex data: `Guid` of the new agent or the address of the old one.
    pub fn plex(v: &Value) -> Self {
        let mut out = Self::default();
        let new = v["Guid"].as_array().into_iter().flatten().filter_map(|g| g["id"].as_str());
        for g in new.chain(v["guid"].as_str()) {
            let Some((what, id)) = g.split_once("://") else { continue };
            let id = id.split(['?', '/']).next().unwrap_or_default();
            match what.rsplit('.').next().unwrap_or_default() {
                "tmdb" | "themoviedb" => out.tmdb = out.tmdb.or(id.parse().ok()),
                "tvdb" | "thetvdb" => out.tvdb = out.tvdb.or(id.parse().ok()),
                "imdb" if id.starts_with("tt") => out.imdb = out.imdb.or(Some(id.into())),
                _ => {}
            }
        }
        out
    }

    fn trakt(v: &Value) -> Self {
        Self { tmdb: v["tmdb"].as_i64(), imdb: v["imdb"].as_str().filter(|i| !i.is_empty()).map(String::from), tvdb: v["tvdb"].as_i64() }
    }

    pub fn keys(&self) -> impl Iterator<Item = String> + '_ {
        [self.tmdb.map(|i| format!("tmdb:{i}")), self.imdb.as_ref().map(|i| format!("imdb:{i}")), self.tvdb.map(|i| format!("tvdb:{i}"))].into_iter().flatten()
    }

    fn json(&self) -> Value {
        let mut v = json!({});
        for (k, x) in [("tmdb", json!(self.tmdb)), ("imdb", json!(self.imdb)), ("tvdb", json!(self.tvdb))] {
            if !x.is_null() {
                v[k] = x;
            }
        }
        v
    }
}

/// A movie, series or episode from the Plex library.
#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub kind: Kind,
    /// The number in the Plex library. A title added again gets a new one.
    pub key: String,
    /// For an episode the numbers of the series.
    pub ids: Ids,
    pub part: Option<(i64, i64)>,
    pub title: String,
    /// `plex://movie/…`, the key to the common Plex catalogue.
    pub guid: String,
    pub seen: bool,
    pub seen_at: Option<i64>,
    pub rating: Option<i64>,
}

fn full(kind: Kind, id: &str, part: Option<(i64, i64)>) -> String {
    match part {
        Some((s, e)) => format!("{}:{id}:{s}:{e}", kind.name()),
        None => format!("{}:{id}", kind.name()),
    }
}

impl Item {
    fn keys(&self) -> Vec<String> {
        self.ids.keys().map(|k| full(self.kind, &k, self.part)).collect()
    }

    fn label(&self) -> String {
        match self.part {
            Some((s, e)) => format!("{} {s}x{e:02}", self.title),
            None => self.title.clone(),
        }
    }
}

fn find<'a, T>(map: &'a HashMap<String, T>, keys: &[String]) -> Option<&'a T> {
    keys.iter().find_map(|k| map.get(k))
}

/// The last agreement of both sides.
#[derive(Debug, Clone, PartialEq)]
struct Agreed {
    item: String,
    value: String,
}

impl Agreed {
    /// The other side did not know the title and it is not tried again yet.
    fn unknown(&self) -> Option<bool> {
        self.value.strip_prefix("nf:").map(|t| t.parse::<i64>().unwrap_or(0) + RETRY > time::now())
    }
}

#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    /// Remember the agreement.
    Agree,
    ToTrakt,
    ToPlex,
}

/// Watched state. `trakt` is `None` if the series on Trakt was started over and the state cannot be compared.
fn seen(plex: bool, trakt: Option<bool>, item: &str, last: Option<&Agreed>) -> Step {
    let known = last.filter(|l| l.unknown().is_none());
    match (plex, trakt) {
        (_, None) | (false, Some(false)) => Step::Nothing,
        (true, Some(true)) => if known.is_some_and(|l| l.item == item) { Step::Nothing } else { Step::Agree },
        // Already sent once: the user deleted it on Trakt, or Trakt does not know the title.
        (true, Some(false)) => if known.is_some() || last.and_then(Agreed::unknown) == Some(true) { Step::Nothing } else { Step::ToTrakt },
        // The same file was already watched in Plex, the user marked it as unwatched.
        (false, Some(true)) => if known.is_some_and(|l| l.item == item) { Step::Nothing } else { Step::ToPlex },
    }
}

/// Ratings. In a conflict the side that changed wins, otherwise Plex.
fn rated(plex: Option<i64>, trakt: Option<i64>, item: &str, last: Option<&Agreed>) -> Step {
    let known = last.filter(|l| l.unknown().is_none());
    let was = known.and_then(|l| l.value.parse::<i64>().ok());
    match (plex, trakt) {
        (None, None) => Step::Nothing,
        (Some(p), Some(t)) if p == t => if was == Some(p) && known.is_some_and(|l| l.item == item) { Step::Nothing } else { Step::Agree },
        (Some(p), Some(_)) => if was == Some(p) { Step::ToPlex } else { Step::ToTrakt },
        (Some(p), None) => if was == Some(p) || last.and_then(Agreed::unknown) == Some(true) { Step::Nothing } else { Step::ToTrakt },
        (None, Some(t)) => if was == Some(t) && known.is_some_and(|l| l.item == item) { Step::Nothing } else { Step::ToPlex },
    }
}

/// The body of a write to Trakt. Episodes are grouped under their series.
fn body(list: &[(&Item, Value)], field: &str) -> Value {
    let (mut movies, mut whole, mut shows) = (vec![], vec![], BTreeMap::<String, (Value, BTreeMap<i64, Vec<Value>>)>::new());
    for (i, v) in list {
        match i.part {
            Some((s, e)) => {
                let id = i.ids.keys().next().unwrap_or_default();
                shows.entry(id).or_insert_with(|| (i.ids.json(), BTreeMap::new())).1.entry(s).or_default().push(json!({"number": e, field: v}));
            }
            None => if i.kind == Kind::Movie { &mut movies } else { &mut whole }.push(json!({"ids": i.ids.json(), field: v})),
        }
    }
    whole.extend(shows.into_values().map(|(ids, seasons)| json!({"ids": ids, "seasons": seasons.into_iter().map(|(n, e)| json!({"number": n, "episodes": e})).collect::<Vec<_>>()})));
    json!({"movies": movies, "shows": whole})
}

/// What Trakt does not know of the things sent: whole titles, seasons and single episodes.
fn unknown(res: &Value) -> HashSet<String> {
    let mut out = HashSet::new();
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    for (kind, name) in [(Kind::Movie, "movies"), (Kind::Series, "shows")] {
        for x in list(&res["not_found"][name]) {
            for id in Ids::trakt(&x["ids"]).keys() {
                let base = full(kind, &id, None);
                let seasons = list(&x["seasons"]);
                if seasons.is_empty() {
                    out.insert(base.clone());
                }
                for s in seasons {
                    let Some(n) = s["number"].as_i64() else { continue };
                    let episodes = list(&s["episodes"]);
                    if episodes.is_empty() {
                        out.insert(format!("{base}:{n}"));
                    }
                    out.extend(episodes.iter().filter_map(|e| e["number"].as_i64()).map(|e| format!("{base}:{n}:{e}")));
                }
            }
        }
    }
    out
}

fn is_unknown(i: &Item, list: &HashSet<String>) -> bool {
    i.ids.keys().any(|k| {
        let base = full(i.kind, &k, None);
        list.contains(&base) || i.part.is_some_and(|(s, e)| list.contains(&format!("{base}:{s}")) || list.contains(&format!("{base}:{s}:{e}")))
    })
}

#[derive(Debug, PartialEq)]
pub(crate) enum Link {
    Ready,
    /// Trakt revoked the access, signing in again is enough.
    Lost,
    Missing(&'static str),
}

/// One direction of one part of the synchronisation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub label: String,
    pub count: usize,
    /// The first few names.
    pub titles: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Report {
    pub at: i64,
    /// A trial run, nothing was written.
    pub dry: bool,
    pub movies: usize,
    pub episodes: usize,
    pub seen: usize,
    pub lines: Vec<Line>,
    pub notes: Vec<String>,
    pub problem: Option<String>,
}

impl Report {
    fn add(&mut self, what: &str, titles: Vec<String>) {
        if !titles.is_empty() {
            self.lines.push(Line { label: what.into(), count: titles.len(), titles: titles.into_iter().take(12).collect() });
        }
    }
}

/// A title on the Watchlist of one side.
#[derive(Debug, Clone)]
pub(crate) struct Wanted {
    pub kind: Kind,
    pub ids: Ids,
    pub title: String,
    pub year: Option<i64>,
    /// The key in the Plex catalogue.
    pub key: String,
}

impl Wanted {
    fn keys(&self) -> Vec<String> {
        self.ids.keys().map(|k| full(self.kind, &k, None)).collect()
    }
}

/// Which titles to add where and where to remove them from.
#[derive(Debug, Default)]
struct Moves {
    to_trakt: Vec<Wanted>,
    to_plex: Vec<Wanted>,
    off_trakt: Vec<Wanted>,
    off_plex: Vec<Wanted>,
    agreed: Vec<String>,
    /// They are no longer on either side.
    gone: Vec<String>,
}

fn compare(plex: &[Wanted], trakt: &[Wanted], last: &HashMap<String, Agreed>) -> Moves {
    let index = |l: &[Wanted]| l.iter().flat_map(Wanted::keys).collect::<HashSet<_>>();
    let (in_plex, in_trakt, mut out) = (index(plex), index(trakt), Moves::default());
    out.gone = last.keys().filter(|k| !in_plex.contains(*k) && !in_trakt.contains(*k)).cloned().collect();
    for (list, other, add, off) in [(plex, &in_trakt, &mut out.to_trakt, &mut out.off_plex), (trakt, &in_plex, &mut out.to_plex, &mut out.off_trakt)] {
        for w in list {
            let keys = w.keys();
            let Some(first) = keys.first() else { continue };
            let known = find(last, &keys);
            if keys.iter().any(|k| other.contains(k)) {
                if known.is_none_or(|l| l.unknown().is_some()) && !out.agreed.contains(first) {
                    out.agreed.push(first.clone());
                }
            } else {
                match known.map(Agreed::unknown) {
                    // It was on both sides, the user removed it from the other one.
                    Some(None) => off.push(w.clone()),
                    Some(Some(true)) => {}
                    _ => add.push(w.clone()),
                }
            }
        }
    }
    out
}

impl App {
    async fn agreed(&self, what: &str) -> Result<HashMap<String, Agreed>> {
        let rows: Vec<(String, String, String)> = sqlx::query_as("SELECT key, item, value FROM synced WHERE what = ?").bind(what).fetch_all(&self.store.db).await?;
        Ok(rows.into_iter().map(|(k, item, value)| (k, Agreed { item, value })).collect())
    }

    async fn agree(&self, what: &str, rows: &[(String, &str, String)]) -> Result<()> {
        let mut tx = self.store.db.begin().await?;
        for (key, item, value) in rows {
            sqlx::query("INSERT OR REPLACE INTO synced (what, key, item, value) VALUES (?, ?, ?, ?)").bind(what).bind(key).bind(item).bind(value).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Starts the synchronisation. A trial run only counts what would change.
    pub async fn sync(&self, write: bool) -> Result<Report> {
        let Ok(_one) = self.trakt.busy.try_lock() else { anyhow::bail!("A sync is already running") };
        let _doing = doing(if write { "Syncing Plex and Trakt" } else { "Comparing Plex and Trakt" });
        let mut report = Report { at: time::now(), dry: !write, ..Default::default() };
        let result = self.sync_all(write, &mut report).await;
        report.problem = result.as_ref().err().map(|e| e.to_string());
        if write {
            self.store.set_json("sync_report", &report).await?;
            for l in &report.lines {
                self.store.say(Level::Info, "Trakt", format!("{}: {}", l.label, l.count)).await;
            }
        } else {
            *self.trakt.preview.lock().await = Some(report.clone());
        }
        result.map(|()| report)
    }

    async fn sync_all(&self, write: bool, report: &mut Report) -> Result<()> {
        let s = Settings::load(&self.store).await?;
        let plex = Plex::new(&s)?;
        let items = plex.items(&s.sync_skip).await?;
        report.movies = items.iter().filter(|i| i.kind == Kind::Movie).count();
        report.episodes = items.iter().filter(|i| i.part.is_some()).count();
        report.seen = items.iter().filter(|i| i.seen && (i.kind == Kind::Movie || i.part.is_some())).count();
        let trakt = self.trakt(&s).await?;
        if s.sync_watched {
            self.sync_seen(&plex, &trakt, &items, write, report).await?;
        }
        if s.sync_ratings {
            self.sync_ratings(&plex, &trakt, &items, write, report).await?;
        }
        if s.sync_watchlist {
            if self.plex_account().await?.is_some() {
                self.sync_wanted(&trakt, &items, write, report).await?;
            } else {
                report.notes.push("The Watchlist was skipped, sign in with Plex again".into());
            }
        }
        Ok(())
    }

    async fn sync_seen(&self, plex: &Plex, trakt: &Trakt, items: &[Item], write: bool, report: &mut Report) -> Result<()> {
        // The value false: the episode was watched only before the user started the series over on Trakt.
        let mut there: HashMap<String, bool> = HashMap::new();
        for m in trakt.all("sync/watched/movies", "", 250).await? {
            there.extend(Ids::trakt(&m["movie"]["ids"]).keys().map(|k| (full(Kind::Movie, &k, None), true)));
        }
        for x in trakt.all("sync/watched/shows", "extended=progress&", 100).await? {
            // Without episodes everything would be sent again.
            let seasons = x["seasons"].as_array().context("Trakt did not return the watched episodes")?;
            let (ids, reset) = (Ids::trakt(&x["show"]["ids"]), x["reset_at"].as_str().unwrap_or_default());
            for season in seasons {
                for e in season["episodes"].as_array().into_iter().flatten() {
                    let (Some(n), Some(k)) = (season["number"].as_i64(), e["number"].as_i64()) else { continue };
                    if e["plays"] == 0 || e["completed"] == false {
                        continue;
                    }
                    let now = reset.is_empty() || e["last_watched_at"].as_str().unwrap_or_default() > reset;
                    there.extend(ids.keys().map(|id| (full(Kind::Series, &id, Some((n, k))), now)));
                }
            }
        }
        let last = self.agreed("watched").await?;
        let (mut agree, mut up, mut down, mut sent) = (vec![], vec![], vec![], HashSet::new());
        for i in items.iter().filter(|i| i.kind == Kind::Movie || i.part.is_some()) {
            let keys = i.keys();
            let Some(first) = keys.first() else { continue };
            let state = match find(&there, &keys) { Some(false) => None, x => Some(x.is_some()) };
            match seen(i.seen, state, &i.key, find(&last, &keys)) {
                Step::Nothing => {}
                Step::Agree => agree.push((first.clone(), i.key.as_str(), "1".to_string())),
                Step::ToTrakt => if sent.insert(first.clone()) { up.push((i, json!(i.seen_at.map_or("unknown".into(), time::iso)))) },
                Step::ToPlex => down.push(i),
            }
        }
        if !write {
            report.add("Watched to Trakt", up.iter().map(|x| x.0.label()).collect());
            report.add("Watched to Plex", down.iter().map(|i| i.label()).collect());
            return Ok(());
        }
        self.agree("watched", &agree).await?;
        let done = self.push(trakt, "sync/history", "watched_at", "watched", &up, |_| "1".into(), report).await;
        report.add("Watched to Trakt", done?);
        let mut titles = vec![];
        for i in down {
            plex.mark(&i.key).await?;
            self.agree("watched", &[(i.keys()[0].clone(), &i.key, "1".into())]).await?;
            titles.push(i.label());
        }
        report.add("Watched to Plex", titles);
        Ok(())
    }

    async fn sync_ratings(&self, plex: &Plex, trakt: &Trakt, items: &[Item], write: bool, report: &mut Report) -> Result<()> {
        let mut there: HashMap<String, i64> = HashMap::new();
        for (path, name, kind) in [("movies", "movie", Kind::Movie), ("shows", "show", Kind::Series), ("episodes", "show", Kind::Series)] {
            for x in trakt.all(&format!("sync/ratings/{path}"), "", 250).await? {
                let Some(r) = x["rating"].as_i64() else { continue };
                let part = if path == "episodes" {
                    let (Some(s), Some(e)) = (x["episode"]["season"].as_i64(), x["episode"]["number"].as_i64()) else { continue };
                    Some((s, e))
                } else { None };
                there.extend(Ids::trakt(&x[name]["ids"]).keys().map(|k| (full(kind, &k, part), r)));
            }
        }
        let last = self.agreed("rating").await?;
        let (mut agree, mut up, mut down, mut sent) = (vec![], vec![], vec![], HashSet::new());
        for i in items {
            let keys = i.keys();
            let Some(first) = keys.first() else { continue };
            let t = find(&there, &keys).copied();
            match (rated(i.rating, t, &i.key, find(&last, &keys)), i.rating, t) {
                (Step::Agree, Some(r), _) => agree.push((first.clone(), i.key.as_str(), r.to_string())),
                (Step::ToTrakt, Some(r), _) => if sent.insert(first.clone()) { up.push((i, json!(r))) },
                (Step::ToPlex, _, Some(r)) => down.push((i, r)),
                _ => {}
            }
        }
        if !write {
            report.add("Ratings to Trakt", up.iter().map(|(i, r)| format!("{} ({r})", i.label())).collect());
            report.add("Ratings to Plex", down.iter().map(|(i, r)| format!("{} ({r})", i.label())).collect());
            return Ok(());
        }
        self.agree("rating", &agree).await?;
        // The rating of a whole series and of its episodes is not sent in one item.
        let (whole, parts): (Vec<_>, Vec<_>) = up.into_iter().partition(|x| x.0.part.is_none());
        let mut titles = vec![];
        for list in [whole, parts] {
            titles.extend(self.push(trakt, "sync/ratings", "rating", "rating", &list, |v| v.to_string(), report).await?);
        }
        report.add("Ratings to Trakt", titles);
        let mut titles = vec![];
        for (i, r) in down {
            plex.rate(&i.key, r).await?;
            self.agree("rating", &[(i.keys()[0].clone(), &i.key, r.to_string())]).await?;
            titles.push(i.label());
        }
        report.add("Ratings to Plex", titles);
        Ok(())
    }

    /// Sends items to Trakt in batches. Every batch is recorded right away so that it is not sent again after an outage.
    #[allow(clippy::too_many_arguments)]
    async fn push(&self, trakt: &Trakt, path: &str, field: &str, what: &str, list: &[(&Item, Value)], value: impl Fn(&Value) -> String, report: &mut Report) -> Result<Vec<String>> {
        let (mut done, mut missing) = (vec![], vec![]);
        for part in list.chunks(100) {
            let bad = unknown(&trakt.post(path, &body(part, field)).await?);
            let mut rows = vec![];
            for (i, v) in part {
                let lost = is_unknown(i, &bad);
                if lost { &mut missing } else { &mut done }.push(i.label());
                rows.push((i.keys()[0].clone(), i.key.as_str(), if lost { format!("nf:{}", time::now()) } else { value(v) }));
            }
            self.agree(what, &rows).await?;
        }
        if !missing.is_empty() {
            let first = missing.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
            report.notes.push(if missing.len() > 5 { format!("Trakt does not know: {first} and {} more", missing.len() - 5) } else { format!("Trakt does not know: {first}") });
        }
        Ok(done)
    }

    async fn sync_wanted(&self, trakt: &Trakt, items: &[Item], write: bool, report: &mut Report) -> Result<()> {
        let (plex, whole) = self.plex_wanted().await?;
        let mut there = vec![];
        for (path, name, kind) in [("movies", "movie", Kind::Movie), ("shows", "show", Kind::Series)] {
            there.extend(trakt.all(&format!("sync/watchlist/{path}"), "", 250).await?.iter().map(|x| &x[name]).map(|m| Wanted {
                kind, ids: Ids::trakt(&m["ids"]), title: m["title"].as_str().unwrap_or_default().into(), year: m["year"].as_i64(), key: String::new(),
            }));
        }
        let last = self.agreed("watchlist").await?;
        let mut m = compare(&plex, &there, &last);
        let base = last.values().filter(|l| l.unknown().is_none()).count();
        // An outage of one side looks the same as an emptied list.
        let many = |n: usize| n > (base / 3).max(5) || (n > 2 && n == base);
        if many(m.off_trakt.len()) || many(m.off_plex.len()) {
            report.notes.push(format!("Many titles disappeared from the Watchlist at once ({}), nothing was removed", m.off_trakt.len().max(m.off_plex.len())));
            (m.off_trakt, m.off_plex) = (vec![], vec![]);
        }
        if !whole {
            // An incomplete list from Plex must not remove anything or add it back.
            report.notes.push("The Plex Watchlist did not load completely".into());
            (m.off_trakt, m.to_plex) = (vec![], vec![]);
        }
        if write && whole {
            for k in &m.gone {
                sqlx::query("DELETE FROM synced WHERE what = 'watchlist' AND key = ?").bind(k).execute(&self.store.db).await?;
            }
        }
        let names = |l: &[Wanted]| l.iter().map(|w| w.title.clone()).collect::<Vec<_>>();
        if !write {
            for (what, list) in [("To the Trakt Watchlist", &m.to_trakt), ("To the Plex Watchlist", &m.to_plex), ("Off the Trakt Watchlist", &m.off_trakt), ("Off the Plex Watchlist", &m.off_plex)] {
                report.add(what, names(list));
            }
            return Ok(());
        }
        let row = |w: &Wanted, v: &str| (w.keys()[0].clone(), "", v.to_string());
        self.agree("watchlist", &m.agreed.into_iter().map(|k| (k, "", "1".to_string())).collect::<Vec<_>>()).await?;
        for (path, list) in [("sync/watchlist", &m.to_trakt), ("sync/watchlist/remove", &m.off_trakt)] {
            if list.is_empty() {
                continue;
            }
            let of = |kind| list.iter().filter(|w| w.kind == kind).map(|w| json!({"ids": w.ids.json()})).collect::<Vec<_>>();
            let bad = unknown(&trakt.post(path, &json!({"movies": of(Kind::Movie), "shows": of(Kind::Series)})).await?);
            if path == "sync/watchlist" {
                let lost = |w: &Wanted| w.keys().iter().any(|k| bad.contains(k));
                self.agree("watchlist", &list.iter().map(|w| row(w, &if lost(w) { format!("nf:{}", time::now()) } else { "1".into() })).collect::<Vec<_>>()).await?;
                report.add("To the Trakt Watchlist", names(&list.iter().filter(|w| !lost(w)).cloned().collect::<Vec<_>>()));
            } else {
                self.forget_wanted(list).await?;
                report.add("Off the Trakt Watchlist", names(list));
            }
        }
        let mut added = vec![];
        for w in &m.to_plex {
            // What is in the library has the catalogue key right away.
            let own = items.iter().find(|i| i.part.is_none() && i.kind == w.kind && i.keys().iter().any(|k| w.keys().contains(k))).and_then(|i| i.guid.strip_prefix("plex://")?.rsplit('/').next().map(String::from));
            let key = match own { Some(k) => Some(k), None => self.plex_lookup(w).await? };
            match key {
                Some(k) => {
                    self.plex_want(&k, true).await?;
                    self.agree("watchlist", &[row(w, "1")]).await?;
                    added.push(w.title.clone());
                }
                None => {
                    self.agree("watchlist", &[row(w, &format!("nf:{}", time::now()))]).await?;
                    report.notes.push(format!("Plex does not know: {}", w.title));
                }
            }
        }
        report.add("To the Plex Watchlist", added);
        for w in &m.off_plex {
            self.plex_want(&w.key, false).await?;
            self.forget_wanted(std::slice::from_ref(w)).await?;
        }
        report.add("Off the Plex Watchlist", names(&m.off_plex));
        Ok(())
    }

    async fn forget_wanted(&self, list: &[Wanted]) -> Result<()> {
        for k in list.iter().flat_map(Wanted::keys) {
            sqlx::query("DELETE FROM synced WHERE what = 'watchlist' AND key = ?").bind(k).execute(&self.store.db).await?;
        }
        Ok(())
    }

    /// What is missing for the synchronisation to work.
    pub(crate) async fn sync_link(&self, s: &Settings) -> Result<Link> {
        if s.plex_url.is_empty() {
            return Ok(Link::Missing("Plex is not set up"));
        }
        Ok(match self.trakt_account(s).await? {
            None => Link::Missing("Trakt is not connected"),
            Some(a) if a.lost => Link::Lost,
            Some(_) => Link::Ready,
        })
    }

    /// A job from the scheduler. Without a connection the switch turns itself off, so that a later connection does not start anything without asking.
    pub async fn sync_tick(&self, s: &Settings) -> Result<()> {
        if !s.sync_on {
            return Ok(());
        }
        match self.sync_link(s).await? {
            Link::Missing(_) => self.sync_stop().await?,
            Link::Lost => {}
            Link::Ready => if self.store.due("sync", EVERY).await? {
                let _ = self.sync_later(true).await;
            },
        }
        Ok(())
    }

    /// Turns the synchronisation off and forgets a result that no longer applies.
    pub(crate) async fn sync_stop(&self) -> Result<()> {
        Settings::update(&self.store, json!({"sync_on": false})).await?;
        sqlx::query("DELETE FROM setting WHERE key = 'sync_report'").execute(&self.store.db).await?;
        Ok(())
    }

    /// A regular run. An error shows up in Events and on the Status page.
    pub async fn sync_later(&self, write: bool) -> Result<()> {
        match self.sync_link(&Settings::load(&self.store).await?).await? {
            Link::Missing(what) => anyhow::bail!(what),
            Link::Lost => anyhow::bail!("Trakt revoked the access, sign in again"),
            Link::Ready => {}
        }
        ensure!(!self.sync_runs(), "A sync is already running");
        let app = self.clone();
        tokio::spawn(async move {
            if let Err(e) = app.sync(write).await && write {
                app.store.trouble("Trakt", &e).await;
            }
        });
        Ok(())
    }

    fn sync_runs(&self) -> bool {
        self.trakt.busy.try_lock().is_err()
    }

    /// The state for the settings, without the accesses.
    pub async fn sync_state(&self) -> Result<Value> {
        let s = Settings::load(&self.store).await?;
        let account = self.trakt_account(&s).await?;
        let libraries = match Plex::new(&s) { Ok(p) => tokio::time::timeout(Duration::from_secs(8), p.libraries()).await.ok().and_then(Result::ok), Err(_) => None };
        Ok(json!({
            "trakt": account.as_ref().map(|a| &a.name), "lost": account.is_some_and(|a| a.lost),
            "plex": !s.plex_url.is_empty(), "watchlist": self.plex_account().await?.is_some(),
            "libraries": libraries.unwrap_or_default().into_iter().map(|l| l.title).collect::<Vec<_>>(),
            "running": self.sync_runs(), "preview": *self.trakt.preview.lock().await,
            "last": self.store.json::<Report>("sync_report").await?,
        }))
    }
}

/// Checks that the library could be loaded whole.
pub(crate) fn complete(got: usize, total: Option<i64>) -> Result<()> {
    ensure!(total.is_none_or(|t| got as i64 >= t), "Plex did not return the whole library");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn last(item: &str, value: &str) -> Agreed {
        Agreed { item: item.into(), value: value.into() }
    }

    fn movie(tmdb: i64) -> Wanted {
        Wanted { kind: Kind::Movie, ids: Ids { tmdb: Some(tmdb), ..Default::default() }, title: tmdb.to_string(), year: None, key: String::new() }
    }

    #[test]
    fn numbers_from_plex() {
        let v = json!({"guid": "plex://movie/abc", "Guid": [{"id": "imdb://tt1160419"}, {"id": "tmdb://438631"}, {"id": "tvdb://x"}]});
        assert_eq!(Ids::plex(&v), Ids { tmdb: Some(438631), imdb: Some("tt1160419".into()), tvdb: None });
        assert_eq!(Ids::plex(&json!({"guid": "com.plexapp.agents.themoviedb://603?lang=sk"})).tmdb, Some(603));
        assert_eq!(Ids::plex(&json!({"guid": "com.plexapp.agents.thetvdb://121361/6/1?lang=en"})).tvdb, Some(121361));
        assert_eq!(Ids::plex(&json!({"guid": "local://55"})), Ids::default());
    }

    #[test]
    fn watched() {
        assert_eq!(seen(true, Some(false), "1", None), Step::ToTrakt);
        assert_eq!(seen(true, Some(false), "1", Some(&last("1", "1"))), Step::Nothing, "not sent twice");
        assert_eq!(seen(true, Some(true), "1", None), Step::Agree);
        assert_eq!(seen(false, Some(true), "1", None), Step::ToPlex);
        assert_eq!(seen(false, Some(true), "1", Some(&last("1", "1"))), Step::Nothing, "marked as unwatched on purpose");
        assert_eq!(seen(false, Some(true), "2", Some(&last("1", "1"))), Step::ToPlex, "a movie added again");
        assert_eq!(seen(true, None, "1", None), Step::Nothing, "a series started over");
        assert_eq!(seen(true, Some(false), "1", Some(&last("1", &format!("nf:{}", time::now())))), Step::Nothing);
        assert_eq!(seen(true, Some(false), "1", Some(&last("1", "nf:5"))), Step::ToTrakt);
    }

    #[test]
    fn ratings() {
        assert_eq!(rated(Some(8), None, "1", None), Step::ToTrakt);
        assert_eq!(rated(None, Some(8), "1", None), Step::ToPlex);
        assert_eq!(rated(Some(8), Some(6), "1", None), Step::ToTrakt, "without common ground Plex wins");
        assert_eq!(rated(Some(8), Some(6), "1", Some(&last("1", "8"))), Step::ToPlex, "zmenil sa Trakt");
        assert_eq!(rated(Some(8), Some(6), "1", Some(&last("1", "6"))), Step::ToTrakt, "zmenil sa Plex");
        assert_eq!(rated(None, Some(8), "1", Some(&last("1", "8"))), Step::Nothing, "removed in Plex");
        assert_eq!(rated(None, Some(8), "2", Some(&last("1", "8"))), Step::ToPlex);
        assert_eq!(rated(Some(8), Some(8), "1", Some(&last("1", "8"))), Step::Nothing);
    }

    #[test]
    fn body_and_unknown_items() {
        let item = |part, kind, tmdb| Item { kind, key: "1".into(), ids: Ids { tmdb: Some(tmdb), ..Default::default() }, part, title: "X".into(), guid: String::new(), seen: true, seen_at: None, rating: None };
        let (a, b, c) = (item(None, Kind::Movie, 5), item(Some((1, 2)), Kind::Series, 8), item(Some((1, 3)), Kind::Series, 8));
        let v = body(&[(&a, json!("x")), (&b, json!("y")), (&c, json!("z"))], "watched_at");
        assert_eq!(v, json!({"movies": [{"ids": {"tmdb": 5}, "watched_at": "x"}], "shows": [{"ids": {"tmdb": 8}, "seasons": [{"number": 1, "episodes": [{"number": 2, "watched_at": "y"}, {"number": 3, "watched_at": "z"}]}]}]}));
        let bad = unknown(&json!({"not_found": {"movies": [], "shows": [{"ids": {"tmdb": 8}, "seasons": [{"number": 1, "episodes": [{"number": 3}]}]}]}}));
        assert_eq!((is_unknown(&a, &bad), is_unknown(&b, &bad), is_unknown(&c, &bad)), (false, false, true));
        assert!(is_unknown(&b, &unknown(&json!({"not_found": {"shows": [{"ids": {"tmdb": 8}}]}}))));
    }

    #[test]
    fn watchlist() {
        let base: HashMap<_, _> = [("movie:tmdb:3".to_string(), last("", "1")), ("movie:tmdb:4".to_string(), last("", "1")), ("movie:tmdb:9".to_string(), last("", "1"))].into();
        let m = compare(&[movie(1), movie(2), movie(3)], &[movie(2), movie(4), movie(5)], &base);
        let ids = |l: &[Wanted]| l.iter().map(|w| w.ids.tmdb.unwrap()).collect::<Vec<_>>();
        assert_eq!((ids(&m.to_trakt), ids(&m.to_plex), ids(&m.off_plex), ids(&m.off_trakt)), (vec![1], vec![5], vec![3], vec![4]));
        assert_eq!((m.agreed, m.gone), (vec!["movie:tmdb:2".to_string()], vec!["movie:tmdb:9".to_string()]));
    }
}
