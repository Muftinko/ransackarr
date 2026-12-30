//! Data about movies and series from TMDB in the interface language. Slovak falls back to Czech.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Movie,
    Series,
}

impl Kind {
    pub fn name(self) -> &'static str {
        if self == Kind::Movie { "movie" } else { "series" }
    }
    fn path(self) -> &'static str {
        if self == Kind::Movie { "movie" } else { "tv" }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hit {
    pub kind: Kind,
    pub tmdb_id: i64,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<i64>,
    pub poster: Option<String>,
    pub overview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Person {
    pub name: String,
    pub role: Option<String>,
    pub photo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeasonInfo {
    pub number: i64,
    pub episodes: i64,
}

fn english() -> String {
    "en".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Details {
    /// The language of titles and descriptions. Data stored before version 1.3 is Slovak.
    #[serde(default = "english")]
    pub lang: String,
    pub kind: Kind,
    pub tmdb_id: i64,
    pub tvdb_id: Option<i64>,
    pub imdb_id: Option<String>,
    /// The English title, for Slovak and Czech titles the original one.
    pub title: String,
    pub original_title: Option<String>,
    /// The title in the interface language, for Slovak also a Czech one, if it differs from the main title.
    pub local_title: Option<String>,
    /// All names a title can have on a tracker.
    pub titles: Vec<String>,
    pub year: Option<i64>,
    pub date: Option<String>,
    /// When the movie is available digitally or on a disc, not only in cinemas.
    #[serde(default)]
    pub available: Option<String>,
    pub overview: Option<String>,
    pub runtime: Option<i64>,
    pub genres: Vec<String>,
    pub rating: Option<f64>,
    pub votes: i64,
    /// The directors of a movie or the creators of a series.
    pub makers: Vec<String>,
    pub cast: Vec<Person>,
    /// The crew, the most important first. Data stored before version 0.7 does not have this key.
    #[serde(default)]
    pub crew: Vec<Person>,
    pub trailer: Option<String>,
    pub similar: Vec<Hit>,
    pub poster: Option<String>,
    pub fanart: Option<String>,
    pub ended: bool,
    pub seasons: Vec<SeasonInfo>,
    /// A movie series. Data stored before version 0.6 does not have this key.
    #[serde(default)]
    pub collection: Option<CollectionRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionRef {
    pub tmdb_id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Collection {
    #[serde(default = "english")]
    pub lang: String,
    pub tmdb_id: i64,
    pub name: String,
    pub overview: Option<String>,
    pub fanart: Option<String>,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Part {
    #[serde(flatten)]
    pub hit: Hit,
    /// The cinema release.
    pub date: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EpisodeInfo {
    pub season: i64,
    pub number: i64,
    pub title: Option<String>,
    pub date: Option<String>,
}

#[derive(Clone)]
pub struct Tmdb {
    http: reqwest::Client,
    base: String,
    token: String,
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}
fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn names(v: &Value) -> Vec<String> {
    array(v).iter().filter_map(|x| text(&x["name"])).collect()
}
fn image(v: &Value) -> Option<String> {
    text(v).map(|p| format!("https://image.tmdb.org/t/p/original{p}"))
}
/// A date without a time in the same form the rest of the database uses.
/// The number of days since 1970 from a YYYY-MM-DD date.
pub fn days(date: &str) -> Option<i64> {
    let mut p = date.get(..10)?.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    Some(era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * m + 2) / 5 + d - 1 - 719_468)
}

pub(crate) fn from_days(n: i64) -> String {
    let z = n + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    format!("{:04}-{m:02}-{d:02}T00:00:00Z", yoe + era * 400 + i64::from(m <= 2))
}

/// A digital (4) or physical (5) release. When TMDB does not know it, 90 days after cinemas, the same as Radarr.
fn available(v: &Value) -> Option<String> {
    let release = array(&v["release_dates"]["results"]).iter().flat_map(|c| array(&c["release_dates"]))
        .filter(|r| matches!(r["type"].as_i64(), Some(4 | 5)))
        .filter_map(|r| r["release_date"].as_str().and_then(days)).min();
    release.or_else(|| Some(days(v["release_date"].as_str()?)? + 90)).map(from_days)
}

fn date(v: &Value) -> Option<String> {
    text(v).filter(|d| d.len() == 10).map(|d| format!("{d}T00:00:00Z"))
}
fn year(date: &Value) -> Option<i64> {
    date.as_str()?.get(..4)?.parse().ok()
}

fn hit(v: &Value, kind: Kind) -> Option<Hit> {
    let (title, original, released) = match kind {
        Kind::Movie => (&v["title"], &v["original_title"], &v["release_date"]),
        Kind::Series => (&v["name"], &v["original_name"], &v["first_air_date"]),
    };
    let title = text(title).or_else(|| text(original))?;
    Some(Hit {
        kind,
        tmdb_id: v["id"].as_i64()?,
        original_title: text(original).filter(|o| *o != title),
        title,
        year: year(released),
        poster: image(&v["poster_path"]),
        overview: text(&v["overview"]),
    })
}

/// Trailer languages, the most suitable first.
fn voices(lang: &str) -> &'static str {
    match lang { "sk" => "sk,cs,en", "de" => "de,en", "it" => "it,en", "es" => "es,en", _ => "en" }
}

/// A title made in the interface language has its name in the original one.
fn own_name(v: &Value, lang: &str, original: &Option<String>) -> Option<String> {
    original.clone().filter(|_| v["original_language"] == lang)
}

fn details(v: &Value, kind: Kind, lang: &str) -> Option<Details> {
    let movie = kind == Kind::Movie;
    let base = hit(v, kind)?;
    let name_key = if movie { "title" } else { "name" };
    let translated = |lang: &str, key: &str| {
        array(&v["translations"]["translations"]).iter().filter(|t| t["iso_639_1"] == lang).find_map(|t| text(&t["data"][key]))
    };
    let original = text(&v[if movie { "original_title" } else { "original_name" }]);
    let own = matches!(v["original_language"].as_str(), Some("sk" | "cs" | "en"));
    let title = if own { original.clone() } else { translated("en", name_key) }
        .or_else(|| original.clone())
        .unwrap_or_else(|| base.title.clone());

    let (sk, cs) = (translated("sk", name_key), translated("cs", name_key));
    let mut titles: Vec<String> = vec![];
    let alternatives = &v["alternative_titles"][if movie { "titles" } else { "results" }];
    let alternatives = array(alternatives)
        .iter()
        .filter(|t| matches!(t["iso_3166_1"].as_str(), Some("SK" | "CZ" | "US" | "GB")) || t["iso_3166_1"].as_str().is_some_and(|c| c.eq_ignore_ascii_case(lang)))
        .filter_map(|t| text(&t["title"]));
    let mine = translated(lang, name_key).filter(|_| !["sk", "en"].contains(&lang));
    let local = if lang == "sk" { sk.clone().or(cs.clone()) } else { mine.clone().or_else(|| own_name(v, lang, &original)) };
    for t in [Some(title.clone()), original.clone(), sk, cs, mine].into_iter().flatten().chain(alternatives) {
        if !titles.contains(&t) {
            titles.push(t);
        }
    }

    let credits = &v[if movie { "credits" } else { "aggregate_credits" }];
    let cast = array(&credits["cast"]).iter().take(18).filter_map(|p| {
        let role = if movie { text(&p["character"]) } else { text(&p["roles"][0]["character"]) };
        Some(Person { name: text(&p["name"])?, role, photo: image(&p["profile_path"]) })
    });
    let makers = if movie {
        array(&credits["crew"]).iter().filter(|c| c["job"] == "Director").filter_map(|c| text(&c["name"])).collect()
    } else {
        names(&v["created_by"])
    };
    let videos = array(&v["videos"]["results"]);
    let trailer = voices(lang).split(',').find_map(|l| {
        videos.iter().find(|x| x["site"] == "YouTube" && x["type"] == "Trailer" && x["iso_639_1"] == l)
    });
    let released = &v[if movie { "release_date" } else { "first_air_date" }];

    Some(Details {
        kind,
        tmdb_id: base.tmdb_id,
        tvdb_id: v["external_ids"]["tvdb_id"].as_i64().filter(|i| *i > 0),
        imdb_id: text(&v["external_ids"]["imdb_id"]),
        lang: lang.into(),
        local_title: local.filter(|t| *t != title),
        original_title: original.filter(|o| *o != title),
        title,
        titles,
        year: base.year,
        date: date(released),
        available: movie.then(|| available(v)).flatten(),
        overview: translated(lang, "overview").or_else(|| translated("cs", "overview").filter(|_| lang == "sk")).or_else(|| translated("en", "overview")).or(base.overview),
        runtime: v["runtime"].as_i64().or_else(|| v["episode_run_time"][0].as_i64()).filter(|r| *r > 0),
        genres: names(&v["genres"]),
        rating: v["vote_average"].as_f64().filter(|r| *r > 0.0),
        votes: v["vote_count"].as_i64().unwrap_or(0),
        makers,
        cast: cast.collect(),
        crew: crew(v, credits, movie),
        // The key goes into a link, so only the characters YouTube uses get through.
        trailer: trailer
            .and_then(|x| text(&x["key"]))
            .filter(|k| k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .map(|k| format!("https://www.youtube.com/watch?v={k}")),
        similar: array(&v["recommendations"]["results"]).iter().take(12).filter_map(|x| hit(x, kind)).collect(),
        poster: base.poster,
        fanart: image(&v["backdrop_path"]),
        ended: matches!(v["status"].as_str(), Some("Ended" | "Canceled")),
        seasons: array(&v["seasons"])
            .iter()
            .filter_map(|s| Some(SeasonInfo { number: s["season_number"].as_i64()?, episodes: s["episode_count"].as_i64()? }))
            .collect(),
        collection: v["belongs_to_collection"]["id"].as_i64().zip(text(&v["belongs_to_collection"]["name"])).map(|(tmdb_id, name)| CollectionRef { tmdb_id, name }),
    })
}

const JOBS: [(&str, &str); 19] = [
    ("Creator", "Creator"), ("Director", "Director"), ("Screenplay", "Screenplay"), ("Writer", "Screenplay"), ("Story", "Story"), ("Novel", "Novel"), ("Characters", "Characters"),
    ("Original Music Composer", "Composer"), ("Director of Photography", "Cinematography"), ("Editor", "Editing"), ("Producer", "Producer"), ("Executive Producer", "Executive Producer"),
    ("Production Design", "Production Design"), ("Costume Design", "Costume Design"), ("Casting", "Casting"), ("Art Direction", "Art Direction"), ("Visual Effects Supervisor", "Visual Effects"),
    ("Sound Designer", "Sound"), ("Animation Director", "Animation direction"),
];

/// Every person once with all their jobs, ordered by the importance of the job.
fn crew(v: &Value, credits: &Value, movie: bool) -> Vec<Person> {
    let mut rows: Vec<(usize, &Value)> = array(&v["created_by"]).iter().map(|p| (0, p)).collect();
    for p in array(&credits["crew"]) {
        let jobs: Vec<&str> = if movie { p["job"].as_str().into_iter().collect() } else { array(&p["jobs"]).iter().filter_map(|j| j["job"].as_str()).collect() };
        rows.extend(jobs.into_iter().filter_map(|j| Some((JOBS.iter().position(|x| x.0 == j)?, p))));
    }
    rows.sort_by_key(|r| r.0);
    let mut out: Vec<Person> = vec![];
    for (i, p) in rows {
        let Some(name) = text(&p["name"]) else { continue };
        let job = JOBS[i].1;
        match out.iter_mut().find(|o| o.name == name) {
            Some(o) => {
                let role = o.role.get_or_insert_default();
                if !role.split(", ").any(|r| r == job) {
                    *role = format!("{role}, {job}");
                }
            }
            None => out.push(Person { name, role: Some(job.into()), photo: image(&p["profile_path"]) }),
        }
    }
    out.truncate(18);
    out
}

fn collection(v: &Value, lang: &str) -> Option<Collection> {
    let mut parts: Vec<Part> = array(&v["parts"]).iter().filter(|p| p["adult"] != true).filter_map(|p| Some(Part { hit: hit(p, Kind::Movie)?, date: date(&p["release_date"]) })).collect();
    // Movies without a date have not come out yet, they belong at the end.
    parts.sort_by_key(|p| (p.date.is_none(), p.date.clone()));
    Some(Collection { lang: lang.into(), tmdb_id: v["id"].as_i64()?, name: text(&v["name"])?, overview: text(&v["overview"]), fanart: image(&v["backdrop_path"]), parts })
}

/// The connection in use. The token can be entered while the app is running.
pub struct Link {
    base: String,
    now: std::sync::RwLock<Option<Tmdb>>,
}

impl Link {
    pub fn new(base: &str, now: Option<Tmdb>) -> Self {
        Self { base: base.into(), now: std::sync::RwLock::new(now) }
    }

    pub fn get(&self) -> Option<Tmdb> {
        self.now.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set(&self, t: Tmdb) {
        *self.now.write().unwrap_or_else(|e| e.into_inner()) = Some(t);
    }

    /// Tries a new token without using it yet.
    pub async fn check(&self, token: &str) -> Result<Tmdb> {
        let token = token.trim();
        if token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("This is the short API key, copy the API Read Access Token below it");
        }
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
            bail!("The TMDB token is not valid");
        }
        let t = Tmdb::new(token, &self.base)?;
        match t.ping().await {
            Err(e) if e.is::<reqwest::Error>() => bail!("TMDB does not answer, try again in a moment"),
            r => r.map(|()| t),
        }
    }
}

impl Tmdb {
    pub fn new(token: &str, base: &str) -> Result<Self> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(12)).build()?;
        Ok(Self { http, base: base.trim_end_matches('/').into(), token: token.trim().into() })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let res = self.http.get(format!("{}/{path}", self.base)).bearer_auth(&self.token).query(query).send().await?;
        match res.status().as_u16() {
            200 => Ok(res.json().await?),
            401 => bail!("TMDB refused the token"),
            404 => bail!("TMDB does not know the title"),
            429 => bail!("TMDB has too many requests, try again in a moment"),
            s => bail!("TMDB returned status {s}"),
        }
    }

    /// Checks the connection and the token.
    pub async fn ping(&self) -> Result<()> {
        self.get("configuration", &[]).await.map(|_| ())
    }

    pub async fn search(&self, text: &str, lang: &str) -> Result<Vec<Hit>> {
        let v = self.get("search/multi", &[("query", text), ("language", crate::lang::tag(lang)), ("include_adult", "false")]).await?;
        Ok(array(&v["results"])
            .iter()
            .filter_map(|x| match x["media_type"].as_str()? {
                "movie" => hit(x, Kind::Movie),
                "tv" => hit(x, Kind::Series),
                _ => None,
            })
            .collect())
    }

    pub async fn details(&self, kind: Kind, id: i64, lang: &str) -> Result<Details> {
        let credits = if kind == Kind::Movie { "credits" } else { "aggregate_credits" };
        let dates = if kind == Kind::Movie { ",release_dates" } else { "" };
        let extra = format!("{credits}{dates},translations,alternative_titles,videos,recommendations,external_ids");
        let v = self
            .get(
                &format!("{}/{id}", kind.path()),
                &[("language", crate::lang::tag(lang)), ("append_to_response", &extra), ("include_video_language", voices(lang))],
            )
            .await?;
        details(&v, kind, lang).context("TMDB returned incomplete data")
    }

    /// The numbers of titles from a list in the order TMDB gives them.
    pub async fn list(&self, kind: Kind, source: &str, value: &str, limit: usize) -> Result<Vec<i64>> {
        let path = match source {
            "trending" => format!("trending/{}/week", kind.path()),
            "tmdb" => format!("list/{value}"),
            s => format!("{}/{s}", kind.path()),
        };
        let mut out = vec![];
        for page in 1..=20 {
            let v = self.get(&path, &[("page", &page.to_string())]).await?;
            let list = array(&v[if source == "tmdb" { "items" } else { "results" }]);
            // A custom list can mix movies and series.
            out.extend(list.iter().filter(|x| x["media_type"].as_str().is_none_or(|m| m == kind.path())).filter_map(|x| x["id"].as_i64()).filter(|i| *i > 0));
            if out.len() >= limit || list.is_empty() || v["total_pages"].as_i64().unwrap_or(1) <= page {
                break;
            }
        }
        out.truncate(limit);
        Ok(out)
    }

    pub async fn collection(&self, id: i64, lang: &str) -> Result<Collection> {
        collection(&self.get(&format!("collection/{id}"), &[("language", crate::lang::tag(lang))]).await?, lang).context("TMDB returned incomplete data")
    }

    pub async fn episodes_in(&self, language: &str, id: i64, seasons: &[SeasonInfo]) -> Result<Vec<EpisodeInfo>> {
        let mut out = vec![];
        // TMDB allows at most 20 seasons attached to one request.
        for chunk in seasons.chunks(20) {
            let keys: Vec<String> = chunk.iter().map(|s| format!("season/{}", s.number)).collect();
            let v = self.get(&format!("tv/{id}"), &[("language", language), ("append_to_response", &keys.join(","))]).await?;
            for key in &keys {
                let list = v[key.as_str()]["episodes"].as_array().with_context(|| format!("TMDB did not return {key}"))?;
                out.extend(list.iter().filter_map(|e| {
                    Some(EpisodeInfo {
                        season: e["season_number"].as_i64()?,
                        number: e["episode_number"].as_i64()?,
                        title: text(&e["name"]),
                        date: date(&e["air_date"]),
                    })
                }));
            }
        }
        Ok(out)
    }
}
