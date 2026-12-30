//! The HTTP server: the API and the embedded web interface.

use crate::{
    lang, login,
    auth::{self, Access, Origin},
    engine::Cache,
    events::Level,
    manage::Assign,
    matcher, notify, parser,
    settings::Settings,
    store::{Scope, Change, Store, Wish},
    tmdb::{Details, Kind},
    tracker::catalog::Edit,
};
use axum::{
    Json, Router,
    extract::{ConnectInfo, Path, Query, Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::json;
use std::{hash::{Hash, Hasher}, net::SocketAddr, sync::Arc};

#[derive(Clone)]
pub struct App {
    pub plex: Arc<crate::plex::Login>,
    pub trakt: Arc<crate::trakt::Login>,
    pub bad: Arc<crate::health::Bad>,
    pub dirs: Arc<crate::files::Dirs>,
    pub store: Store,
    pub access: Arc<Access>,
    pub door: Arc<crate::login::Door>,
    /// A Jellyfin sign-in with a code in progress: the address and the secret number.
    pub quick: Arc<tokio::sync::Mutex<Option<(String, String)>>>,
    /// Without the token everything works except adding titles and the additional data.
    pub tmdb: Arc<crate::tmdb::Link>,
    pub tvmaze: Option<crate::tvmaze::Tvmaze>,
    pub trackers: Arc<crate::tracker::catalog::Pool>,
    pub cache: Arc<tokio::sync::Mutex<Cache>>,
}

pub(crate) struct Fail(anyhow::Error);
impl<E: Into<anyhow::Error>> From<E> for Fail {
    fn from(e: E) -> Self {
        Self(e.into())
    }
}
impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        eprintln!("error: {:#}", self.0);
        (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "Internal server error"}))).into_response()
    }
}
pub(crate) type Api = Result<Response, Fail>;

pub(crate) fn error(status: StatusCode, text: impl Into<String>) -> Response {
    (status, Json(json!({"error": text.into()}))).into_response()
}

fn tmdb_failed(e: anyhow::Error) -> Response {
    eprintln!("tmdb: {e:#}");
    // Details of a network error belong in the log, not in the interface.
    let text = if e.is::<reqwest::Error>() { "TMDB does not answer, try again later".into() } else { e.to_string() };
    error(StatusCode::BAD_GATEWAY, text)
}

impl App {
    /// Data from the database if it is fresh, otherwise from TMDB. During an outage old data will do.
    pub async fn details(&self, kind: Kind, id: i64) -> anyhow::Result<Details> {
        let saved = self.store.meta(kind, id).await?;
        let s = Settings::load(&self.store).await?;
        if let Some((d, true)) = saved.clone() && d.lang == s.lang() {
            return Ok(d);
        }
        let saved = saved.map(|s| s.0);
        let Some(tmdb) = self.tmdb.get() else {
            return saved.ok_or_else(|| anyhow::anyhow!("The TMDB token is missing"));
        };
        match tmdb.details(kind, id, s.lang()).await {
            Ok(d) => {
                self.store.save_meta(&d).await?;
                Ok(d)
            }
            Err(e) => saved.ok_or(e),
        }
    }

    /// Adds a title from TMDB. Returns its number, whether it is new, and its name.
    pub async fn add_title(&self, kind: Kind, tmdb_id: i64, wish: &Wish) -> anyhow::Result<(i64, bool, String)> {
        self.store.check_profile(&wish.quality).await?;
        self.root(kind, wish.root.as_deref()).await?;
        let d = self.details(kind, tmdb_id).await?;
        let episodes = match (kind, self.tmdb.get()) {
            (Kind::Series, Some(t)) => t.episodes_in(lang::tag(&d.lang), d.tmdb_id, &d.seasons).await?,
            _ => vec![],
        };
        let (id, created) = self.store.add(&d, &episodes, wish).await?;
        Ok((id, created, d.title))
    }

    /// A detail from the library is shown even when TMDB does not work.
    async fn optional(&self, kind: Kind, id: Option<i64>) -> Option<Details> {
        let result = self.details(kind, id?).await;
        result.inspect_err(|e| eprintln!("tmdb: {e:#}")).ok()
    }
}

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; \
    img-src 'self' data: https://image.tmdb.org https://artworks.thetvdb.com; manifest-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

