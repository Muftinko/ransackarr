//! Settings, profiles, status, backups, players, sync, watching statistics and cleanup.

use super::{Api, App, asset, done, error, failed, not_found};
use crate::{lang, notify, settings::Settings, tmdb::Kind};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde::Deserialize;
use serde_json::json;

pub(super) async fn playing(State(app): State<App>) -> Api {
    let on = Settings::load(&app.store).await?.watched;
    Ok(Json(if on { app.playing().await? } else { vec![] }).into_response())
}

pub(super) async fn stats(State(app): State<App>) -> Api {
    Ok(Json(app.stats().await?).into_response())
}

pub(super) async fn cleanup(State(app): State<App>) -> Api {
    Ok(Json(app.cleanup().await?).into_response())
}

pub(super) async fn keep(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    done(app.keep(kind, id, true).await)
}

pub(super) async fn unkeep(State(app): State<App>, Path((kind, id)): Path<(Kind, i64)>) -> Api {
    done(app.keep(kind, id, false).await)
}

pub(super) async fn keep_season(State(app): State<App>, Path((id, season)): Path<(i64, i64)>) -> Api {
    done(app.keep_season(id, season, true).await)
}

pub(super) async fn unkeep_season(State(app): State<App>, Path((id, season)): Path<(i64, i64)>) -> Api {
    done(app.keep_season(id, season, false).await)
}

pub(super) async fn pulse(State(app): State<App>) -> Api {
    Ok(Json(app.pulse().await?).into_response())
}

#[derive(Deserialize)]
pub(super) struct EventQuery {
    level: Option<String>,
}

pub(super) async fn events(State(app): State<App>, Query(q): Query<EventQuery>) -> Api {
    Ok(Json(app.events(q.level.as_deref()).await?).into_response())
}

pub(super) async fn profiles(State(app): State<App>) -> Api {
    let tiers: Vec<_> = crate::profile::TIERS.iter().map(|t| json!([t.0, t.1])).collect();
    Ok(Json(json!({"profiles": app.store.profiles().await?, "tiers": tiers})).into_response())
}

pub(super) async fn save_profiles(State(app): State<App>, Json(mut list): Json<Vec<crate::profile::Profile>>) -> Api {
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

pub(super) async fn status(State(app): State<App>) -> Api {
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

pub(super) async fn changelog(State(app): State<App>) -> Api {
    let sk = Settings::load(&app.store).await?.lang() == "sk";
    Ok(asset("text/plain", if sk { include_str!("../../CHANGELOG.sk.md") } else { include_str!("../../CHANGELOG.md") }))
}

pub(super) async fn health(State(app): State<App>) -> Api {
    Ok(Json(json!({"items": app.health().await?, "update": app.update_ready().await?})).into_response())
}

pub(super) async fn backups(State(app): State<App>) -> Api {
    Ok(app.backups().await.map_or_else(failed, |(dir, list)| Json(json!({"dir": dir, "list": list})).into_response()))
}

pub(super) async fn backup(State(app): State<App>) -> Api {
    Ok(app.backup("manual").await.map_or_else(failed, |name| Json(json!({"name": name})).into_response()))
}

pub(super) async fn restore_backup(State(app): State<App>, Path(name): Path<String>) -> Api {
    done(app.restore_backup(&name).await)
}

pub(super) async fn check_backup(State(app): State<App>, Path(name): Path<String>) -> Api {
    done(app.check_backup(&name).await)
}

pub(super) async fn drop_backup(State(app): State<App>, Path(name): Path<String>) -> Api {
    done(app.drop_backup(&name).await)
}

pub(super) async fn settings(State(app): State<App>) -> Api {
    Ok(Json(Settings::load(&app.store).await?.public()).into_response())
}

pub(super) async fn save_settings(State(app): State<App>, Json(patch): Json<serde_json::Value>) -> Api {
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

pub(super) async fn test(State(app): State<App>, Path(what): Path<String>) -> Api {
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

pub(super) async fn sync_state(State(app): State<App>) -> Api {
    Ok(app.sync_state().await.map_or_else(failed, |v| Json(v).into_response()))
}

pub(super) async fn sync(State(app): State<App>, Path(what): Path<String>) -> Api {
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
pub(super) struct JellyfinLogin {
    url: String,
    name: String,
    password: String,
}

pub(super) async fn jellyfin_login(State(app): State<App>, Path(what): Path<String>, Json(f): Json<JellyfinLogin>) -> Api {
    let result = match what.as_str() {
        "login" => app.jellyfin_sign_in(&f.url, json!({"Username": f.name, "Pw": f.password})).await.map(|()| json!({"done": true})),
        "code" => app.jellyfin_code(&f.url).await.map(|code| json!({"code": code})),
        "check" => app.jellyfin_code_check().await.map(|done| json!({"done": done})),
        _ => return Ok(not_found()),
    };
    Ok(result.map_or_else(failed, |v| Json(v).into_response()))
}

pub(super) async fn plex_login(State(app): State<App>) -> Api {
    Ok(app.plex_login().await.map_or_else(failed, |url| Json(json!({"url": url})).into_response()))
}

pub(super) async fn plex_check(State(app): State<App>) -> Api {
    Ok(app.plex_check().await.map_or_else(failed, |p| Json(p).into_response()))
}

#[derive(Deserialize)]
pub(super) struct PlexServer {
    id: String,
}

pub(super) async fn plex_server(State(app): State<App>, Json(s): Json<PlexServer>) -> Api {
    Ok(app.plex_choose(&s.id).await.map_or_else(failed, |p| Json(p).into_response()))
}

pub(super) async fn run(State(app): State<App>, Path(job): Path<String>) -> Api {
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
