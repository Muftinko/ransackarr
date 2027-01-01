//! Trackers, tracker catalog, captcha and import lists.

use super::{Api, App, done, failed};
use crate::{tmdb::Kind, tracker::catalog::Edit};
use axum::{
    Json,
    extract::{Path, State},
    response::IntoResponse,
};
use serde::Deserialize;
use serde_json::json;

pub(super) async fn trackers(State(app): State<App>) -> Api {
    Ok(Json(app.trackers.added(&app.store).await?).into_response())
}

pub(super) async fn catalog(State(app): State<App>) -> Api {
    Ok(app.trackers.catalog().await.map_or_else(failed, |l| Json(&*l).into_response()))
}

pub(super) async fn catalog_one(State(app): State<App>, Path(id): Path<String>) -> Api {
    Ok(app.trackers.definition(&id).await.map_or_else(failed, |(_, def)| Json(crate::tracker::catalog::form(&def, None)).into_response()))
}

fn saved(r: anyhow::Result<crate::tracker::catalog::Tried>) -> Api {
    Ok(r.map_or_else(failed, |t| Json(t).into_response()))
}

#[derive(Deserialize)]
pub(super) struct Answer {
    token: u64,
    text: String,
}

pub(super) async fn answer_captcha(State(app): State<App>, Json(a): Json<Answer>) -> Api {
    saved(app.trackers.answer(&app.store, a.token, &a.text).await)
}

pub(super) async fn tracker_stats(State(app): State<App>, Path(id): Path<i64>) -> Api {
    let (sum, list) = app.store.tracker_stats(id).await?;
    Ok(Json(json!({"sum": sum, "list": list})).into_response())
}

pub(super) async fn add_tracker(State(app): State<App>, Json(e): Json<Edit>) -> Api {
    saved(app.trackers.save(&app.store, None, e).await)
}

/// Merely turning a tracker on or off does not test it.
pub(super) async fn edit_tracker(State(app): State<App>, Path(id): Path<i64>, Json(e): Json<Edit>) -> Api {
    if let (Some(on), true, None) = (e.enabled, e.settings.is_null() && e.options.is_none(), &e.url) {
        return done(app.trackers.enable(&app.store, id, on).await);
    }
    saved(app.trackers.save(&app.store, Some(id), e).await)
}

pub(super) async fn test_tracker(State(app): State<App>, Path(id): Path<i64>) -> Api {
    saved(app.trackers.test(&app.store, id).await)
}

pub(super) async fn remove_tracker(State(app): State<App>, Path(id): Path<i64>) -> Api {
    done(app.trackers.remove(&app.store, id).await)
}

pub(super) async fn lists(State(app): State<App>) -> Api {
    let excluded: Vec<_> = app.store.excluded().await?.into_iter().map(|(kind, id, title)| json!({"kind": kind, "tmdb_id": id, "title": title})).collect();
    Ok(Json(json!({"lists": app.store.lists().await?, "excluded": excluded})).into_response())
}

pub(super) async fn save_list(State(app): State<App>, Json(l): Json<crate::lists::List>) -> Api {
    Ok(app.store.save_list(l).await.map_or_else(failed, |id| Json(json!({"id": id})).into_response()))
}

pub(super) async fn drop_list(State(app): State<App>, Path(id): Path<i64>) -> Api {
    done(app.store.drop_list(id).await)
}

pub(super) async fn run_list(State(app): State<App>, Path(id): Path<i64>) -> Api {
    Ok(app.import_lists(Some(id)).await.map_or_else(failed, |n| Json(json!({"added": n})).into_response()))
}

pub(super) async fn allow(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    done(app.store.allow(kind, id).await)
}