pub fn router(app: App) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/app.js", get(script))
        .route("/style.css", get(|| async { asset("text/css", include_str!("../static/style.css")) }))
        .route("/icon.png", get(|| async { picture(include_bytes!("../static/icon.png")) }))
        .route("/touch.png", get(|| async { picture(include_bytes!("../static/touch.png")) }))
        .route("/manifest.webmanifest", get(|| async { asset("application/manifest+json", include_str!("../static/manifest.webmanifest")) }))
        .route("/api/overview", get(overview))
        .route("/api/movies", get(movies))
        .route("/api/movies/{id}", get(movie))
        .route("/api/series", get(series))
        .route("/api/collections", get(collections))
        .route("/api/series/{id}", get(series_one))
        .route("/api/search", get(search))
        .route("/api/tmdb/{kind}/{id}", get(preview))
        .route("/api/add", post(add))
        .route("/api/library/{kind}/{id}", delete(remove).put(change))
        .route("/api/releases", post(releases))
        .route("/api/grab/{id}", post(grab))
        .route("/api/block/{id}", post(block))
        .route("/api/blocklist", get(blocklist).delete(unblock))
        .route("/api/queue", get(queue))
        .route("/api/queue/{hash}", delete(forget).put(retry).post(other))
        .route("/api/scan/{kind}", post(scan))
        .route("/api/adopt", post(adopt))
        .route("/api/movies/{id}/version", delete(remove_version))
        .route("/api/playing", get(playing))
        .route("/api/stats", get(stats))
        .route("/api/cleanup", get(cleanup))
        .route("/api/cleanup/{kind}/{id}", axum::routing::put(keep).delete(unkeep))
        .route("/api/trash", get(trash).delete(empty_trash))
        .route("/api/trash/{kind}/{id}", post(restore).delete(erase))
        .route("/api/seeding/{hash}", delete(stop_seeding))
        .route("/api/plan", get(plan))
        .route("/api/pulse", get(pulse))
        .route("/api/events", get(events))
        .route("/api/profiles", get(profiles).put(save_profiles))
        .route("/api/lists", get(lists).post(save_list))
        .route("/api/lists/{id}", post(run_list).delete(drop_list))
        .route("/api/excluded/{kind}/{id}", delete(allow))
        .route("/api/waiting/{kind}/{id}/{season}", post(wait_no_more).delete(cancel_wait))
        .route("/api/library/{kind}/{id}/refresh", post(refresh_title))
        .route("/api/library/{kind}/{id}/search", post(search_title))
        .route("/api/library/{kind}/{id}/rename", get(rename_plan).post(rename_files))
        .route("/api/library/{kind}/{id}/files", get(title_files).put(assign_file).delete(trash_file))
        .route("/api/move", post(move_titles))
        .route("/api/queue/{hash}/files", get(torrent_files).put(assign_torrent))
        .route("/api/queue/{hash}/claim", post(claim))
        .route("/api/settings", get(settings).put(save_settings))
        .route("/api/test/{what}", post(test))
        .route("/api/run/{job}", post(run))
        .route("/api/trackers", get(trackers).post(add_tracker))
        .route("/api/trackers/{id}", axum::routing::put(edit_tracker).delete(remove_tracker).post(test_tracker))
        .route("/api/trackers/{id}/stats", get(tracker_stats))
        .route("/api/captcha", post(answer_captcha))
        .route("/api/catalog", get(catalog))
        .route("/api/catalog/{id}", get(catalog_one))
        .route("/api/folders", get(folders).post(add_folder).delete(drop_folder))
        .route("/api/browse", get(browse))
        .route("/api/changelog", get(changelog))
        .route("/api/jellyfin/{what}", post(jellyfin_login))
        .route("/api/plex/login", post(plex_login))
        .route("/api/plex/check", post(plex_check))
        .route("/api/plex/server", post(plex_server))
        .route("/api/sync", get(sync_state))
        .route("/api/sync/{what}", post(sync))
        .route("/api/parse", get(parse))
        .route("/api/status", get(status))
        .route("/api/health", get(health))
        .route("/api/backups", get(backups).post(backup))
        .route("/api/backups/{name}", post(restore_backup).delete(drop_backup))
        .route("/api/backups/{name}/check", post(check_backup))
        .route("/calendar.ics", get(ical))
        .merge(login::routes())
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .layer(tower_http::compression::CompressionLayer::new())
        .with_state(app)
}

fn asset(kind: &'static str, body: &'static str) -> Response {
    // The browser always asks, but an unchanged file is not transferred again.
    let mut hash = std::hash::DefaultHasher::new();
    body.hash(&mut hash);
    let tag = format!("W/\"{:x}\"", hash.finish());
    ([(header::CONTENT_TYPE, format!("{kind}; charset=utf-8")), (header::CACHE_CONTROL, "no-cache".into()), (header::ETAG, tag)], body)
        .into_response()
}

fn picture(body: &'static [u8]) -> Response {
    ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "max-age=604800")], body).into_response()
}

fn not_found() -> Response {
    error(StatusCode::NOT_FOUND, "Not found")
}

async fn index(State(app): State<App>, headers: axum::http::HeaderMap) -> Api {
    let mut s = Settings::load(&app.store).await?;
    if s.language.is_empty() {
        let accept = headers.get(header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()).unwrap_or_default();
        s = Settings::update(&app.store, json!({"language": lang::preferred(accept)})).await?;
    }
    Ok(asset("text/html", lang::index(s.lang())))
}

async fn script(State(app): State<App>) -> Api {
    Ok(asset("text/javascript", lang::app(Settings::load(&app.store).await?.lang())))
}

