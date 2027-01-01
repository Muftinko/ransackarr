//! The HTTP server: the API and the embedded web interface.

mod downloads;
mod library;
mod settings;
mod trackers;

use crate::{
    auth::{self, Access, Origin},
    engine::Cache,
    lang, login,
    settings::Settings,
    store::{Store, Wish},
    tmdb::{Details, Kind},
};
use axum::{
    Json, Router,
    extract::{ConnectInfo, Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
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

/// An error the user should see. The chain of causes goes only to the log.
pub(crate) fn failed(e: anyhow::Error) -> Response {
    eprintln!("error: {e:#}");
    error(StatusCode::BAD_GATEWAY, e.to_string())
}

fn done(r: anyhow::Result<()>) -> Api {
    Ok(r.map_or_else(failed, |()| StatusCode::NO_CONTENT.into_response()))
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
        .route("/api/overview", get(library::overview))
        .route("/api/movies", get(library::movies))
        .route("/api/movies/{id}", get(library::movie))
        .route("/api/series", get(library::series))
        .route("/api/collections", get(library::collections))
        .route("/api/series/{id}", get(library::series_one))
        .route("/api/search", get(library::search))
        .route("/api/tmdb/{kind}/{id}", get(library::preview))
        .route("/api/add", post(library::add))
        .route("/api/library/{kind}/{id}", delete(library::remove).put(library::change))
        .route("/api/releases", post(downloads::releases))
        .route("/api/grab/{id}", post(downloads::grab))
        .route("/api/block/{id}", post(downloads::block))
        .route("/api/blocklist", get(downloads::blocklist).delete(downloads::unblock))
        .route("/api/queue", get(downloads::queue))
        .route("/api/queue/{hash}", delete(downloads::forget).put(downloads::retry).post(downloads::other))
        .route("/api/scan/{kind}", post(library::scan))
        .route("/api/adopt", post(library::adopt))
        .route("/api/movies/{id}/version", delete(library::remove_version))
        .route("/api/playing", get(settings::playing))
        .route("/api/stats", get(settings::stats))
        .route("/api/cleanup", get(settings::cleanup))
        .route("/api/cleanup/{kind}/{id}", put(settings::keep).delete(settings::unkeep))
        .route("/api/cleanup/series/{id}/{season}", put(settings::keep_season).delete(settings::unkeep_season))
        .route("/api/trash", get(library::trash).delete(library::empty_trash))
        .route("/api/trash/{kind}/{id}", post(library::restore).delete(library::erase))
        .route("/api/seeding", delete(downloads::stop_done_seeding))
        .route("/api/seeding/{hash}", delete(downloads::stop_seeding))
        .route("/api/plan", get(library::plan))
        .route("/api/pulse", get(settings::pulse))
        .route("/api/events", get(settings::events))
        .route("/api/profiles", get(settings::profiles).put(settings::save_profiles))
        .route("/api/lists", get(trackers::lists).post(trackers::save_list))
        .route("/api/lists/{id}", post(trackers::run_list).delete(trackers::drop_list))
        .route("/api/excluded/{kind}/{id}", delete(trackers::allow))
        .route("/api/waiting/{kind}/{id}/{season}", post(downloads::wait_no_more).delete(downloads::cancel_wait))
        .route("/api/library/{kind}/{id}/refresh", post(library::refresh_title))
        .route("/api/library/{kind}/{id}/search", post(library::search_title))
        .route("/api/library/{kind}/{id}/rename", get(library::rename_plan).post(library::rename_files))
        .route("/api/library/{kind}/{id}/files", get(library::title_files).put(library::assign_file).delete(library::trash_file))
        .route("/api/move", post(library::move_titles))
        .route("/api/queue/{hash}/files", get(downloads::torrent_files).put(downloads::assign_torrent))
        .route("/api/queue/{hash}/claim", post(downloads::claim))
        .route("/api/settings", get(settings::settings).put(settings::save_settings))
        .route("/api/test/{what}", post(settings::test))
        .route("/api/run/{job}", post(settings::run))
        .route("/api/trackers", get(trackers::trackers).post(trackers::add_tracker))
        .route("/api/trackers/{id}", put(trackers::edit_tracker).delete(trackers::remove_tracker).post(trackers::test_tracker))
        .route("/api/trackers/{id}/stats", get(trackers::tracker_stats))
        .route("/api/captcha", post(trackers::answer_captcha))
        .route("/api/catalog", get(trackers::catalog))
        .route("/api/catalog/{id}", get(trackers::catalog_one))
        .route("/api/folders", get(library::folders).post(library::add_folder).delete(library::drop_folder))
        .route("/api/browse", get(library::browse))
        .route("/api/changelog", get(settings::changelog))
        .route("/api/jellyfin/{what}", post(settings::jellyfin_login))
        .route("/api/plex/login", post(settings::plex_login))
        .route("/api/plex/check", post(settings::plex_check))
        .route("/api/plex/server", post(settings::plex_server))
        .route("/api/sync", get(settings::sync_state))
        .route("/api/sync/{what}", post(settings::sync))
        .route("/api/parse", get(downloads::parse))
        .route("/api/status", get(settings::status))
        .route("/api/health", get(settings::health))
        .route("/api/backups", get(settings::backups).post(settings::backup))
        .route("/api/backups/{name}", post(settings::restore_backup).delete(settings::drop_backup))
        .route("/api/backups/{name}/check", post(settings::check_backup))
        .route("/calendar.ics", get(library::ical))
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
