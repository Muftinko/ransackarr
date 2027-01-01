//! Releases, downloads queue, seeding, waiting, blocklist and name parsing.

use super::{Api, App, done, error, failed, not_found};
use crate::{
    manage::Assign,
    matcher, parser,
    settings::Settings,
    store::Scope,
    tmdb::Kind,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
pub(super) struct ParseQuery {
    name: String,
}

pub(super) async fn parse(State(app): State<App>, Query(q): Query<ParseQuery>) -> Api {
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

#[derive(Deserialize)]
pub(super) struct ReleaseQuery {
    kind: Kind,
    id: i64,
    season: Option<i64>,
    episode: Option<i64>,
    /// Show versions of what is already in the library too.
    #[serde(default)]
    all: bool,
}

pub(super) async fn releases(State(app): State<App>, Json(q): Json<ReleaseQuery>) -> Api {
    let Some(target) = app.store.target(q.kind, q.id, q.season, q.episode, if q.all { Scope::All } else { Scope::Missing }).await? else {
        return Ok(error(StatusCode::CONFLICT, "Nothing to search for, nothing aired is missing"));
    };
    Ok(match app.find(&target, q.episode, crate::tracker::Use::Manual).await {
        Ok(list) => Json(list).into_response(),
        Err(e) => failed(e),
    })
}

#[derive(Deserialize)]
pub(super) struct Grab {
    /// Without a value the choice from the settings applies.
    seed: Option<bool>,
}

pub(super) async fn grab(State(app): State<App>, Path(id): Path<u64>, Json(g): Json<Grab>) -> Api {
    Ok(match app.grab(id, g.seed).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => failed(e),
    })
}

pub(super) async fn block(State(app): State<App>, Path(id): Path<u64>) -> Api {
    let (found, _) = match app.cached(id).await {
        Ok(f) => f,
        Err(e) => return Ok(failed(e)),
    };
    app.store.block(&found.guid, &found.title).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub(super) async fn blocklist(State(app): State<App>) -> Api {
    Ok(Json(app.store.blocklist().await?).into_response())
}

#[derive(Deserialize)]
pub(super) struct Unblock {
    guid: String,
}

pub(super) async fn unblock(State(app): State<App>, Json(b): Json<Unblock>) -> Api {
    app.store.unblock(&b.guid).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// No more waiting, the best of what is there now is downloaded.
pub(super) async fn wait_no_more(State(app): State<App>, Path((kind, id, season)): Path<(Kind, i64, i64)>) -> Api {
    let Some(w) = app.store.waiting(false).await?.into_iter().find(|w| w.kind == kind.name() && w.id == id && w.season == season) else { return Ok(not_found()) };
    Ok(app.finish_wait(&w, false).await.map_or_else(failed, |n| Json(json!({"picked": n})).into_response()))
}

pub(super) async fn cancel_wait(State(app): State<App>, Path((kind, id, season)): Path<(Kind, i64, i64)>) -> Api {
    done(app.store.stop_waiting(kind, id, (season >= 0).then_some(season)).await)
}

pub(super) async fn torrent_files(State(app): State<App>, Path(hash): Path<String>) -> Api {
    Ok(app.torrent_files(&hash).await.map_or_else(failed, |l| Json(l).into_response()))
}

pub(super) async fn assign_torrent(State(app): State<App>, Path(hash): Path<String>, Json(list): Json<Vec<Assign>>) -> Api {
    done(app.assign_torrent(&hash, &list).await)
}

#[derive(Deserialize)]
pub(super) struct ClaimBody {
    kind: Kind,
    id: i64,
}

pub(super) async fn claim(State(app): State<App>, Path(hash): Path<String>, Json(b): Json<ClaimBody>) -> Api {
    done(app.claim(&hash, b.kind, b.id).await)
}

pub(super) async fn queue(State(app): State<App>) -> Api {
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
    let seeding: Vec<_> = app.store.seeding().await?.into_iter().map(|mut x| {
        (x.goal_ratio, x.goal_hours) = crate::files::seed_goal(&s, &x);
        x
    }).collect();
    Ok(Json(json!({"configured": !s.qbit_url.is_empty(), "problem": problem, "downloads": known, "waiting": app.store.waiting(false).await?, "seeding": seeding, "seed_auto_stop": s.seed_auto_stop, "live": live})).into_response())
}

/// Forgets a download. The torrent and the files stay where they are.
pub(super) async fn forget(State(app): State<App>, Path(hash): Path<String>) -> Api {
    app.store.drop_download(&hash).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The problem is cleared and the move is repeated at the next background run.
pub(super) async fn retry(State(app): State<App>, Path(hash): Path<String>) -> Api {
    app.store.problem(&hash, None).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub(super) async fn other(State(app): State<App>, Path(hash): Path<String>) -> Api {
    Ok(app.try_other(&hash).await.map_or_else(failed, |next| Json(json!({"next": next})).into_response()))
}

/// Stops seeding and deletes the torrent together with the downloaded files. The library stays.
pub(super) async fn stop_seeding(State(app): State<App>, Path(hash): Path<String>) -> Api {
    Ok(app.stop_seeding(&hash).await.map_or_else(failed, |()| StatusCode::NO_CONTENT.into_response()))
}

pub(super) async fn stop_done_seeding(State(app): State<App>) -> Api {
    Ok(app.stop_done_seeding().await.map_or_else(failed, |n| Json(json!({"removed": n})).into_response()))
}