/// Translates the server texts in a finished response.
async fn translate(app: &App, path: &str, res: Response) -> Response {
    let json = res.headers().get(header::CONTENT_TYPE).is_some_and(|t| t.as_bytes().starts_with(b"application/json"));
    let code = Settings::load(&app.store).await.map(|s| s.lang().to_string()).unwrap_or_default();
    if !json || path == "/api/pulse" || ["", "en"].contains(&code.as_str()) {
        return res;
    }
    let (mut head, body) = res.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else { return error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error") };
    let Ok(mut v) = serde_json::from_slice(&bytes) else { return Response::from_parts(head, bytes.into()) };
    let names = ["/api/events", "/api/health", "/api/profiles", "/api/parse"].contains(&path);
    lang::json(&code, &mut v, names);
    head.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(head, v.to_string().into())
}

/// The browser itself reports whether a request came from our page. Apps other than browsers do not send the header.
fn foreign(req: &Request) -> bool {
    let head = |n: &str| req.headers().get(n).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let quiet = matches!(*req.method(), Method::GET | Method::HEAD);
    match head("sec-fetch-site") {
        "" | "same-origin" | "none" => false,
        // Another service on the same server may read, for example the icon.
        "same-site" => !quiet,
        // From a foreign page one can only follow a link here.
        _ => !quiet || (head("sec-fetch-mode") != "navigate" && req.uri().path() != "/icon.png"),
    }
}

async fn guard(State(app): State<App>, ConnectInfo(peer): ConnectInfo<SocketAddr>, mut req: Request, next: Next) -> Response {
    let json = req.headers().get(header::CONTENT_TYPE).is_some_and(|t| t.as_bytes().starts_with(b"application/json"));
    let known = req.headers().get(header::IF_NONE_MATCH).cloned();
    let own = app.networks().await.unwrap_or_default();
    let origin = match app.access.origin(peer.ip(), req.headers(), &own) {
        // Without outside access turned on, the app is only for the local network.
        Origin::Outside(_) if !app.account().await.is_ok_and(|a| a.is_some_and(|a| a.outside)) => Origin::Refused,
        // Without an account anybody at home may create one, but with networks without a password only from those.
        Origin::Home(_) if !(own.is_empty() && app.access.free.is_empty()) && !app.account().await.is_ok_and(|a| a.is_some()) => Origin::Refused,
        o => o,
    };
    let (free, local, ip) = match origin { Origin::Free(ip) => (true, true, Some(ip)), Origin::Home(ip) => (false, true, Some(ip)), Origin::Outside(ip) => (false, false, Some(ip)), Origin::Refused => (false, false, None) };
    let session = if ip.is_some() { app.session(req.headers(), local).await.unwrap_or_default() } else { None };
    if let Some(ip) = ip {
        let host = auth::host(req.headers());
        let secure = app.access.secure(peer.ip(), req.headers());
        req.extensions_mut().insert(login::Who { free, local, secure, session, ip, host });
    }
    let mut res = if ip.is_none() {
        (StatusCode::FORBIDDEN, "Ransackarr is not available from here. With your own domain, set RANSACKARR_HOSTS and RANSACKARR_TRUSTED_PROXIES.").into_response()
    } else if foreign(&req) {
        error(StatusCode::FORBIDDEN, "The request came from another website")
    } else if !matches!(*req.method(), Method::GET | Method::HEAD) && !json {
        // A form on a foreign page must not trigger a change. A browser does not send the JSON type without CORS permission.
        error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Changes are sent as JSON")
    } else if !free && session.is_none() && !login::open(req.uri().path()) && !(local && app.calendar_ok(req.uri()).await) {
        translate(&app, "", error(StatusCode::UNAUTHORIZED, "Sign in")).await
    } else {
        let path = req.uri().path().to_string();
        let res = next.run(req).await;
        let mut res = translate(&app, &path, res).await;
        if known.is_some() && res.headers().get(header::ETAG) == known.as_ref() {
            *res.status_mut() = StatusCode::NOT_MODIFIED;
            *res.body_mut() = axum::body::Body::empty();
            res.headers_mut().remove(header::CONTENT_LENGTH);
        }
        res
    };
    let h = res.headers_mut();
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    res
}

async fn overview(State(app): State<App>) -> Api {
    let s = &app.store;
    Ok(Json(json!({
        "counts": s.counts().await?,
        "upcoming": s.upcoming(8).await?,
        "history": s.history(None, 8).await?,
    }))
    .into_response())
}

async fn movies(State(app): State<App>) -> Api {
    Ok(Json(app.store.movies().await?).into_response())
}

async fn movie(State(app): State<App>, Path(id): Path<i64>) -> Api {
    Ok(match app.store.movie(id).await? {
        Some(m) => {
            let meta = app.optional(Kind::Movie, Some(m.tmdb_id)).await;
            Json(json!({"movie": m, "versions": app.store.versions(id).await?, "media": app.store.media(&m.path).await?, "history": app.store.history(Some(id), 20).await?, "plays": app.plays(Kind::Movie, id).await?, "meta": meta})).into_response()
        },
        None => not_found(),
    })
}

async fn playing(State(app): State<App>) -> Api {
    let on = Settings::load(&app.store).await?.watched;
    Ok(Json(if on { app.playing().await? } else { vec![] }).into_response())
}

async fn stats(State(app): State<App>) -> Api {
    Ok(Json(app.stats().await?).into_response())
}

async fn cleanup(State(app): State<App>) -> Api {
    Ok(Json(app.cleanup().await?).into_response())
}

async fn keep(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    done(app.keep(kind, id, true).await)
}

async fn unkeep(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    done(app.keep(kind, id, false).await)
}

async fn collections(State(app): State<App>) -> Api {
    Ok(Json(app.store.collections().await?).into_response())
}

async fn series(State(app): State<App>) -> Api {
    Ok(Json(json!({"series": app.store.series().await?, "seasons": app.store.seasons().await?})).into_response())
}

async fn series_one(State(app): State<App>, Path(id): Path<i64>) -> Api {
    Ok(match app.store.series_one(id).await? {
        Some(s) => {
            let meta = app.optional(Kind::Series, s.tmdb_id).await;
            Json(json!({"series": s, "episodes": app.store.episodes(id).await?, "plays": app.plays(Kind::Series, id).await?, "media": app.store.media(&s.path).await?, "meta": meta})).into_response()
        },
        None => not_found(),
    })
}

#[derive(Deserialize)]
struct SearchQuery {
    /// Also titles from the library, with their number in it.
    #[serde(default)]
    all: bool,
    q: String,
}

async fn search(State(app): State<App>, Query(q): Query<SearchQuery>) -> Api {
    let Some(tmdb) = app.tmdb.get() else { return Ok(error(StatusCode::SERVICE_UNAVAILABLE, "The TMDB token is missing")) };
    let text = q.q.trim();
    if text.is_empty() || text.len() > 200 {
        return Ok(error(StatusCode::BAD_REQUEST, "Invalid search"));
    }
    let hits = match tmdb.search(text, Settings::load(&app.store).await?.lang()).await {
        Ok(h) => h,
        Err(e) => return Ok(tmdb_failed(e)),
    };
    let (movies, series) = (app.store.owned(Kind::Movie).await?, app.store.owned(Kind::Series).await?);
    let list: Vec<_> = hits.into_iter().filter_map(|h| {
        let owned = if h.kind == Kind::Movie { &movies } else { &series };
        let id = owned.iter().find(|(tmdb, _)| *tmdb == h.tmdb_id).map(|(_, id)| *id);
        // The usual search lists titles from the library separately.
        (q.all || id.is_none()).then(|| {
            let mut v = json!(h);
            v["library_id"] = json!(id);
            v
        })
    }).collect();
    Ok(Json(list).into_response())
}

async fn preview(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    let owned = app.store.owned(kind).await?.into_iter().find(|(tmdb, _)| *tmdb == id).map(|(_, id)| id);
    Ok(match app.details(kind, id).await {
        Ok(d) => Json(json!({"meta": d, "library_id": owned})).into_response(),
        Err(e) => tmdb_failed(e),
    })
}

#[derive(Deserialize)]
struct AddBody {
    kind: Kind,
    tmdb_id: i64,
    #[serde(flatten)]
    wish: Wish,
}

async fn add(State(app): State<App>, Json(b): Json<AddBody>) -> Api {
    if app.tmdb.get().is_none() {
        return Ok(error(StatusCode::SERVICE_UNAVAILABLE, "The TMDB token is missing"));
    }
    let (id, created, title) = match app.add_title(b.kind, b.tmdb_id, &b.wish).await {
        Ok(r) => r,
        Err(e) => return Ok(tmdb_failed(e)),
    };
    if created {
        app.store.say(Level::Info, "Library", format!("Added: {title}")).await;
    }
    let status = if created { StatusCode::CREATED } else { StatusCode::OK };
    Ok((status, Json(json!({"id": id, "created": created}))).into_response())
}

/// With a body deletes a title or files, without it only removes a title that has nothing yet.
async fn remove(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>, body: axum::body::Bytes) -> Api {
    if !body.is_empty() {
        let Ok(how) = serde_json::from_slice::<crate::remove::Removal>(&body) else { return Ok(error(StatusCode::BAD_REQUEST, "Invalid choice")) };
        return Ok(app.remove_title(kind, id, &how).await.map_or_else(failed, |n| Json(json!({"files": n})).into_response()));
    }
    Ok(if app.store.remove(kind, id).await? {
        StatusCode::NO_CONTENT.into_response()
    } else {
        error(StatusCode::CONFLICT, "Only a title added in Ransackarr that has no file yet can be removed")
    })
}

#[derive(Deserialize)]
struct ParseQuery {
    name: String,
}

async fn parse(State(app): State<App>, Query(q): Query<ParseQuery>) -> Api {
    let release = parser::parse(&q.name);
    let library = if release.is_series() { app.store.known_series().await? } else { app.store.known_movies().await? };
    let hit = matcher::find(&release, &library).map(|(id, confidence)| {
        let title = library.iter().find(|k| k.id == id).map(|k| k.titles[0].clone());
        json!({"id": id, "title": title, "confidence": confidence})
    });
    let s = Settings::load(&app.store).await?;
    let tier = crate::profile::tier(release.resolution.map_or(0, i64::from), release.source);
    let profiles: Vec<_> = app.store.profiles().await?.iter().map(|p| json!({"name": p.name, "allowed": p.rank(tier).is_some(), "enough": p.enough(tier)})).collect();
    let bonus = crate::profile::score(&s.rules, &q.name, &release);
    Ok(Json(json!({"release": release, "match": hit, "tier": crate::profile::label(tier), "bonus": bonus, "profiles": profiles})).into_response())
}

async fn status(State(app): State<App>) -> Api {
    let mut roots = vec![];
    for kind in [Kind::Movie, Kind::Series] {
        roots.extend(app.roots(kind).await?.into_iter().map(|r| json!({"kind": kind, "path": r.path})));
    }
    let list = |n: &[ipnet::IpNet]| n.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    Ok(Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "local_networks": list(&app.access.free),
        "trusted_proxies": list(&app.access.proxies),
        "roots": roots,
        "tmdb": app.tmdb.get().is_some(),
        "update": app.update_ready().await?,
    }))
    .into_response())
}

