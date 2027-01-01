//! Library routes: overview, titles, collections, search, scan, files, trash, folders and calendar.

use super::{Api, App, done, error, failed, not_found, tmdb_failed};
use crate::{
    events::Level,
    manage::Assign,
    store::{Change, Wish},
    tmdb::Kind,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::IntoResponse,
};
use serde::Deserialize;
use serde_json::json;

pub(super) async fn overview(State(app): State<App>) -> Api {
    let s = &app.store;
    Ok(Json(json!({
        "counts": s.counts().await?,
        "upcoming": s.upcoming(8).await?,
        "history": s.history(None, 8).await?,
    }))
    .into_response())
}

pub(super) async fn movies(State(app): State<App>) -> Api {
    Ok(Json(app.store.movies().await?).into_response())
}

pub(super) async fn movie(State(app): State<App>, Path(id): Path<i64>) -> Api {
    Ok(match app.store.movie(id).await? {
        Some(m) => {
            let meta = app.optional(Kind::Movie, Some(m.tmdb_id)).await;
            Json(json!({"movie": m, "versions": app.store.versions(id).await?, "media": app.store.media(&m.path).await?, "history": app.store.history(Some(id), 20).await?, "plays": app.plays(Kind::Movie, id).await?, "meta": meta})).into_response()
        }
        None => not_found(),
    })
}

pub(super) async fn collections(State(app): State<App>) -> Api {
    Ok(Json(app.store.collections().await?).into_response())
}

pub(super) async fn series(State(app): State<App>) -> Api {
    Ok(Json(json!({"series": app.store.series().await?, "seasons": app.store.seasons().await?})).into_response())
}

pub(super) async fn series_one(State(app): State<App>, Path(id): Path<i64>) -> Api {
    Ok(match app.store.series_one(id).await? {
        Some(s) => {
            let meta = app.optional(Kind::Series, s.tmdb_id).await;
            Json(json!({"series": s, "episodes": app.store.episodes(id).await?, "plays": app.plays(Kind::Series, id).await?, "media": app.store.media(&s.path).await?, "meta": meta})).into_response()
        }
        None => not_found(),
    })
}

#[derive(Deserialize)]
pub(super) struct SearchQuery {
    /// Also titles from the library, with their number in it.
    #[serde(default)]
    all: bool,
    q: String,
}