/// An error the user should see. The chain of causes goes only to the log.
pub(crate) fn failed(e: anyhow::Error) -> Response {
    eprintln!("error: {e:#}");
    error(StatusCode::BAD_GATEWAY, e.to_string())
}

async fn change(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>, Json(c): Json<Change>) -> Api {
    Ok(if app.store.change(kind, id, &c).await? { StatusCode::NO_CONTENT.into_response() } else { not_found() })
}

#[derive(Deserialize)]
struct ReleaseQuery {
    kind: Kind,
    id: i64,
    season: Option<i64>,
    episode: Option<i64>,
    /// Show versions of what is already in the library too.
    #[serde(default)]
    all: bool,
}

async fn releases(State(app): State<App>, Json(q): Json<ReleaseQuery>) -> Api {
    let Some(target) = app.store.target(q.kind, q.id, q.season, q.episode, if q.all { Scope::All } else { Scope::Missing }).await? else {
        return Ok(error(StatusCode::CONFLICT, "Nothing to search for, nothing aired is missing"));
    };
    Ok(match app.find(&target, q.episode, crate::tracker::Use::Manual).await {
        Ok(list) => Json(list).into_response(),
        Err(e) => failed(e),
    })
}

#[derive(Deserialize)]
struct Grab {
    /// Without a value the choice from the settings applies.
    seed: Option<bool>,
}

async fn grab(State(app): State<App>, Path(id): Path<u64>, Json(g): Json<Grab>) -> Api {
    Ok(match app.grab(id, g.seed).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => failed(e),
    })
}

async fn block(State(app): State<App>, Path(id): Path<u64>) -> Api {
    let (found, _) = match app.cached(id).await {
        Ok(f) => f,
        Err(e) => return Ok(failed(e)),
    };
    app.store.block(&found.guid, &found.title).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn blocklist(State(app): State<App>) -> Api {
    Ok(Json(app.store.blocklist().await?).into_response())
}

#[derive(Deserialize)]
struct Unblock {
    guid: String,
}

async fn unblock(State(app): State<App>, Json(b): Json<Unblock>) -> Api {
    app.store.unblock(&b.guid).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn pulse(State(app): State<App>) -> Api {
    Ok(Json(app.pulse().await?).into_response())
}

#[derive(Deserialize)]
struct EventQuery {
    level: Option<String>,
}

async fn events(State(app): State<App>, Query(q): Query<EventQuery>) -> Api {
    Ok(Json(app.events(q.level.as_deref()).await?).into_response())
}

async fn profiles(State(app): State<App>) -> Api {
    let tiers: Vec<_> = crate::profile::TIERS.iter().map(|t| json!([t.0, t.1])).collect();
    Ok(Json(json!({"profiles": app.store.profiles().await?, "tiers": tiers})).into_response())
}

async fn save_profiles(State(app): State<App>, Json(mut list): Json<Vec<crate::profile::Profile>>) -> Api {
    // A name the page got translated comes back unchanged.
    let s = Settings::load(&app.store).await?;
    if s.lang() != "en" {
        let saved = app.store.profiles().await?;
        for p in &mut list {
            if let Some(old) = saved.iter().find(|o| o.id == p.id && lang::tr(s.lang(), &o.name) == p.name) {
                p.name = old.name.clone();
            }
        }
    }
    done(app.store.save_profiles(&list).await)
}

async fn lists(State(app): State<App>) -> Api {
    let excluded: Vec<_> = app.store.excluded().await?.into_iter().map(|(kind, id, title)| json!({"kind": kind, "tmdb_id": id, "title": title})).collect();
    Ok(Json(json!({"lists": app.store.lists().await?, "excluded": excluded})).into_response())
}

async fn save_list(State(app): State<App>, Json(l): Json<crate::lists::List>) -> Api {
    Ok(app.store.save_list(l).await.map_or_else(failed, |id| Json(json!({"id": id})).into_response()))
}

async fn drop_list(State(app): State<App>, Path(id): Path<i64>) -> Api {
    done(app.store.drop_list(id).await)
}

async fn run_list(State(app): State<App>, Path(id): Path<i64>) -> Api {
    Ok(app.import_lists(Some(id)).await.map_or_else(failed, |n| Json(json!({"added": n})).into_response()))
}

async fn allow(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    done(app.store.allow(kind, id).await)
}

/// No more waiting, the best of what is there now is downloaded.
async fn wait_no_more(State(app): State<App>, Path((kind, id, season)): Path<(Kind, i64, i64)>) -> Api {
    let Some(w) = app.store.waiting(false).await?.into_iter().find(|w| w.kind == kind.name() && w.id == id && w.season == season) else { return Ok(not_found()) };
    Ok(app.finish_wait(&w, false).await.map_or_else(failed, |n| Json(json!({"picked": n})).into_response()))
}

async fn cancel_wait(State(app): State<App>, Path((kind, id, season)): Path<(Kind, i64, i64)>) -> Api {
    done(app.store.stop_waiting(kind, id, (season >= 0).then_some(season)).await)
}

async fn refresh_title(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    Ok(app.refresh_title(kind, id).await.map_or_else(failed, |news| Json(json!({"news": news})).into_response()))
}

async fn search_title(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    Ok(app.search_title(kind, id).await.map_or_else(failed, |n| Json(json!({"picked": n})).into_response()))
}

async fn rename_plan(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    Ok(app.rename_plan(kind, id).await.map_or_else(failed, |l| Json(l).into_response()))
}

#[derive(Deserialize)]
struct RenameBody {
    /// Without a value all of them.
    files: Option<Vec<String>>,
}

async fn rename_files(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>, Json(b): Json<RenameBody>) -> Api {
    Ok(app.rename_files(kind, id, b.files.as_deref()).await.map_or_else(failed, |n| Json(json!({"renamed": n})).into_response()))
}

async fn title_files(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    Ok(app.title_files(kind, id).await.map_or_else(failed, |l| Json(l).into_response()))
}

async fn assign_file(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>, Json(a): Json<Assign>) -> Api {
    done(app.assign_file(kind, id, &a).await)
}

async fn trash_file(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>, Json(b): Json<FileBody>) -> Api {
    done(app.trash_file(kind, id, &b.file).await)
}

#[derive(Deserialize)]
struct MoveBody {
    kind: Kind,
    ids: Vec<i64>,
    root: String,
}

/// The result shows up in Events.
async fn move_titles(State(app): State<App>, Json(b): Json<MoveBody>) -> Api {
    if let Err(e) = app.root(b.kind, Some(&b.root)).await {
        return Ok(failed(e));
    }
    tokio::spawn(app.move_titles(b.kind, b.ids, b.root));
    Ok(StatusCode::ACCEPTED.into_response())
}

async fn torrent_files(State(app): State<App>, Path(hash): Path<String>) -> Api {
    Ok(app.torrent_files(&hash).await.map_or_else(failed, |l| Json(l).into_response()))
}

async fn assign_torrent(State(app): State<App>, Path(hash): Path<String>, Json(list): Json<Vec<Assign>>) -> Api {
    done(app.assign_torrent(&hash, &list).await)
}

#[derive(Deserialize)]
struct ClaimBody {
    kind: Kind,
    id: i64,
}

async fn claim(State(app): State<App>, Path(hash): Path<String>, Json(b): Json<ClaimBody>) -> Api {
    done(app.claim(&hash, b.kind, b.id).await)
}

async fn queue(State(app): State<App>) -> Api {
    let s = Settings::load(&app.store).await?;
    let known = app.store.downloads().await?;
    let live = if s.qbit_url.is_empty() {
        Ok(vec![])
    } else {
        async { app.qbit(&s).await?.list(&s.qbit_category).await }.await
    };
    let (live, problem) = match live {
        Ok(l) => (l, None),
        Err(e) => (vec![], Some(e.to_string())),
    };
    Ok(Json(json!({"configured": !s.qbit_url.is_empty(), "problem": problem, "downloads": known, "waiting": app.store.waiting(false).await?, "seeding": app.store.seeding().await?, "live": live})).into_response())
}

/// Forgets a download. The torrent and the files stay where they are.
async fn forget(State(app): State<App>, Path(hash): Path<String>) -> Api {
    app.store.drop_download(&hash).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The problem is cleared and the move is repeated at the next background run.
async fn retry(State(app): State<App>, Path(hash): Path<String>) -> Api {
    app.store.problem(&hash, None).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn other(State(app): State<App>, Path(hash): Path<String>) -> Api {
    Ok(app.try_other(&hash).await.map_or_else(failed, |next| Json(json!({"next": next})).into_response()))
}

async fn scan(State(app): State<App>, Path(kind): Path<Kind>) -> Api {
    Ok(app.scan(Some(kind), true, true).await.map_or_else(failed, |r| Json(r).into_response()))
}

#[derive(Deserialize)]
struct AdoptBody {
    kind: Kind,
    /// The root folder, without a value the main one.
    root: Option<String>,
    name: String,
    tmdb_id: i64,
    how: Option<crate::library::Merge>,
}

async fn adopt(State(app): State<App>, Json(b): Json<AdoptBody>) -> Api {
    Ok(app.adopt(b.kind, b.root.as_deref(), &b.name, b.tmdb_id, b.how).await.map_or_else(failed, |done| Json(done).into_response()))
}

#[derive(Deserialize)]
struct FileBody {
    file: String,
}

fn done(r: anyhow::Result<()>) -> Api {
    Ok(r.map_or_else(failed, |()| StatusCode::NO_CONTENT.into_response()))
}

async fn remove_version(State(app): State<App>, Path(id): Path<i64>, Json(b): Json<FileBody>) -> Api {
    done(app.remove_version(id, &b.file).await)
}

async fn trash(State(app): State<App>) -> Api {
    Ok(app.trash_list().await.map_or_else(failed, |l| Json(l).into_response()))
}

async fn empty_trash(State(app): State<App>) -> Api {
    done(app.trash_empty().await)
}

async fn restore(State(app): State<App>, Path((kind, id)): Path<(Kind, String)>) -> Api {
    done(app.trash_restore(kind, &id).await)
}

async fn erase(State(app): State<App>, Path((kind, id)): Path<(Kind, String)>) -> Api {
    done(app.trash_delete(kind, &id).await)
}

/// Stops seeding and deletes the torrent together with the downloaded files. The library stays.
async fn stop_seeding(State(app): State<App>, Path(hash): Path<String>) -> Api {
    Ok(app.stop_seeding(&hash).await.map_or_else(failed, |()| StatusCode::NO_CONTENT.into_response()))
}

async fn trackers(State(app): State<App>) -> Api {
    Ok(Json(app.trackers.added(&app.store).await?).into_response())
}

async fn catalog(State(app): State<App>) -> Api {
    Ok(app.trackers.catalog().await.map_or_else(failed, |l| Json(&*l).into_response()))
}

async fn catalog_one(State(app): State<App>, Path(id): Path<String>) -> Api {
    Ok(app.trackers.definition(&id).await.map_or_else(failed, |(_, def)| Json(crate::tracker::catalog::form(&def, None)).into_response()))
}

fn saved(r: anyhow::Result<crate::tracker::catalog::Tried>) -> Api {
    Ok(r.map_or_else(failed, |t| Json(t).into_response()))
}

#[derive(Deserialize)]
struct Answer {
    token: u64,
    text: String,
}

async fn answer_captcha(State(app): State<App>, Json(a): Json<Answer>) -> Api {
    saved(app.trackers.answer(&app.store, a.token, &a.text).await)
}

async fn tracker_stats(State(app): State<App>, Path(id): Path<i64>) -> Api {
    let (sum, list) = app.store.tracker_stats(id).await?;
    Ok(Json(json!({"sum": sum, "list": list})).into_response())
}

async fn add_tracker(State(app): State<App>, Json(e): Json<Edit>) -> Api {
    saved(app.trackers.save(&app.store, None, e).await)
}

/// Merely turning a tracker on or off does not test it.
async fn edit_tracker(State(app): State<App>, Path(id): Path<i64>, Json(e): Json<Edit>) -> Api {
    if let (Some(on), true, None) = (e.enabled, e.settings.is_null() && e.options.is_none(), &e.url) {
        return done(app.trackers.enable(&app.store, id, on).await);
    }
    saved(app.trackers.save(&app.store, Some(id), e).await)
}

async fn test_tracker(State(app): State<App>, Path(id): Path<i64>) -> Api {
    saved(app.trackers.test(&app.store, id).await)
}

async fn remove_tracker(State(app): State<App>, Path(id): Path<i64>) -> Api {
    done(app.trackers.remove(&app.store, id).await)
}

async fn folders(State(app): State<App>) -> Api {
    Ok(app.folders().await.map_or_else(failed, |l| Json(l).into_response()))
}

async fn add_folder(State(app): State<App>, Json(f): Json<crate::roots::Extra>) -> Api {
    done(app.add_root(f.kind, &f.path).await)
}

async fn drop_folder(State(app): State<App>, Json(f): Json<crate::roots::Extra>) -> Api {
    done(app.drop_root(f.kind, &f.path).await)
}

#[derive(Deserialize)]
struct BrowseQuery {
    path: String,
}

async fn browse(Query(q): Query<BrowseQuery>) -> Api {
    Ok(crate::roots::browse(&q.path).map_or_else(failed, |l| Json(l).into_response()))
}

async fn changelog(State(app): State<App>) -> Api {
    let sk = Settings::load(&app.store).await?.lang() == "sk";
    Ok(asset("text/plain", if sk { include_str!("../CHANGELOG.sk.md") } else { include_str!("../CHANGELOG.md") }))
}

async fn health(State(app): State<App>) -> Api {
    Ok(Json(json!({"items": app.health().await?, "update": app.update_ready().await?})).into_response())
}

async fn backups(State(app): State<App>) -> Api {
    Ok(app.backups().await.map_or_else(failed, |(dir, list)| Json(json!({"dir": dir, "list": list})).into_response()))
}

async fn backup(State(app): State<App>) -> Api {
    Ok(app.backup("manual").await.map_or_else(failed, |name| Json(json!({"name": name})).into_response()))
}

async fn restore_backup(State(app): State<App>, Path(name): Path<String>) -> Api {
    done(app.restore_backup(&name).await)
}

async fn check_backup(State(app): State<App>, Path(name): Path<String>) -> Api {
    done(app.check_backup(&name).await)
}

async fn drop_backup(State(app): State<App>, Path(name): Path<String>) -> Api {
    done(app.drop_backup(&name).await)
}

#[derive(Deserialize)]
struct IcalQuery {
    kind: Option<Kind>,
}

async fn ical(State(app): State<App>, Query(q): Query<IcalQuery>) -> Api {
    let text = app.store.ical(q.kind.map(Kind::name)).await?;
    Ok(([(header::CONTENT_TYPE, "text/calendar; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], text).into_response())
}

async fn plan(State(app): State<App>) -> Api {
    Ok(Json(json!({"upcoming": app.store.upcoming(60).await?, "missing": app.store.missing_list().await?})).into_response())
}

async fn settings(State(app): State<App>) -> Api {
    Ok(Json(Settings::load(&app.store).await?.public()).into_response())
}

async fn save_settings(State(app): State<App>, Json(patch): Json<serde_json::Value>) -> Api {
    let network = ["proxy_url", "flaresolverr_url"].iter().any(|k| patch.get(k).is_some());
    let before = Settings::load(&app.store).await?;
    if patch["sync_on"] == true {
        match app.sync_link(&before).await? {
            crate::sync::Link::Ready => {}
            crate::sync::Link::Lost => return Ok(error(StatusCode::BAD_REQUEST, "Trakt revoked the access, sign in again")),
            crate::sync::Link::Missing(what) => return Ok(error(StatusCode::BAD_REQUEST, what)),
        }
    }
    let token = match patch.get("tmdb_token").and_then(|t| t.as_str()) {
        Some(t) => match app.tmdb.check(t).await {
            Ok(t) => Some(t),
            Err(e) => return Ok(error(StatusCode::BAD_REQUEST, e.to_string())),
        },
        None => None,
    };
    let mut result = Settings::update(&app.store, patch).await;
    if result.is_ok() && let Some(t) = token {
        app.tmdb.set(t);
    }
    if let Ok(s) = &result && (!s.watched || (s.plex_url.is_empty() && !before.plex_url.is_empty()) || (s.jellyfin_url.is_empty() && !before.jellyfin_url.is_empty())) && let Err(e) = app.forget_watched(s).await {
        result = Err(e);
    }
    if let Ok(s) = &result
        && s.qbit_category != before.qbit_category && !before.qbit_url.is_empty() && s.qbit_url == before.qbit_url && s.torrent_client == before.torrent_client
        && let Err(e) = app.recategorize(s, &before.qbit_category).await
    {
        // Without the move the app would not find its torrents, so the original category applies.
        Settings::update(&app.store, json!({"qbit_category": before.qbit_category})).await?;
        result = Err(e.context("The category was not changed"));
    }
    if network {
        app.trackers.reset().await;
    }
    if result.as_ref().is_ok_and(|s| s.lang() != before.lang()) {
        // Titles and descriptions in the new language start downloading within a minute.
        sqlx::query("DELETE FROM setting WHERE key IN ('last_collections', 'last_refresh')").execute(&app.store.db).await.map_err(anyhow::Error::from)?;
    }
    if result.as_ref().is_ok_and(|s| s.plex_token.is_empty()) {
        app.plex_forget().await?;
    }
    Ok(match result {
        Ok(s) => Json(s.public()).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, format!("{e:#}")),
    })
}

const HELLO: &str = "Test message from Ransackarr";

async fn test(State(app): State<App>, Path(what): Path<String>) -> Api {
    let s = Settings::load(&app.store).await?;
    let result = async {
        anyhow::Ok(match what.as_str() {
            "prowlarr" => {
                let list = app.prowlarr(&s)?.ok_or_else(|| anyhow::anyhow!("Prowlarr is not set up"))?.indexers().await?;
                json!({"text": "The connection works", "indexers": list})
            }
            "qbit" => json!({"text": format!("The connection works, {} {}", crate::torrent::name(&s.torrent_client), app.qbit(&s).await?.version().await?)}),
            "plex" => json!({"text": format!("The connection works, libraries: {}", app.plex_refresh(&s, None).await?)}),
            "jellyfin" => json!({"text": format!("The connection works, libraries: {}", app.jellyfin_check(&s).await?)}),
            "version" => {
                let l = app.check_version().await?;
                json!({"text": format!("The connection works, the newest version is {}, running {}", l.version, env!("CARGO_PKG_VERSION"))})
            }
            "tmdb" => {
                app.tmdb.get().ok_or_else(|| anyhow::anyhow!("The TMDB token is missing"))?.ping().await?;
                json!({"text": "TMDB is connected"})
            }
            "discord" => {
                notify::discord(&s, HELLO).await?;
                json!({"text": "Message sent"})
            }
            "telegram" => {
                let mut s = s;
                let name = if s.telegram_chat.is_empty() {
                    let (id, name) = notify::telegram_chat(notify::TELEGRAM, &s).await?;
                    s = Settings::update(&app.store, json!({"telegram_chat": id})).await?;
                    name
                } else {
                    String::new()
                };
                notify::telegram(notify::TELEGRAM, &s, HELLO).await?;
                json!({"text": if name.is_empty() { "Message sent".into() } else { format!("Message sent, the chat is {name}") }})
            }
            "ntfy" => {
                notify::ntfy(&s, HELLO, false).await?;
                json!({"text": "Message sent"})
            }
            "mail" => {
                notify::mail(&s, HELLO).await?;
                json!({"text": "Message sent"})
            }
            _ => anyhow::bail!("Unknown test"),
        })
    };
    Ok(match result.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => failed(e),
    })
}

async fn sync_state(State(app): State<App>) -> Api {
    Ok(app.sync_state().await.map_or_else(failed, |v| Json(v).into_response()))
}

async fn sync(State(app): State<App>, Path(what): Path<String>) -> Api {
    let result = match what.as_str() {
        "login" => app.trakt_login().await,
        "check" => app.trakt_check().await,
        "off" => app.trakt_off().await.map(|()| json!({})),
        "preview" => app.sync_later(false).await.map(|()| json!({})),
        "now" => app.sync_later(true).await.map(|()| json!({})),
        _ => return Ok(not_found()),
    };
    Ok(result.map_or_else(failed, |v| Json(v).into_response()))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JellyfinLogin {
    url: String,
    name: String,
    password: String,
}

async fn jellyfin_login(State(app): State<App>, Path(what): Path<String>, Json(f): Json<JellyfinLogin>) -> Api {
    let result = match what.as_str() {
        "login" => app.jellyfin_sign_in(&f.url, json!({"Username": f.name, "Pw": f.password})).await.map(|()| json!({"done": true})),
        "code" => app.jellyfin_code(&f.url).await.map(|code| json!({"code": code})),
        "check" => app.jellyfin_code_check().await.map(|done| json!({"done": done})),
        _ => return Ok(not_found()),
    };
    Ok(result.map_or_else(failed, |v| Json(v).into_response()))
}

async fn plex_login(State(app): State<App>) -> Api {
    Ok(app.plex_login().await.map_or_else(failed, |url| Json(json!({"url": url})).into_response()))
}

async fn plex_check(State(app): State<App>) -> Api {
    Ok(app.plex_check().await.map_or_else(failed, |p| Json(p).into_response()))
}

#[derive(Deserialize)]
struct PlexServer {
    id: String,
}

async fn plex_server(State(app): State<App>, Json(s): Json<PlexServer>) -> Api {
    Ok(app.plex_choose(&s.id).await.map_or_else(failed, |p| Json(p).into_response()))
}

async fn run(State(app): State<App>, Path(job): Path<String>) -> Api {
    if job == "refresh" {
        return Ok(app.refresh(true).await.map_or_else(failed, |news| Json(json!({"news": news})).into_response()));
    }
    let result = match job.as_str() {
        "rss" => app.rss().await,
        "missing" => app.missing().await,
        "lists" => app.import_lists(None).await,
        _ => return Ok(not_found()),
    };
    Ok(match result {
        Ok(n) => Json(json!({"picked": n})).into_response(),
        Err(e) => failed(e),
    })
}