pub(super) async fn search(State(app): State<App>, Query(q): Query<SearchQuery>) -> Api {
    let Some(tmdb) = app.tmdb.get() else { return Ok(error(StatusCode::SERVICE_UNAVAILABLE, "The TMDB token is missing")) };
    let text = q.q.trim();
    if text.is_empty() || text.len() > 200 {
        return Ok(error(StatusCode::BAD_REQUEST, "Invalid search"));
    }
    let hits = match tmdb.search(text, crate::settings::Settings::load(&app.store).await?.lang()).await {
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

pub(super) async fn preview(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    let owned = app.store.owned(kind).await?.into_iter().find(|(tmdb, _)| *tmdb == id).map(|(_, id)| id);
    Ok(match app.details(kind, id).await {
        Ok(d) => Json(json!({"meta": d, "library_id": owned})).into_response(),
        Err(e) => tmdb_failed(e),
    })
}

#[derive(Deserialize)]
pub(super) struct AddBody {
    kind: Kind,
    tmdb_id: i64,
    #[serde(flatten)]
    wish: Wish,
}

pub(super) async fn add(State(app): State<App>, Json(b): Json<AddBody>) -> Api {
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
pub(super) async fn remove(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>, body: axum::body::Bytes) -> Api {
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

pub(super) async fn change(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>, Json(c): Json<Change>) -> Api {
    Ok(if app.store.change(kind, id, &c).await? { StatusCode::NO_CONTENT.into_response() } else { not_found() })
}

pub(super) async fn refresh_title(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    Ok(app.refresh_title(kind, id).await.map_or_else(failed, |news| Json(json!({"news": news})).into_response()))
}

pub(super) async fn search_title(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    Ok(app.search_title(kind, id).await.map_or_else(failed, |n| Json(json!({"picked": n})).into_response()))
}

pub(super) async fn rename_plan(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    Ok(app.rename_plan(kind, id).await.map_or_else(failed, |l| Json(l).into_response()))
}

#[derive(Deserialize)]
pub(super) struct RenameBody {
    /// Without a value all of them.
    files: Option<Vec<String>>,
}

pub(super) async fn rename_files(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>, Json(b): Json<RenameBody>) -> Api {
    Ok(app.rename_files(kind, id, b.files.as_deref()).await.map_or_else(failed, |n| Json(json!({"renamed": n})).into_response()))
}

pub(super) async fn title_files(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    Ok(app.title_files(kind, id).await.map_or_else(failed, |l| Json(l).into_response()))
}

pub(super) async fn assign_file(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>, Json(a): Json<Assign>) -> Api {
    done(app.assign_file(kind, id, &a).await)
}

#[derive(Deserialize)]
pub(super) struct FileBody {
    file: String,
}

pub(super) async fn trash_file(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>, Json(b): Json<FileBody>) -> Api {
    done(app.trash_file(kind, id, &b.file).await)
}

#[derive(Deserialize)]
pub(super) struct MoveBody {
    kind: Kind,
    ids: Vec<i64>,
    root: String,
}

/// The result shows up in Events.
pub(super) async fn move_titles(State(app): State<App>, Json(b): Json<MoveBody>) -> Api {
    if let Err(e) = app.root(b.kind, Some(&b.root)).await {
        return Ok(failed(e));
    }
    tokio::spawn(app.move_titles(b.kind, b.ids, b.root));
    Ok(StatusCode::ACCEPTED.into_response())
}

pub(super) async fn scan(State(app): State<App>, Path(kind): Path<Kind>) -> Api {
    Ok(app.scan(Some(kind), true, true).await.map_or_else(failed, |r| Json(r).into_response()))
}

#[derive(Deserialize)]
pub(super) struct AdoptBody {
    kind: Kind,
    /// The root folder, without a value the main one.
    root: Option<String>,
    name: String,
    tmdb_id: i64,
    how: Option<crate::library::Merge>,
}

pub(super) async fn adopt(State(app): State<App>, Json(b): Json<AdoptBody>) -> Api {
    Ok(app.adopt(b.kind, b.root.as_deref(), &b.name, b.tmdb_id, b.how).await.map_or_else(failed, |done| Json(done).into_response()))
}

pub(super) async fn remove_version(State(app): State<App>, Path(id): Path<i64>, Json(b): Json<FileBody>) -> Api {
    done(app.remove_version(id, &b.file).await)
}

pub(super) async fn trash(State(app): State<App>) -> Api {
    Ok(app.trash_list().await.map_or_else(failed, |l| Json(l).into_response()))
}

pub(super) async fn empty_trash(State(app): State<App>) -> Api {
    done(app.trash_empty().await)
}

pub(super) async fn restore(State(app): State<App>, Path((kind, id)): Path<(Kind, String)>) -> Api {
    done(app.trash_restore(kind, &id).await)
}

pub(super) async fn erase(State(app): State<App>, Path((kind, id)): Path<(Kind, String)>) -> Api {
    done(app.trash_delete(kind, &id).await)
}

pub(super) async fn folders(State(app): State<App>) -> Api {
    Ok(app.folders().await.map_or_else(failed, |l| Json(l).into_response()))
}

pub(super) async fn add_folder(State(app): State<App>, Json(f): Json<crate::roots::Extra>) -> Api {
    done(app.add_root(f.kind, &f.path).await)
}

pub(super) async fn drop_folder(State(app): State<App>, Json(f): Json<crate::roots::Extra>) -> Api {
    done(app.drop_root(f.kind, &f.path).await)
}

#[derive(Deserialize)]
pub(super) struct BrowseQuery {
    path: String,
}

pub(super) async fn browse(Query(q): Query<BrowseQuery>) -> Api {
    Ok(crate::roots::browse(&q.path).map_or_else(failed, |l| Json(l).into_response()))
}

#[derive(Deserialize)]
pub(super) struct IcalQuery {
    kind: Option<Kind>,
}

pub(super) async fn ical(State(app): State<App>, Query(q): Query<IcalQuery>) -> Api {
    let text = app.store.ical(q.kind.map(Kind::name)).await?;
    Ok(([(header::CONTENT_TYPE, "text/calendar; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], text).into_response())
}

pub(super) async fn plan(State(app): State<App>) -> Api {
    Ok(Json(json!({"upcoming": app.store.upcoming(60).await?, "missing": app.store.missing_list().await?})).into_response())
}
