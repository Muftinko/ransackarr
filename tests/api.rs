use axum::{body::Body, extract::connect_info::MockConnectInfo, http::Request};
use http_body_util::BodyExt;
use ransackarr::{auth::*, store::Store, tmdb::Tmdb, web};
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc};
use tower::ServiceExt;

fn fixture() -> std::path::PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("ransackarr-test-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A library with one movie and one series.
async fn seed(store: &Store) {
    sqlx::raw_sql(r#"
        INSERT INTO movie (id, tmdb_id, title, alt_titles, year, genres, monitored, path, file, size, quality, languages)
          VALUES (1, 1, 'Pelíšky', '[]', 1999, '[]', 1, '/movies/P', 'a.mkv', 5, 'WEBDL-1080p', '["Czech"]');
        INSERT INTO series (id, tvdb_id, title, alt_titles, year, genres, monitored, path) VALUES (1, 2, 'Silo', '[]', 2023, '[]', 1, '/tv/Silo');
        INSERT INTO episode (series_id, season, number, air_date, monitored, file, size, quality, languages) VALUES
          (1, 1, 1, '2023-05-05T00:00:00Z', 1, 'a.mkv', 5, 'WEBDL-1080p', '["Czech"]'), (1, 1, 2, '2099-05-05T00:00:00Z', 1, NULL, NULL, NULL, NULL);
        INSERT INTO history (origin, movie_id, series_id, season, episode, event, name, date) VALUES
          ('import', NULL, 1, 1, 1, 'grabbed', 'Silo S01E01', '2026-01-02T00:00:00Z'), ('import', 1, NULL, NULL, NULL, 'grabbed', 'Pelisky (1999)', '2026-01-01T00:00:00Z');
    "#).execute(&store.db).await.unwrap();
}

async fn get(store: &Store, peer: &str, path: &str) -> (u16, Value) {
    call(store, peer, None, Request::get(path).body(Body::empty()).unwrap()).await
}

async fn call(store: &Store, peer: &str, tmdb: Option<Tmdb>, req: Request<Body>) -> (u16, Value) {
    send(app(store, tmdb), peer, req).await
}

fn app(store: &Store, tmdb: Option<Tmdb>) -> web::App {
    app_in(store, tmdb, std::path::Path::new("/neexistuje"))
}

fn app_in(store: &Store, tmdb: Option<Tmdb>, dir: &std::path::Path) -> web::App {
    let access = Arc::new(Access::new(HOME, "", "").unwrap());
    let dirs = Arc::new(ransackarr::files::Dirs { downloads: dir.join("downloads"), movies: dir.join("movies"), tv: dir.join("tv") });
    web::App { plex: Arc::new(ransackarr::plex::Login::new("http://127.0.0.1:1", "http://127.0.0.1:1")), trakt: Arc::new(ransackarr::trakt::Login::new("http://127.0.0.1:1", "http://127.0.0.1:1")), dirs, store: store.clone(), access, tmdb: Arc::new(ransackarr::tmdb::Link::new("http://127.0.0.1:1", tmdb)), tvmaze: None, trackers: Arc::new(ransackarr::tracker::catalog::Pool::new(&dir.join("ransackarr.db"), "http://127.0.0.1:1/").unwrap()), bad: Default::default(), door: Default::default(), quick: Default::default(), cache: Default::default() }
}

async fn send(app: web::App, peer: &str, mut req: Request<Body>) -> (u16, Value) {
    req.headers_mut().insert("host", "localhost".parse().unwrap());
    let peer: SocketAddr = format!("{peer}:1000").parse().unwrap();
    let app = web::router(app).layer(MockConnectInfo(peer));
    let res = app.oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

#[tokio::test]
async fn overview() {
    let store = Store::memory().await.unwrap();
    let dir = fixture();
    seed(&store).await;
    let (_, o) = get(&store, "10.0.0.2", "/api/overview").await;
    assert_eq!(o["counts"]["movies"], 1);
    assert_eq!(o["counts"]["episodes_have"], 1);
    assert_eq!(o["history"].as_array().unwrap().len(), 2);
    assert_eq!(o["upcoming"][0]["title"], "Silo");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn api_and_access() {
    let store = Store::memory().await.unwrap();
    seed(&store).await;
    assert_eq!(get(&store, "8.8.8.8", "/api/movies").await.0, 403);
    assert_eq!(get(&store, "8.8.8.8", "/").await.0, 403);
    assert_eq!(get(&store, "10.0.0.2", "/").await.0, 200);
    let (_, m) = get(&store, "10.0.0.2", "/api/movies").await;
    let id = m[0]["id"].as_i64().unwrap();
    assert_eq!(get(&store, "10.0.0.2", &format!("/api/movies/{id}")).await.1["movie"]["title"], "Pelíšky");
    assert_eq!(get(&store, "10.0.0.2", "/api/movies/999").await.0, 404);
    let (_, s) = get(&store, "10.0.0.2", "/api/series").await;
    assert_eq!((s["seasons"][0]["have"].as_i64(), s["seasons"][0]["total"].as_i64()), (Some(1), Some(1)));
    let sid = s["series"][0]["id"].as_i64().unwrap();
    assert_eq!(get(&store, "10.0.0.2", &format!("/api/series/{sid}")).await.1["episodes"].as_array().unwrap().len(), 2);
    let (_, p) = get(&store, "10.0.0.2", "/api/parse?name=Pelisky.1999.1080p.CZ").await;
    assert_eq!(p["match"]["title"], "Pelíšky");
}

/// A fake TMDB on a random port.
async fn fake_tmdb() -> Tmdb {
    use axum::{Json, Router, response::IntoResponse, routing::get};
    let movie = json!({"id": 5, "title": "Duna", "original_title": "Dune: Part One", "original_language": "en",
        "release_date": "2021-09-15", "overview": "", "runtime": 155, "belongs_to_collection": {"id": 70, "name": "Duna (kolekcia)"}, "genres": [{"name": "Adventure"}],
        "translations": {"translations": [{"iso_639_1": "cs", "data": {"title": "Duna", "overview": "Česky"}}, {"iso_639_1": "sk", "data": {"title": "", "overview": ""}}]},
        "alternative_titles": {"titles": [{"iso_3166_1": "CZ", "title": "Duna: Část první"}, {"iso_3166_1": "JP", "title": "X"}]},
        "credits": {"cast": [{"name": "Herec", "character": "Paul"}], "crew": [{"name": "Režisér", "job": "Director"}, {"name": "Iný", "job": "Writer"}]},
        "videos": {"results": [{"site": "YouTube", "type": "Trailer", "iso_639_1": "en", "key": "abc_-1"}]}});
    let show = json!({"id": 8, "name": "TV series", "original_name": "Show", "original_language": "en", "first_air_date": "2024-01-01", "status": "Ended",
        "seasons": [{"season_number": 1, "episode_count": 1}, {"season_number": 2, "episode_count": 1}],
        "season/1": {"episodes": [{"season_number": 1, "episode_number": 1, "name": "Prvá", "air_date": "2024-01-01"}]},
        "season/2": {"episodes": [{"season_number": 2, "episode_number": 1, "name": "Druhá", "air_date": null}]}});
    let found = json!({"results": [
        {"media_type": "movie", "id": 5, "title": "Duna", "release_date": "2021-09-15"},
        {"media_type": "movie", "id": 1, "title": "Pelíšky"}, {"media_type": "person", "id": 3, "name": "Niekto"}]});
    let app = Router::new()
        .route("/configuration", get(|h: axum::http::HeaderMap| async move { if h["authorization"] == "Bearer bad" { axum::http::StatusCode::UNAUTHORIZED.into_response() } else { Json(json!({})).into_response() } }))
        .route("/movie/5", get(|| async { Json(movie) }))
        .route("/collection/70", get(|q: axum::extract::RawQuery| async move { Json(json!({"id": 70, "name": if q.0.unwrap_or_default().contains("de-DE") { "Dune Filmreihe" } else { "Duna (kolekcia)" }, "overview": "", "backdrop_path": "/b.jpg", "parts": [
            {"id": 7, "title": "Duna 3", "release_date": ""}, {"id": 6, "title": "Duna: Časť druhá", "release_date": "2024-02-27"},
            {"id": 9, "title": "Pre dospelých", "adult": true}, {"id": 5, "title": "Duna", "release_date": "2021-09-15"}]})) }))
        .route("/tv/8", get(|q: axum::extract::RawQuery| async move {
            let mut show = show;
            if q.0.unwrap_or_default().contains("de-DE") { show["season/1"]["episodes"][0]["name"] = json!("Die Erste"); }
            Json(show)
        }))
        .route("/trending/movie/week", get(|| async { Json(json!({"total_pages": 1, "results": [{"id": 5, "media_type": "movie"}, {"id": 1, "media_type": "movie"}, {"id": 404, "media_type": "movie"}]})) }))
        .route("/search/multi", get(|| async { Json(found) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Tmdb::new("test", &url).unwrap()
}

fn post(kind: &str, id: i64, content_type: &str) -> Request<Body> {
    let body = json!({"kind": kind, "tmdb_id": id, "quality": "1080p", "dub": true, "seasons": [2]});
    Request::post("/api/add").header("content-type", content_type).body(Body::from(body.to_string())).unwrap()
}

#[tokio::test]
async fn adding_and_removing() {
    let store = Store::memory().await.unwrap();
    ransackarr::settings::Settings::update(&store, json!({"language": "sk"})).await.unwrap();
    seed(&store).await;
    let tmdb = fake_tmdb().await;
    let me = "10.0.0.2";

    // Titles of our own and people are not in the results.
    let (_, found) = call(&store, me, Some(tmdb.clone()), Request::get("/api/search?q=duna").body(Body::empty()).unwrap()).await;
    assert_eq!(found.as_array().unwrap().iter().map(|x| x["tmdb_id"].as_i64().unwrap()).collect::<Vec<_>>(), [5]);

    assert_eq!(call(&store, "8.8.8.8", Some(tmdb.clone()), post("movie", 5, "application/json")).await.0, 403);
    assert_eq!(call(&store, me, Some(tmdb.clone()), post("movie", 5, "text/plain")).await.0, 415);
    assert_eq!(call(&store, me, None, post("movie", 5, "application/json")).await.0, 503);
    assert_eq!(call(&store, me, Some(tmdb.clone()), post("movie", 404, "application/json")).await.0, 502);

    let (status, added) = call(&store, me, Some(tmdb.clone()), post("movie", 5, "application/json")).await;
    assert_eq!((status, added["created"].as_bool()), (201, Some(true)));
    let (status, again) = call(&store, me, Some(tmdb.clone()), post("movie", 5, "application/json")).await;
    assert_eq!((status, &again["id"]), (200, &added["id"]));

    // The stored data is enough without TMDB too.
    let (_, d) = get(&store, me, &format!("/api/movies/{}", added["id"])).await;
    assert_eq!((d["movie"]["title"].as_str(), d["movie"]["path"].as_str()), (Some("Dune: Part One"), Some("/movies/Dune - Part One (2021)")));
    assert_eq!((d["meta"]["local_title"].as_str(), d["meta"]["overview"].as_str()), (Some("Duna"), Some("Česky")));
    assert_eq!((d["meta"]["cast"][0]["role"].as_str(), d["meta"]["makers"][0].as_str()), (Some("Paul"), Some("Režisér")));
    // The Czech title from TMDB helps with matching.
    let (_, p) = get(&store, me, "/api/parse?name=Duna.2021.1080p.CZ").await;
    assert_eq!(p["match"]["id"], added["id"]);

    let (_, show) = call(&store, me, Some(tmdb), post("series", 8, "application/json")).await;
    let (_, d) = get(&store, me, &format!("/api/series/{}", show["id"])).await;
    let watched: Vec<_> = d["episodes"].as_array().unwrap().iter().map(|e| (e["season"].as_i64().unwrap(), e["monitored"].as_bool().unwrap())).collect();
    assert_eq!(watched, [(2, true), (1, false)]);

    // Without a choice of what to do with the files, only a title added in the app can be removed.
    let (_, o) = get(&store, me, "/api/overview").await;
    assert_eq!((o["counts"]["movies"].as_i64(), o["counts"]["series"].as_i64()), (Some(2), Some(2)));
    let del = |path: String| call(&store, me, None, Request::delete(path).header("content-type", "application/json").body(Body::empty()).unwrap());
    let own = get(&store, me, "/api/movies").await.1.as_array().unwrap().iter().find(|m| m["title"] == "Pelíšky").unwrap()["id"].clone();
    assert_eq!(del(format!("/api/library/movie/{own}")).await.0, 409);
    assert_eq!(del(format!("/api/library/movie/{}", added["id"])).await.0, 204);
    assert_eq!(del(format!("/api/library/series/{}", show["id"])).await.0, 204);
}

async fn serve(router: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

#[tokio::test]
async fn searching_and_downloading() {
    use axum::{Json, Router, extract::Query, http::HeaderMap, routing::{get, post}};
    use std::{collections::HashMap, sync::Mutex};
    let store = Store::memory().await.unwrap();
    seed(&store).await;
    sqlx::query("UPDATE movie SET file = NULL").execute(&store.db).await.unwrap();

    let search = |headers: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
        assert_eq!(headers["x-api-key"], "tajne");
        let base = format!("http://{}", headers["host"].to_str().unwrap());
        let one = |guid: &str, title: &str, seeders: i64| json!({"guid": guid, "title": title, "indexer": "T", "protocol": "torrent", "size": 5_000_000_000i64,
            "seeders": seeders, "downloadUrl": format!("{base}/1/download?apikey=tajne"), "categories": [{"id": 2000}]});
        Json(if q["categories"] == "2000" { json!([one("a", "Pelíšky (1999)(CZ)[CAM]", 90), one("b", "Pelisky (1999)(CZ)[1080p]", 3), one("c", "Iny film (2001)(CZ)[1080p]", 9)]) } else { json!([]) })
    };
    let prowlarr = serve(Router::new().route("/api/v1/search", get(search)).route("/1/download", get(|| async { b"d4:infod4:name1:xee".to_vec() }))).await;
    let sent: Arc<Mutex<Vec<String>>> = Default::default();
    let log = sent.clone();
    let qbit = serve(Router::new()
        .route("/api/v2/auth/login", post(|| async { ([("set-cookie", "SID=abc; HttpOnly")], "Ok.") }))
        .route("/api/v2/app/version", get(|h: HeaderMap| async move {
            if h.get("authorization").is_some_and(|a| a == "Bearer qbt_spravny") { (axum::http::StatusCode::OK, "v5.3.2") } else { (axum::http::StatusCode::FORBIDDEN, "Forbidden") }
        }))
        .route("/api/v2/torrents/info", get(|| async { Json(json!([{"hash": "zz", "name": "x", "progress": 0.5}])) }))
        .route("/api/v2/torrents/add", post(move |h: HeaderMap, body: axum::body::Bytes| async move {
            assert_eq!(h["cookie"], "SID=abc");
            log.lock().unwrap().push(String::from_utf8_lossy(&body).into_owned());
            "Ok."
        }))).await;

    ransackarr::settings::Settings::update(&store, json!({"prowlarr_url": prowlarr, "prowlarr_api_key": "tajne"})).await.unwrap();
    let a = app(&store, None);
    let me = "10.0.0.2";
    let req = |method: &str, path: &str, body: Value| Request::builder().method(method).uri(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();
    let id = store.known_movies().await.unwrap()[0].id;

    let (status, found) = send(a.clone(), me, req("POST", "/api/releases", json!({"kind": "movie", "id": id}))).await;
    assert_eq!(status, 200);
    assert!(!found.to_string().contains("tajne"), "the key must not leave the server");
    let titles: Vec<_> = found.as_array().unwrap().iter().map(|r| (r["title"].as_str().unwrap(), r["accepted"].as_bool().unwrap())).collect();
    assert_eq!(titles[0], ("Pelisky (1999)(CZ)[1080p]", true));
    assert!(titles[1..].iter().all(|t| !t.1));
    let best = format!("/api/grab/{}", found[0]["id"]);

    // Without qBittorrent set up nothing is sent or recorded.
    assert_eq!(send(a.clone(), me, req("POST", &best, json!({}))).await.0, 502);
    assert!(store.downloads().await.unwrap().is_empty());

    // Without Prowlarr there is nowhere to search.
    let own = app(&store, None);
    send(own.clone(), me, req("PUT", "/api/settings", json!({"prowlarr_url": ""}))).await;
    let search = || req("POST", "/api/releases", json!({"kind": "movie", "id": id}));
    assert_eq!(send(own.clone(), me, search()).await.0, 502);
    assert_eq!(send(own.clone(), me, req("PUT", "/api/settings", json!({"prowlarr_url": "ftp://x"}))).await.0, 400);
    let (status, s) = send(own.clone(), me, req("PUT", "/api/settings", json!({"prowlarr_url": prowlarr, "prowlarr_api_key": "tajne"}))).await;
    assert_eq!((status, &s["prowlarr_api_key"]), (200, &json!(true)));
    assert_eq!(send(own.clone(), me, search()).await.1.as_array().unwrap().len(), titles.len());
    let (_, s) = send(own.clone(), me, req("PUT", "/api/settings", json!({"prowlarr_url": "http://inde"}))).await;
    assert_eq!(s["prowlarr_api_key"], false, "the key does not go to another address");
    send(own, me, req("PUT", "/api/settings", json!({"prowlarr_url": prowlarr, "prowlarr_api_key": "tajne"}))).await;

    // The password is stored but never shown again.
    let (status, s) = send(a.clone(), me, req("PUT", "/api/settings", json!({"qbit_url": qbit, "qbit_auth": "password", "qbit_user": "u", "qbit_password": "heslo"}))).await;
    assert_eq!((status, &s["qbit_password"]), (200, &json!(true)));
    assert_eq!(send(a.clone(), me, req("PUT", "/api/settings", json!({"min_seeders": -1}))).await.0, 400);
    assert_eq!(send(a.clone(), me, req("PUT", "/api/settings", json!({"nezmysel": 1}))).await.0, 400);

    assert_eq!(send(a.clone(), me, req("POST", &best, json!({}))).await.0, 204);
    assert_eq!(send(a.clone(), me, req("POST", "/api/run/rss", json!({}))).await.1["picked"], 0, "automation does not pick the same again");
    assert_eq!(send(a.clone(), me, req("POST", &best, json!({}))).await.0, 502, "not the same twice");
    let body = sent.lock().unwrap().join("");
    assert_eq!(sent.lock().unwrap().len(), 1);
    assert!(body.contains("ransackarr") && body.contains("d4:infod4:name1:xee"));
    let (_, q) = send(a.clone(), me, req("GET", "/api/queue", json!({}))).await;
    assert_eq!((q["downloads"].as_array().unwrap().len(), q["problem"].is_null()), (1, true));

    // Another version: this one gets blocked, disappears from the list and there is no other suitable one.
    let hash = q["downloads"][0]["hash"].as_str().unwrap().to_string();
    assert_eq!(send(a.clone(), me, req("POST", "/api/queue/neznamy", json!({}))).await.0, 502);
    assert_eq!(send(a.clone(), me, req("POST", &format!("/api/queue/{hash}"), json!({}))).await, (200, json!({"next": null})));
    assert!(store.downloads().await.unwrap().is_empty());
    assert_eq!(store.blocked().await.unwrap().into_iter().collect::<Vec<_>>(), ["b"]);
    store.unblock("b").await.unwrap();

    // API key: the default way, it is not shown and does not go to another address.
    let set = |v: Value| send(a.clone(), me, req("PUT", "/api/settings", v));
    let check = || send(a.clone(), me, req("POST", "/api/test/qbit", json!({})));
    assert_eq!(set(json!({"qbit_auth": "key", "qbit_api_key": "qbt_zly"})).await.0, 200);
    assert!(check().await.1["error"].as_str().unwrap().contains("refused the API key"));
    let (_, s) = set(json!({"qbit_api_key": "qbt_spravny"})).await;
    assert_eq!(s["qbit_api_key"], true);
    assert_eq!(check().await, (200, json!({"text": "The connection works, qBittorrent v5.3.2"})));
    let (_, s) = set(json!({"qbit_url": "http://127.0.0.1:1"})).await;
    assert_eq!((&s["qbit_api_key"], &s["qbit_password"]), (&json!(false), &json!(false)));
    assert_eq!(set(json!({"qbit_auth": "ine"})).await.0, 400);

    // Blocking shows in the next search.
    assert_eq!(send(a.clone(), me, req("POST", &best.replace("grab", "block"), json!({}))).await.0, 204);
    let (_, again) = send(a.clone(), me, req("POST", "/api/releases", json!({"kind": "movie", "id": id}))).await;
    assert!(again.as_array().unwrap().iter().all(|r| r["accepted"] == false));
    assert_eq!(send(a.clone(), me, req("DELETE", "/api/blocklist", json!({"guid": "b"}))).await.0, 204);

    // A movie we already have: the usual search rejects it, browsing versions compares.
    sqlx::query("UPDATE movie SET file = 'a.mkv', quality = 'HDTV-720p'").execute(&store.db).await.unwrap();
    let (_, plain) = send(a.clone(), me, req("POST", "/api/releases", json!({"kind": "movie", "id": id}))).await;
    assert!(plain[0]["accepted"] == false);
    let (_, all) = send(a.clone(), me, req("POST", "/api/releases", json!({"kind": "movie", "id": id, "all": true}))).await;
    assert_eq!((&all[0]["accepted"], &all[0]["compare"]), (&json!(true), &json!("Higher resolution, you have HDTV-720p")));
    // A whole season we already have can be searched only this way.
    let silo = store.known_series().await.unwrap()[0].id;
    assert_eq!(send(a.clone(), me, req("POST", "/api/releases", json!({"kind": "series", "id": silo, "season": 1}))).await.0, 409);
    assert_eq!(send(a.clone(), me, req("POST", "/api/releases", json!({"kind": "series", "id": silo, "season": 1, "all": true}))).await.0, 200);
    sqlx::query("UPDATE movie SET file = NULL").execute(&store.db).await.unwrap();

    // An unmonitored movie is not missing. A simple form from a foreign page does not get through.
    assert_eq!(send(a.clone(), me, req("GET", "/api/plan", json!({}))).await.1["missing"][0]["title"], "Pelíšky");
    assert_eq!(send(a.clone(), me, req("PUT", &format!("/api/library/movie/{id}"), json!({"monitored": false}))).await.0, 204);
    assert!(send(a.clone(), me, req("GET", "/api/plan", json!({}))).await.1["missing"].as_array().unwrap().iter().all(|m| m["kind"] != "movie"));
    assert_eq!(send(a, me, Request::post("/api/run/rss").body(Body::empty()).unwrap()).await.0, 415);
}

#[tokio::test]
async fn background_jobs_are_spaced_out() {
    let store = Store::memory().await.unwrap();
    assert!(store.due("rss", 900).await.unwrap());
    assert!(!store.due("rss", 900).await.unwrap());
    assert!(store.due("missing", 900).await.unwrap());
}

#[tokio::test]
async fn storing_in_the_library() {
    use axum::{Json, Router, extract::Query, routing::get};
    use ransackarr::{decide::Target, tmdb::Kind};
    use std::{collections::HashMap, fs, sync::atomic::{AtomicU32, Ordering}};
    let store = Store::memory().await.unwrap();
    let dir = fixture();
    seed(&store).await;
    let write = |p: &str, text: &str| { let p = dir.join(p); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, text).unwrap(); };
    write("movies/P/a.mkv", "old movie");
    write("tv/Silo/a.mkv", "an episode I have");
    write("downloads/Pelisky/Pelisky.2160p.mkv", "new movie");
    write("downloads/Pelisky/Pelisky.2160p.cs.srt", "subtitles");
    write("downloads/Silo S01/Silo.S01E02.mkv", "episode");
    write("downloads/Silo S01/Silo.S01E01.mkv", "same quality");
    write("downloads/Silo S01/Silo.S01E77.mkv", "unknown one");

    let item = |hash: &str, progress: f64| json!({"hash": hash, "name": "x", "progress": progress, "state": "stalledUP", "save_path": "/downloads"});
    let file = |name: &str, size: i64| json!({"name": name, "size": size, "progress": 1, "priority": 1});
    let refreshed: Arc<AtomicU32> = Default::default();
    let seen = refreshed.clone();
    let deleted: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let log = deleted.clone();
    let list = json!([item("AA", 1.0), item("bb", 1.0), item("cc", 0.4), item("dd", 1.0)]);
    let watching = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let on_now = watching.clone();
    sqlx::query("UPDATE movie SET imdb_id = 'tt0000001' WHERE id = (SELECT min(id) FROM movie)").execute(&store.db).await.unwrap();
    sqlx::query("UPDATE series SET imdb_id = 'tt0000002' WHERE id = (SELECT min(id) FROM series)").execute(&store.db).await.unwrap();
    let fake = serve(Router::new()
        .route("/api/v2/torrents/info", get(move || async move { Json(list) }))
        .route("/api/v2/torrents/files", get(move |Query(q): Query<HashMap<String, String>>| async move {
            Json(match q["hash"].as_str() {
                "aa" => json!([file("Pelisky/Pelisky.2160p.mkv", 9), file("Pelisky/Pelisky.2160p.cs.srt", 7)]),
                "bb" => json!([file("Silo S01/Silo.S01E01.mkv", 15), file("Silo S01/Silo.S01E02.mkv", 7), file("Silo S01/Silo.S01E77.mkv", 7)]),
                _ => json!([file("../movies/P/a.mkv", 9)]),
            })
        }))
        .route("/api/v2/torrents/delete", axum::routing::post(move |body: String| async move { log.lock().unwrap().push(body); "" }))
        .route("/status/sessions", get(move || async move { Json(json!({"MediaContainer": {"Metadata": if on_now.load(Ordering::Relaxed) { json!([{"type": "movie", "ratingKey": "1"}, {"type": "episode", "grandparentRatingKey": "2", "parentIndex": 1, "index": 2}]) } else { json!([]) }}})) }))
        .route("/library/metadata/{id}", get(|axum::extract::Path(id): axum::extract::Path<String>| async move { Json(json!({"MediaContainer": {"Metadata": [{"Guid": [{"id": if id == "1" { "imdb://tt0000001" } else { "imdb://tt0000002" }}]}]}})) }))
        .route("/library/sections", get(|| async { Json(json!({"MediaContainer": {"Directory": [{"key": "1", "type": "movie"}, {"key": "2", "type": "show"}]}})) }))
        .route("/library/sections/{id}/refresh", get(move || async move { seen.fetch_add(1, Ordering::Relaxed); "" }))).await;

    let (movie, series) = (store.known_movies().await.unwrap()[0].id, store.known_series().await.unwrap()[0].id);
    let film = Target { kind: Some(Kind::Movie), id: movie, ..Default::default() };
    let silo = Target { kind: Some(Kind::Series), id: series, season: Some(1), ..Default::default() };
    store.start_download("aa", "guid-aa", &film, &[], "Pelisky (1999)(CZ)[2160p]", false, None).await.unwrap();
    store.start_download("bb", "guid-bb", &silo, &[], "Silo S01 (CZ)[1080p]", false, None).await.unwrap();
    store.start_download("cc", "guid-cc", &silo, &[2], "nedokoncene", true, None).await.unwrap();
    store.start_download("dd", "guid-dd", &film, &[], "utok (1999)", true, None).await.unwrap();

    let a = app_in(&store, None, &dir);
    let me = "10.0.0.2";
    let req = |method: &str, path: &str, body: Value| Request::builder().method(method).uri(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();
    let set = |v: Value| send(a.clone(), me, req("PUT", "/api/settings", v));
    set(json!({"qbit_url": fake, "qbit_api_key": "k", "plex_url": fake, "plex_token": "tajne"})).await;
    assert_eq!(a.import_done().await.unwrap(), 0, "nothing moves without permission");
    let (_, s) = set(json!({"import_files": true})).await;
    assert_eq!(s["plex_token"], true);

    let read = |p: &str| fs::read_to_string(dir.join(p)).ok();
    // Somebody is watching both, saving waits and nothing is reported as a problem. It is said only once.
    for _ in 0..2 {
        assert_eq!(a.import_done().await.unwrap(), 0);
    }
    assert_eq!(read("movies/P/a.mkv").as_deref(), Some("old movie"));
    let waits: i64 = sqlx::query_scalar("SELECT count(*) FROM event WHERE text LIKE 'Saving waits%'").fetch_one(&store.db).await.unwrap();
    let problems: i64 = sqlx::query_scalar("SELECT count(*) FROM download WHERE problem IS NOT NULL").fetch_one(&store.db).await.unwrap();
    assert_eq!((waits, problems), (3, 0));
    watching.store(false, Ordering::Relaxed);

    assert_eq!(a.import_done().await.unwrap(), 2);
    assert_eq!(read("movies/P/Pelisky.2160p.mkv").as_deref(), Some("new movie"));
    assert_eq!(read("movies/P/Pelisky.2160p.cs.srt").as_deref(), Some("subtitles"));
    assert!(read("downloads/Pelisky/Pelisky.2160p.mkv").is_some(), "the original stays for seeding");
    assert!(read("movies/P/a.mkv").is_none());
    let bin = fs::read_dir(dir.join("movies/.ransackarr-trash")).unwrap().next().unwrap().unwrap().path();
    assert_eq!(fs::read_to_string(bin.join("P/a.mkv")).unwrap(), "old movie");
    assert_eq!(read("tv/Silo/Season 1/Silo.S01E02.mkv").as_deref(), Some("episode"));
    assert_eq!(refreshed.load(Ordering::Relaxed), 2);
    // Without seeding only what was stored whole is deleted. "bb" has an unidentified file, so it stays.
    assert_eq!(*deleted.lock().unwrap(), ["hashes=aa&deleteFiles=true"]);

    let (_, m) = send(a.clone(), me, req("GET", &format!("/api/movies/{movie}"), json!({}))).await;
    assert_eq!((&m["movie"]["file"], &m["movie"]["quality"]), (&json!("Pelisky.2160p.mkv"), &json!("2160p")));

    // A finished one disappears, an unclear and a forged one stay with a reason and do not repeat by themselves.
    let (_, q) = send(a.clone(), me, req("GET", "/api/queue", json!({}))).await;
    let left: HashMap<String, String> = q["downloads"].as_array().unwrap().iter().map(|d| (d["hash"].as_str().unwrap().into(), d["problem"].as_str().unwrap_or("").into())).collect();
    assert_eq!(left.len(), 3);
    assert!(left["bb"].contains("Silo.S01E77.mkv") && left["cc"].is_empty() && left["dd"].contains("Invalid path"), "{left:?}");
    assert_eq!(a.import_done().await.unwrap(), 0);
    assert_eq!(send(a.clone(), me, req("PUT", "/api/queue/bb", json!({}))).await.0, 204);
    a.import_done().await.unwrap();
    assert_eq!(read("tv/Silo/Season 1/Silo.S01E02.mkv").as_deref(), Some("episode"));
    assert!(read("tv/Silo/a.mkv").is_some(), "the same quality is not replaced by itself");
    store.drop_download("bb").await.unwrap();
    store.start_download("bb", "guid-bb", &Target { browse: true, ..silo.clone() }, &[], "Silo S01 (CZ)[1080p]", true, None).await.unwrap();
    assert_eq!(a.import_done().await.unwrap(), 1);
    // "bb" has an unidentified file, so it would wait for the user. For the next step we treat it as settled.
    assert!(store.seeding().await.unwrap().is_empty());
    store.keep_seeding("bb").await.unwrap();
    // A stored torrent seeds until the user stops it. A foreign one cannot be deleted from here.
    let (_, q) = send(a.clone(), me, req("GET", "/api/queue", json!({}))).await;
    assert_eq!((q["seeding"][0]["hash"].as_str(), q["seeding"][0]["title"].as_str()), (Some("bb"), Some("Silo")));
    assert_eq!(send(a.clone(), me, req("DELETE", "/api/seeding/cc", json!({}))).await.0, 502);
    assert_eq!(send(a.clone(), me, req("DELETE", "/api/seeding/bb", json!({}))).await.0, 204);
    assert_eq!(deleted.lock().unwrap().last().unwrap(), "hashes=bb&deleteFiles=true");
    assert!(store.seeding().await.unwrap().is_empty());
    let (_, o) = send(a.clone(), me, req("GET", "/api/overview", json!({}))).await;
    assert_eq!(o["history"].as_array().unwrap().iter().filter(|e| e["event"] == "torrentRemoved").count(), 2);
    assert!(read("tv/Silo/a.mkv").is_none() && read("tv/Silo/Season 1/Silo.S01E01.mkv").is_some(), "a chosen replacement is");
    assert_eq!(send(a, me, req("DELETE", "/api/queue/dd", json!({}))).await.0, 204);
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn signing_in_with_plex() {
    use axum::{Json, Router, http::HeaderMap, routing::{get, post}};
    use std::sync::atomic::{AtomicBool, Ordering};
    let plex = |id: &'static str| Router::new()
        .route("/identity", get(move |h: HeaderMap| async move {
            assert!(h.get("x-plex-token").is_none(), "the identity is checked without a token");
            Json(json!({"MediaContainer": {"machineIdentifier": id}}))
        }))
        .route("/library/sections", get(|h: HeaderMap| async move {
            assert_eq!(h["x-plex-token"], "token-servera");
            Json(json!({"MediaContainer": {"Directory": [{"key": "1", "type": "movie"}]}}))
        }));
    let (stranger, mine) = (serve(plex("cudzi")).await, serve(plex("moj")).await);
    let signed: Arc<AtomicBool> = Default::default();
    let flag = signed.clone();
    let list = json!([
        {"name": "Kamarát", "clientIdentifier": "k", "provides": "server", "owned": false, "accessToken": "x", "connections": []},
        {"name": "Mobil", "clientIdentifier": "m", "provides": "player", "owned": true, "accessToken": "x", "connections": []},
        {"name": "Domáci", "clientIdentifier": "moj", "provides": "server", "owned": true, "accessToken": "token-servera",
         "connections": [{"uri": stranger, "local": true}, {"uri": mine, "local": false}]}]);
    let tv = serve(Router::new()
        .route("/api/v2/pins", post(|h: HeaderMap| async move {
            assert!(h["x-plex-client-identifier"].to_str().unwrap().starts_with("ransackarr-"));
            Json(json!({"id": 7, "code": "kod&1", "authToken": null}))
        }))
        .route("/api/v2/pins/7", get(move || async move { Json(json!({"id": 7, "code": "kod&1", "authToken": flag.load(Ordering::Relaxed).then_some("token-uctu")})) }))
        .route("/api/v2/resources", get(move |h: HeaderMap| async move { assert_eq!(h["x-plex-token"], "token-uctu"); Json(list) }))).await;

    let store = Store::memory().await.unwrap();
    let mut a = app(&store, None);
    a.plex = Arc::new(ransackarr::plex::Login::new(&tv, "http://127.0.0.1:1"));
    let go = |path: &str| send(a.clone(), "10.0.0.2", Request::post(path).header("content-type", "application/json").body(Body::from("{}")).unwrap());
    assert_eq!(go("/api/plex/check").await.0, 502, "without a started sign-in");
    let (_, r) = go("/api/plex/login").await;
    let url = r["url"].as_str().unwrap();
    assert!(url.starts_with("https://app.plex.tv/auth#?clientID=ransackarr-") && url.contains("code=kod%261"), "{url}");
    assert_eq!(go("/api/plex/check").await, (200, json!({"state": "waiting"})));
    signed.store(true, Ordering::Relaxed);
    assert_eq!(go("/api/plex/check").await, (200, json!({"state": "done", "name": "Domáci"})));
    let (_, s) = get_settings(&a).await;
    assert_eq!((&s["plex_url"], &s["plex_token"], &s["plex_name"]), (&json!(mine), &json!(true), &json!("Domáci")));
    assert!(!s.to_string().contains("token-"));
}

async fn get_settings(a: &web::App) -> (u16, Value) {
    send(a.clone(), "10.0.0.2", Request::get("/api/settings").body(Body::empty()).unwrap()).await
}

#[tokio::test]
async fn disk_check() {
    use ransackarr::tmdb::Kind;
    use std::fs;
    let store = Store::memory().await.unwrap();
    let dir = fixture();
    seed(&store).await;
    let write = |p: &str| { let p = dir.join(p); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, "x").unwrap(); };
    write("movies/P/Pelisky.1999.1080p.CZ.mkv");
    write("movies/Duna (2021)/Duna.2021.2160p.mkv");
    write("movies/Dune.2021.720p.mkv");
    write("movies/.ransackarr-trash/1/stare.mkv");
    write("movies/zoznam.m3u");
    write("tv/Silo/Season 1/Silo.S01E02.1080p.mkv");
    write("tv/Silo/Season 1/bonus.mkv");
    let a = app_in(&store, Some(fake_tmdb().await), &dir);
    let me = "10.0.0.2";
    let req = |path: &str, body: Value| Request::post(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();

    // A trial run changes nothing.
    let r = a.scan(None, false, false).await.unwrap();
    assert_eq!((r.found.len(), r.gone.len(), r.unclear.len(), r.unknown.len()), (2, 1, 1, 2), "{r:?}");
    assert_eq!(store.movie(1).await.unwrap().map(|m| json!(m)["file"].clone()), Some(json!("a.mkv")));

    let (status, r) = send(a.clone(), me, req("/api/scan/movie", json!({}))).await;
    assert_eq!((status, &r["found"]), (200, &json!(["Pelíšky"])));
    assert_eq!((r["unknown"][0]["name"].as_str(), r["unknown"][0]["sure"].as_bool()), (Some("Duna (2021)"), Some(true)));
    assert_eq!(json!(store.movie(1).await.unwrap().unwrap())["file"], "Pelisky.1999.1080p.CZ.mkv");
    let (_, r) = send(a.clone(), me, req("/api/scan/series", json!({}))).await;
    assert_eq!((&r["found"], &r["gone"]), (&json!(["Silo S01E02"]), &json!(["Silo S01E01"])));
    let (_, r) = send(a.clone(), me, req("/api/scan/series", json!({}))).await;
    assert_eq!((&r["found"], &r["gone"]), (&json!([]), &json!([])), "the second check has nothing to change");

    let adopt = |name: &str, id: i64| send(a.clone(), me, req("/api/adopt", json!({"kind": "movie", "name": name, "tmdb_id": id})));
    for bad in ["../tv", ".ransackarr-trash", "neexistuje", "P"] {
        assert_eq!(adopt(bad, 5).await.0, 502, "{bad}");
    }
    let (status, added) = adopt("Duna (2021)", 5).await;
    assert_eq!(status, 200);
    let m = json!(store.movie(added["id"].as_i64().unwrap()).await.unwrap().unwrap());
    assert_eq!((&m["path"], &m["file"], &m["quality"], &m["monitored"]), (&json!("/movies/Duna (2021)"), &json!("Duna.2021.2160p.mkv"), &json!("2160p"), &json!(false)));
    assert_eq!(adopt("Dune.2021.720p.mkv", 5).await.0, 502, "the movie already has a file");
    assert!(dir.join("movies/Dune.2021.720p.mkv").exists());
    let merge = |name: &str, how: &str| send(a.clone(), me, req("/api/adopt", json!({"kind": "movie", "name": name, "tmdb_id": 5, "how": how})));
    let id = added["id"].as_i64().unwrap();
    assert_eq!(merge("Dune.2021.720p.mkv", "version").await, (200, json!({"id": id})));
    assert!(dir.join("movies/Duna (2021)/Dune.2021.720p.mkv").exists() && dir.join("movies/Duna (2021)/Duna.2021.2160p.mkv").exists());
    let film = send(a.clone(), me, Request::get(format!("/api/movies/{id}")).body(Body::empty()).unwrap()).await.1;
    assert_eq!((&film["movie"]["file"], &film["versions"][0]["file"], &film["versions"][0]["quality"]), (&json!("Duna.2021.2160p.mkv"), &json!("Dune.2021.720p.mkv"), &json!("720p")));
    // The check leaves the version alone, and when it disappears from the disk, forgets it.
    a.scan(Some(Kind::Movie), true, false).await.unwrap();
    assert_eq!(store.versions(id).await.unwrap().len(), 1);
    fs::remove_file(dir.join("movies/Duna (2021)/Dune.2021.720p.mkv")).unwrap();
    a.scan(Some(Kind::Movie), true, false).await.unwrap();
    assert!(store.versions(id).await.unwrap().is_empty());
    // Replacement: the new file and subtitles in place, the old one to the trash, the empty folder disappears.
    write("movies/Duna Encore (2026)/Duna Encore 1080p.mkv");
    write("movies/Duna Encore (2026)/Duna Encore 1080p.cs.srt");
    assert_eq!(merge("Duna Encore (2026)", "replace").await.0, 200);
    assert_eq!(json!(store.movie(id).await.unwrap().unwrap())["file"], "Duna Encore 1080p.mkv");
    assert!(dir.join("movies/Duna (2021)/Duna Encore 1080p.cs.srt").exists() && !dir.join("movies/Duna Encore (2026)").exists() && !dir.join("movies/Duna (2021)/Duna.2021.2160p.mkv").exists());
    let bin = fs::read_dir(dir.join("movies/.ransackarr-trash")).unwrap().filter(|e| e.as_ref().unwrap().path().join("Duna (2021)/Duna.2021.2160p.mkv").exists()).count();
    assert_eq!(bin, 1);
    let del = |path: String, body: Value| send(a.clone(), me, Request::delete(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap());
    let bin = || async { send(a.clone(), me, Request::get("/api/trash").body(Body::empty()).unwrap()).await.1 };
    let place = |list: &Value, name: &str| { let x = list.as_array().unwrap().iter().find(|x| x["files"].to_string().contains(name)).unwrap().clone(); format!("/api/trash/{}/{}", x["kind"].as_str().unwrap(), x["id"].as_str().unwrap()) };
    // The file put back is another version, that one can be removed again. The main file cannot be deleted this way.
    let at = place(&bin().await, "Duna.2021.2160p.mkv");
    assert_eq!(send(a.clone(), me, req(&at, json!({}))).await.0, 204);
    assert_eq!(store.versions(id).await.unwrap()[0].file, "Duna.2021.2160p.mkv");
    assert_eq!(del(format!("/api/movies/{id}/version"), json!({"file": "Duna Encore 1080p.mkv"})).await.0, 502);
    assert_eq!(del(format!("/api/movies/{id}/version"), json!({"file": "Duna.2021.2160p.mkv"})).await.0, 204);
    assert!(store.versions(id).await.unwrap().is_empty() && !dir.join("movies/Duna (2021)/Duna.2021.2160p.mkv").exists());
    for bad in ["..", "abc", "99"] {
        assert_eq!(del(format!("/api/trash/movie/{bad}"), json!({})).await.0 / 100, 5, "{bad}");
    }
    // An old one is deleted by itself, a fresh one stays.
    write("movies/.ransackarr-trash/1000/X/stare.mkv");
    let before = bin().await.as_array().unwrap().len();
    assert_eq!(a.trash_expire().await.unwrap(), 2, "including item 1 from the test setup");
    assert_eq!(bin().await.as_array().unwrap().len(), before - 2);
    assert_eq!(del("/api/trash".into(), json!({})).await.0, 204);
    assert_eq!(bin().await, json!([]));

    // A second folder of a series: fills in the missing ones, then replaces the existing ones too.
    let show = send(a.clone(), me, req("/api/add", json!({"kind": "series", "tmdb_id": 8, "quality": "any", "dub": false, "seasons": []}))).await.1["id"].as_i64().unwrap();
    write("tv/Show/Season 1/Show.S01E01.720p.mkv");
    write("tv/Show/Season 1/Show.S01E01.720p.cs.srt");
    write("tv/Show/Season 1/Show.S05E05.mkv");
    let join = |how: &str| send(a.clone(), me, req("/api/adopt", json!({"kind": "series", "name": "Show", "tmdb_id": 8, "how": how})));
    sqlx::query("UPDATE episode SET file = 'Season 2/x.mkv' WHERE series_id = ? AND season = 2").bind(show).execute(&store.db).await.unwrap();
    let path: String = sqlx::query_scalar("SELECT substr(path, 5) FROM series WHERE id = ?").bind(show).fetch_one(&store.db).await.unwrap();
    write(&format!("tv/{path}/Season 2/x.mkv"));
    let (status, r) = join("version").await;
    assert_eq!((status, r["note"].as_str()), (200, Some("Moved: 1, left in the original folder: 1")));
    let there = |p: &str| dir.join("tv").join(p).exists();
    assert!(there(&format!("{path}/Season 1/Show.S01E01.720p.mkv")) && there(&format!("{path}/Season 1/Show.S01E01.720p.cs.srt")) && there("Show/Season 1/Show.S05E05.mkv"));
    write("tv/Show/Show.S01E01.1080p.mkv");
    assert_eq!(join("version").await.0, 502, "already have the episode");
    assert_eq!(join("replace").await.0, 200);
    let file = || sqlx::query_scalar::<_, String>("SELECT file FROM episode WHERE series_id = ? AND season = 1").bind(show).fetch_one(&store.db);
    assert_eq!(file().await.unwrap(), "Season 1/Show.S01E01.1080p.mkv");
    let list = bin().await;
    assert!(list[0]["files"].to_string().contains("cs.srt"), "subtitles go with the old file: {list}");
    assert_eq!(send(a.clone(), me, req(&place(&list, "720p.mkv"), json!({}))).await.0, 204);
    assert_eq!(file().await.unwrap(), "Season 1/Show.S01E01.720p.mkv", "the episodes swapped places");
    assert!(bin().await.to_string().contains("1080p"));
    write("movies/Dune.2021.720p.mkv");

    // A loose file gets its own folder.
    store.remove(Kind::Movie, added["id"].as_i64().unwrap()).await.unwrap();
    sqlx::query("DELETE FROM movie WHERE tmdb_id = 5").execute(&store.db).await.unwrap();
    assert_eq!(adopt("Dune.2021.720p.mkv", 5).await.0, 200);
    assert!(dir.join("movies/Dune - Part One (2021)/Dune.2021.720p.mkv").exists());

    // An unmounted disk must not wipe the library.
    for i in 0..60 {
        sqlx::query("INSERT INTO movie (tmdb_id, title, monitored, path, file) VALUES (?, 'X', 1, '/movies/X' || ?1, 'x.mkv')").bind(1000 + i).execute(&store.db).await.unwrap();
    }
    assert_eq!(send(a.clone(), me, req("/api/scan/movie", json!({}))).await.0, 502);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM movie WHERE title = 'X' AND file IS NOT NULL").fetch_one(&store.db).await.unwrap();
    assert_eq!(left, 60);
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn new_episodes_and_states() {
    let store = Store::memory().await.unwrap();
    seed(&store).await;
    let me = "10.0.0.2";
    let tmdb = fake_tmdb().await;
    let (_, show) = call(&store, me, Some(tmdb.clone()), post("series", 8, "application/json")).await;
    let id = show["id"].as_i64().unwrap();
    sqlx::query("DELETE FROM episode WHERE series_id = ? AND season = 1").bind(id).execute(&store.db).await.unwrap();
    let news = app(&store, Some(tmdb.clone())).refresh(true).await.unwrap();
    assert_eq!(news.len(), 1, "{news:?}");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM episode WHERE series_id = ?").bind(id).fetch_one(&store.db).await.unwrap();
    assert_eq!(n, 2);
    assert!(app(&store, Some(tmdb.clone())).refresh(true).await.unwrap().is_empty());

    // Without a digital date 90 days after cinemas count, in the queue it takes precedence.
    let (_, added) = call(&store, me, Some(tmdb), post("movie", 5, "application/json")).await;
    let film = ransackarr::decide::Target { kind: Some(ransackarr::tmdb::Kind::Movie), id: added["id"].as_i64().unwrap(), ..Default::default() };
    store.start_download("ab", "g", &film, &[], "Duna", true, None).await.unwrap();
    let (_, list) = get(&store, me, "/api/movies").await;
    let m = list.as_array().unwrap().iter().find(|m| m["id"] == added["id"]).unwrap();
    assert_eq!((&m["release_date"], &m["released"], &m["queued"]), (&json!("2021-12-14T00:00:00Z"), &json!(true), &json!(true)));

    // A stuck download is recognised only after a day without progress, a paused one is not.
    assert!(!store.progress("ab", 0.2, false).await.unwrap());
    let old = || sqlx::query("UPDATE download SET moved = unixepoch() - 90000").execute(&store.db);
    old().await.unwrap();
    assert!(!store.progress("ab", 0.2, true).await.unwrap());
    old().await.unwrap();
    assert!(store.progress("ab", 0.2, false).await.unwrap());
    assert!(!store.progress("ab", 0.3, false).await.unwrap());
}

#[tokio::test]
async fn second_episode_source() {
    use axum::{Json, Router, routing::get as route};
    let store = Store::memory().await.unwrap();
    seed(&store).await;
    // An imported series with other titles than TMDB has, which TVmaze knows.
    sqlx::query("UPDATE series SET tmdb_id = 8").execute(&store.db).await.unwrap();
    sqlx::query("UPDATE episode SET title = 'Freedom Day'").execute(&store.db).await.unwrap();
    let list = json!([{"season": 1, "number": 1, "name": "Freedom Day", "airdate": "2023-05-05"}, {"season": 1, "number": 3, "name": "Machines", "airdate": "2023-05-12"}, {"season": 1, "number": null, "name": "Special"}]);
    let maze = serve(Router::new().route("/lookup/shows", route(|| async { Json(json!({"id": 3})) })).route("/shows/3/episodes", route(|| async { Json(list) }))).await;
    let mut a = app(&store, Some(fake_tmdb().await));
    assert_eq!(a.refresh(false).await.unwrap(), ["Silo: different numbering, season 2 is not filled in"]);
    a.tvmaze = Some(ransackarr::tvmaze::Tvmaze::new(&maze).unwrap());
    assert_eq!(a.refresh(true).await.unwrap()[0], "Silo: new episodes: 1; different numbering, season 2 is not filled in");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM episode WHERE season = 1 AND number = 3 AND monitored").fetch_one(&store.db).await.unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn another_library_folder() {
    use ransackarr::tmdb::Kind;
    use std::fs;
    let store = Store::memory().await.unwrap();
    let dir = fs::canonicalize(fixture()).unwrap();
    seed(&store).await;
    let write = |p: &str| { let p = dir.join(p); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, "x").unwrap(); };
    write("movies/P/a.mkv");
    write("movies/P/b.mkv");
    write("tv/Silo/Season 1/Silo.S01E01.mkv");
    write("disk2/filmy/Duna (2021)/Duna.2021.2160p.mkv");
    write("disk2/filmy/P/ine.mkv");
    let a = app_in(&store, Some(fake_tmdb().await), &dir);
    let me = "10.0.0.2";
    let req = |method: &str, path: &str, body: Value| Request::builder().method(method).uri(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();
    let extra = dir.join("disk2/filmy").to_str().unwrap().to_string();
    let folder = |method: &str, path: &str| send(a.clone(), me, req(method, "/api/folders", json!({"kind": "movie", "path": path})));
    let inner = dir.join("movies/P").to_str().unwrap().to_string();
    for bad in ["/", "/etc", "/neexistuje", "relativna", "/tmp/../etc", dir.to_str().unwrap(), &inner] {
        assert_eq!(folder("POST", bad).await.0, 502, "{bad}");
    }
    let q = |p: &str| req("GET", &format!("/api/browse?path={p}"), Value::Null);
    assert_eq!(send(a.clone(), me, q(dir.join("disk2").to_str().unwrap())).await, (200, json!(["filmy"])));
    assert_eq!(send(a.clone(), me, q("/etc")).await.0, 502);
    assert_eq!(folder("POST", &extra).await.0, 204);
    assert_eq!(folder("POST", &extra).await.0, 502, "not the same one twice");
    let (_, list) = send(a.clone(), me, req("GET", "/api/folders", Value::Null)).await;
    // The folder P is in both roots, in the second one we do not know it yet.
    assert_eq!((list.as_array().unwrap().len(), &list[1]["path"], &list[1]["unmapped"], &list[1]["main"]), (3, &json!(extra), &json!(2), &json!(false)));

    let adopt = |body: Value| send(a.clone(), me, req("POST", "/api/adopt", body));
    assert_eq!(adopt(json!({"kind": "movie", "root": "/etc", "name": "Duna (2021)", "tmdb_id": 5})).await.0, 502);
    let (status, added) = adopt(json!({"kind": "movie", "root": extra, "name": "Duna (2021)", "tmdb_id": 5})).await;
    assert_eq!(status, 200, "{added}");
    let id = added["id"].as_i64().unwrap();
    let movie = || async { json!(store.movie(id).await.unwrap().unwrap()) };
    assert_eq!((&movie().await["path"], &movie().await["file"]), (&json!(format!("{extra}/Duna (2021)")), &json!("Duna.2021.2160p.mkv")));
    assert_eq!(json!(store.movie(1).await.unwrap().unwrap())["file"], "a.mkv", "the same name in another root changes nothing");

    // A move between roots is refused, within one it works including the trash.
    write("movies/Dune.2021.720p.mkv");
    assert_eq!(adopt(json!({"kind": "movie", "name": "Dune.2021.720p.mkv", "tmdb_id": 5, "how": "version"})).await.0, 502);
    assert!(dir.join("movies/Dune.2021.720p.mkv").exists());
    write("disk2/filmy/Dune.2021.720p.mkv");
    assert_eq!(adopt(json!({"kind": "movie", "root": extra, "name": "Dune.2021.720p.mkv", "tmdb_id": 5, "how": "replace"})).await.0, 200);
    assert_eq!(movie().await["file"], "Dune.2021.720p.mkv");
    assert!(dir.join("disk2/filmy/.ransackarr-trash").is_dir() && !dir.join("movies/.ransackarr-trash").exists());
    let (_, bin) = send(a.clone(), me, req("GET", "/api/trash", Value::Null)).await;
    assert_eq!(send(a.clone(), me, req("POST", &format!("/api/trash/movie/{}", bin[0]["id"].as_str().unwrap()), json!({}))).await.0, 204);
    assert!(dir.join("disk2/filmy/Duna (2021)/Duna.2021.2160p.mkv").exists());
    assert_eq!(send(a.clone(), me, req("DELETE", &format!("/api/movies/{id}/version"), json!({"file": "Duna.2021.2160p.mkv"}))).await.0, 204);
    assert!(!dir.join("disk2/filmy/Duna (2021)/Duna.2021.2160p.mkv").exists());

    assert_eq!(folder("DELETE", &extra).await.0, 502, "one in use cannot be removed");
    assert_eq!(folder("DELETE", "/movies").await.0, 502);
    // An unmounted additional disk neither stops the check nor deletes anything.
    fs::rename(dir.join("disk2"), dir.join("prec")).unwrap();
    write("movies/Nove (2020)/Nove.mkv");
    let r = a.scan(None, true, false).await.unwrap();
    assert!(r.gone.is_empty() && r.unclear[0].contains("cannot be read") && r.unknown.iter().any(|f| f.name == "Nove (2020)"), "{r:?}");
    assert_eq!(movie().await["file"], "Dune.2021.720p.mkv");
    sqlx::query("DELETE FROM movie WHERE id = ?").bind(id).execute(&store.db).await.unwrap();
    assert_eq!(folder("DELETE", &extra).await.0, 204);
    assert_eq!(a.roots(Kind::Movie).await.unwrap().len(), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn tracker_limits_and_goals() {
    use ransackarr::store::TrackerRow;
    let store = Store::memory().await.unwrap();
    seed(&store).await;
    let source = json!({"id": "x", "name": "X", "links": ["http://127.0.0.1:1/"], "search": {"paths": [{"path": "a"}], "rows": {"selector": "tr"}, "fields": {"title": {"text": "x"}}}}).to_string();
    let row = |options: Value| TrackerRow { id: 1, definition: "x".into(), name: "X".into(), url: "http://127.0.0.1:1/".into(), settings: "{}".into(), source: source.clone(), enabled: true, problem: None, options: options.to_string(), session: None };
    let a = app(&store, None);
    let me = "10.0.0.2";
    let req = |method: &str, path: &str, body: Value| Request::builder().method(method).uri(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();
    let id = store.known_movies().await.unwrap()[0].id;
    let search = || send(a.clone(), me, req("POST", "/api/releases", json!({"kind": "movie", "id": id})));

    store.save_tracker(&row(json!({"searches_per_day": 1, "seed_ratio": 1, "seed_hours": 48.5}))).await.unwrap();
    // The tracker does not answer, the attempt counts anyway.
    assert!(search().await.1["error"].as_str().unwrap().contains("does not answer"));
    assert_eq!(store.tracker_used(1).await.unwrap(), (1, 0));
    assert_eq!(search().await.1["error"], "The daily search limit is used up");
    assert_eq!(store.tracker_used(1).await.unwrap(), (1, 0));

    let (_, st) = send(a.clone(), me, req("GET", "/api/trackers/1/stats", Value::Null)).await;
    assert_eq!((&st["sum"]["searches"], &st["sum"]["errors"], &st["list"][0]["kind"]), (&json!(1), &json!(1), &json!("manual")));
    for want in [2, 3, 4, 4] {
        store.tracker_log(1, "auto", "x", 0, 5, Some("chyba")).await.unwrap();
        assert_eq!(store.tracker_failing(1).await.unwrap(), want);
    }
    store.tracker_log(1, "auto", "x", 3, 5, None).await.unwrap();
    assert_eq!(store.tracker_failing(1).await.unwrap(), 0);
    let (status, s) = send(a.clone(), me, req("PUT", "/api/settings", json!({"proxy_url": "socks5://u:tajne@10.0.0.9:1080"}))).await;
    assert_eq!((status, &s["proxy_url"]), (200, &json!(true)));
    assert_eq!(send(a.clone(), me, req("PUT", "/api/settings", json!({"flaresolverr_url": "nic"}))).await.0, 400);

    // Only manually: automation leaves it out and does not end with an error.
    sqlx::query("DELETE FROM tracker_log").execute(&store.db).await.unwrap();
    assert_eq!(send(a.clone(), me, req("PUT", "/api/trackers/1", json!({"options": {"rss": false, "seed_ratio": 1, "seed_hours": 48.5}}))).await, (200, json!({"id": 1, "found": null})));
    assert_eq!(a.rss().await.unwrap(), 0);
    assert_eq!(store.tracker_used(1).await.unwrap(), (0, 0));
    assert_eq!(send(a.clone(), me, req("PUT", "/api/trackers/1", json!({"options": {"timeout": 1}}))).await.0, 502);

    let film = store.target(ransackarr::tmdb::Kind::Movie, id, None, None, ransackarr::store::Scope::All).await.unwrap().unwrap();
    store.start_download("aa", "g", &film, &[], "Film", true, Some(1)).await.unwrap();
    store.keep_seeding("aa").await.unwrap();
    let (_, q) = send(a.clone(), me, req("GET", "/api/queue", Value::Null)).await;
    assert_eq!((&q["seeding"][0]["goal_ratio"], &q["seeding"][0]["goal_hours"]), (&json!(1.0), &json!(48.5)));
    assert_eq!(send(a.clone(), me, req("DELETE", "/api/trackers/1", json!({}))).await.0, 204);
    assert_eq!(store.seeding().await.unwrap()[0].goal_ratio, None);

    // The old switch turned both on.
    sqlx::query("INSERT OR REPLACE INTO setting (key, value) VALUES ('settings', '{\"automation\":true}')").execute(&store.db).await.unwrap();
    let (_, s) = send(a.clone(), me, req("PUT", "/api/settings", json!({"automation": false}))).await;
    assert_eq!((&s["automation"], &s["auto_missing"]), (&json!(false), &json!(true)));
}

#[tokio::test]
async fn collections_and_video_data() {
    use ransackarr::probe::Media;
    let store = Store::memory().await.unwrap();
    let a = app(&store, Some(fake_tmdb().await));
    assert_eq!(send(a.clone(), "10.0.0.2", post("movie", 5, "application/json")).await.0, 201);
    // Data from an older version knows nothing about the collection, it gets filled in.
    sqlx::query("UPDATE meta SET body = json_remove(body, '$.collection')").execute(&store.db).await.unwrap();
    assert_eq!(store.without_collection("en").await.unwrap(), [5]);
    a.load_collections().await.unwrap();
    assert!(store.without_collection("en").await.unwrap().is_empty() && store.old_collections("en").await.unwrap().is_empty());
    let (_, c) = get(&store, "10.0.0.2", "/api/collections").await;
    let ids: Vec<_> = c[0]["parts"].as_array().unwrap().iter().map(|p| p["tmdb_id"].as_i64().unwrap()).collect();
    assert_eq!((c[0]["name"].as_str(), ids), (Some("Duna (kolekcia)"), vec![5, 6, 7]));

    sqlx::query("UPDATE movie SET file = 'Duna.mkv', size = 9").execute(&store.db).await.unwrap();
    let todo = store.unprobed().await.unwrap();
    assert_eq!((todo.len(), todo[0].2.as_str(), todo[0].3), (1, "Duna.mkv", Some(9)));
    let m = Media { width: 3840, height: 1600, video: Some("HEVC".into()), hdr: vec!["HDR10".into()], ..Default::default() };
    store.set_media(&todo[0].1, "Duna.mkv", Some(9), &m).await.unwrap();
    assert!(store.unprobed().await.unwrap().is_empty());
    let id = store.known_movies().await.unwrap()[0].id;
    let (_, film) = get(&store, "10.0.0.2", &format!("/api/movies/{id}")).await;
    assert_eq!((&film["media"]["Duna.mkv"]["video"], &film["meta"]["collection"]["tmdb_id"]), (&json!("HEVC"), &json!(70)));
    // A swapped file is read again.
    sqlx::query("UPDATE movie SET size = 10").execute(&store.db).await.unwrap();
    assert_eq!(store.unprobed().await.unwrap().len(), 1);
}

#[tokio::test]
async fn torrent_deleted_in_qbittorrent() {
    use axum::{Json, Router, extract::Query, routing::get as route};
    use std::collections::HashMap;
    let store = Store::memory().await.unwrap();
    seed(&store).await;
    // "bb" has another category, but it is still among all torrents.
    let fake = serve(Router::new().route("/api/v2/torrents/info", route(|Query(q): Query<HashMap<String, String>>| async move {
        Json(if q.get("hashes").is_some_and(|h| h == "bb") { json!([{"hash": "bb", "name": "x"}]) } else { json!([{"hash": "cc", "name": "x", "progress": 0.2}]) })
    }))).await;
    let a = app(&store, None);
    let body = Body::from(json!({"qbit_url": fake, "qbit_auth": "password"}).to_string());
    assert_eq!(send(a.clone(), "10.0.0.2", Request::put("/api/settings").header("content-type", "application/json").body(body).unwrap()).await.0, 200);
    let film = ransackarr::decide::Target { kind: Some(ransackarr::tmdb::Kind::Movie), id: store.known_movies().await.unwrap()[0].id, ..Default::default() };
    for h in ["aa", "bb", "cc"] {
        store.start_download(h, h, &film, &[], h, true, None).await.unwrap();
    }
    a.import_done().await.unwrap();
    assert_eq!(store.jobs().await.unwrap().len(), 3, "a short outage deletes nothing");
    sqlx::query("UPDATE download SET gone = gone - 400 WHERE gone > 0").execute(&store.db).await.unwrap();
    a.import_done().await.unwrap();
    let mut left: Vec<_> = store.jobs().await.unwrap().into_iter().map(|j| j.hash).collect();
    left.sort();
    assert_eq!(left, ["bb", "cc"]);
    // A seeded torrent is forgotten the same way, not during a short outage.
    sqlx::query("INSERT INTO seeding (hash, name) VALUES ('aa', 'a'), ('bb', 'b'), ('cc', 'c')").execute(&store.db).await.unwrap();
    a.import_done().await.unwrap();
    assert_eq!(store.seeding().await.unwrap().len(), 3);
    sqlx::query("UPDATE seeding SET gone = gone - 400 WHERE gone > 0").execute(&store.db).await.unwrap();
    a.import_done().await.unwrap();
    let mut left: Vec<_> = store.seeding().await.unwrap().into_iter().map(|x| x.hash).collect();
    left.sort();
    assert_eq!(left, ["bb", "cc"]);
    let (_, o) = get(&store, "10.0.0.2", "/api/overview").await;
    assert!(o["history"].as_array().unwrap().iter().any(|e| e["event"] == "torrentGone" && e["name"] == "aa"));
}

#[tokio::test]
async fn deleting_profiles_and_lists() {
    use axum::{Json, Router, routing::{get as route, post as route_post}};
    use ransackarr::tmdb::Kind;
    use std::{fs, sync::Mutex};
    let store = Store::memory().await.unwrap();
    let dir = fixture();
    let write = |p: &str| { let p = dir.join(p); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, "x").unwrap(); };
    fs::create_dir_all(dir.join("movies")).unwrap();
    let a = app_in(&store, Some(fake_tmdb().await), &dir);
    let me = "10.0.0.2";
    let go = |method: &str, path: String, body: Value| send(a.clone(), me, Request::builder().method(method).uri(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap());

    // A custom profile: an invalid one does not get through, a used one cannot be removed.
    let (_, p) = go("GET", "/api/profiles".into(), json!({})).await;
    let mut list = p["profiles"].as_array().unwrap().clone();
    assert_eq!(list.len(), 3);
    list.push(json!({"id": "moj", "name": "Môj", "allowed": ["1080-web"], "cutoff": "2160-web"}));
    assert_eq!(go("PUT", "/api/profiles".into(), json!(list)).await.0, 502);
    list[3]["cutoff"] = json!("1080-web");
    list[3]["max_movie_gb"] = json!(-5);
    assert_eq!(go("PUT", "/api/profiles".into(), json!(list)).await.0, 502);
    list[3]["max_movie_gb"] = json!(15);
    list[3]["max_episode_gb"] = json!(4.5);
    assert_eq!(go("PUT", "/api/profiles".into(), json!(list)).await.0, 204);
    let saved = &go("GET", "/api/profiles".into(), json!({})).await.1["profiles"][3];
    assert_eq!((&saved["max_movie_gb"], &saved["max_episode_gb"]), (&json!(15.0), &json!(4.5)));
    assert_ne!(go("POST", "/api/add".into(), json!({"kind": "movie", "tmdb_id": 5, "quality": "neznamy", "dub": true})).await.0, 201);

    // A list adds a new title once, a broken title does not stop it.
    let l = json!({"name": "Populárne", "kind": "movie", "source": "trending", "quality": "moj", "dub": true, "limit": 20, "enabled": true});
    let (status, l) = go("POST", "/api/lists".into(), l).await;
    assert_eq!(status, 200);
    let run = || go("POST", format!("/api/lists/{}", l["id"]), json!({}));
    assert_eq!(run().await, (200, json!({"added": 1})));
    assert_eq!(run().await, (200, json!({"added": 0})));
    assert_eq!(go("PUT", "/api/profiles".into(), json!(list[..3])).await.0, 502, "the profile is in use");
    let id = store.known_movies().await.unwrap()[0].id;
    let path = store.movie(id).await.unwrap().map(|m| json!(m)["path"].as_str().unwrap()[1..].to_string()).unwrap();

    // Only the files: they go to the trash, the movie stays unmonitored.
    write(&format!("{path}/Duna.2021.1080p.mkv"));
    write(&format!("{path}/poster.jpg"));
    a.scan(Some(Kind::Movie), true, false).await.unwrap();
    let del = |body: Value| go("DELETE", format!("/api/library/movie/{id}"), body);
    assert_eq!(del(json!({"what": "vsetko"})).await.0, 400);
    assert_eq!(del(json!({"what": "files"})).await, (200, json!({"files": 1})));
    let m = json!(store.movie(id).await.unwrap().unwrap());
    assert_eq!((m["file"].is_null(), &m["monitored"]), (true, &json!(false)));
    assert!(!dir.join(&path).join("Duna.2021.1080p.mkv").exists() && dir.join(&path).join("poster.jpg").exists());

    // A title with its files and download. The neighbouring folder stays, the list does not bring it back.
    let gone: Arc<Mutex<Vec<String>>> = Default::default();
    let log = gone.clone();
    let qbit = serve(Router::new()
        .route("/api/v2/auth/login", route_post(|| async { ([("set-cookie", "SID=abc; HttpOnly")], "Ok.") }))
        .route("/api/v2/torrents/info", route(|| async { Json(json!([])) }))
        .route("/api/v2/torrents/delete", route_post(move |b: String| async move { log.lock().unwrap().push(b); "" }))).await;
    write(&format!("{path}/Duna.2021.1080p.mkv"));
    write("movies/Iny/iny.mkv");
    a.scan(Some(Kind::Movie), true, false).await.unwrap();
    let film = ransackarr::decide::Target { kind: Some(Kind::Movie), id, ..Default::default() };
    store.start_download("aabb", "g", &film, &[], "Duna", true, None).await.unwrap();
    let all = json!({"what": "all", "exclude": true});
    go("PUT", "/api/settings".into(), json!({"qbit_url": "http://127.0.0.1:1", "qbit_auth": "password"})).await;
    assert_eq!(del(all.clone()).await.0, 502, "nothing is deleted without qBittorrent");
    assert!(dir.join(&path).join("Duna.2021.1080p.mkv").exists() && store.movie(id).await.unwrap().is_some());
    go("PUT", "/api/settings".into(), json!({"qbit_url": qbit})).await;
    assert_eq!(del(all).await, (200, json!({"files": 1})));
    assert!(gone.lock().unwrap()[0].contains("aabb"));
    assert!(!dir.join(&path).exists() && dir.join("movies/Iny/iny.mkv").exists() && store.movie(id).await.unwrap().is_none());
    assert!(go("GET", "/api/trash".into(), json!({})).await.1.to_string().contains("poster.jpg"));
    assert_eq!(run().await, (200, json!({"added": 0})));
    assert_eq!(go("DELETE", "/api/excluded/movie/5".into(), json!({})).await.0, 204);
    assert_eq!(run().await, (200, json!({"added": 1})));

    // Events are recorded and the pulse moved.
    let (_, e) = go("GET", "/api/events".into(), json!({})).await;
    assert!(e["events"].to_string().contains("deleted title and files") && e["now"].as_array().is_some());
    let (_, bad) = go("GET", "/api/events?level=warn".into(), json!({})).await;
    assert!(bad["events"].as_array().unwrap().iter().all(|x| x["level"] != "info") && bad["events"].to_string().contains("404"));
    let before = go("GET", "/api/pulse".into(), json!({})).await.1["at"].clone();
    store.say(ransackarr::events::Level::Error, "Test", "chyba (https://x.y/z?apikey=tajne)").await;
    assert_ne!(go("GET", "/api/pulse".into(), json!({})).await.1["at"], before);
    assert!(!go("GET", "/api/events".into(), json!({})).await.1.to_string().contains("tajne"));
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn monitoring_a_series() {
    let store = Store::memory().await.unwrap();
    let tmdb = fake_tmdb().await;
    let me = "10.0.0.2";
    let watched = |id: i64| { let store = store.clone(); async move { sqlx::query_as::<_, (i64, bool)>("SELECT season, monitored FROM episode WHERE series_id = ? ORDER BY season").bind(id).fetch_all(&store.db).await.unwrap() } };
    let body = json!({"kind": "series", "tmdb_id": 8, "quality": "any", "dub": false, "seasons": [1], "follow": "future"});
    let add = Request::post("/api/add").header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();
    let id = call(&store, me, Some(tmdb.clone()), add).await.1["id"].as_i64().unwrap();
    assert_eq!(watched(id).await, [(1, false), (2, true)], "future ones take precedence over the choice");
    let put = |v: &str| Request::put(format!("/api/library/series/{id}")).header("content-type", "application/json").body(Body::from(json!({"follow": v}).to_string())).unwrap();
    for (how, want) in [("all", [true, true]), ("last", [false, true]), ("none", [false, false])] {
        assert_eq!(call(&store, me, None, put(how)).await.0, 204);
        assert_eq!(watched(id).await.iter().map(|w| w.1).collect::<Vec<_>>(), want, "{how}");
    }
    // A new season follows the choice, not the last season.
    assert_eq!(call(&store, me, None, put("last")).await.0, 204);
    sqlx::query("DELETE FROM episode WHERE season = 2").execute(&store.db).await.unwrap();
    app(&store, Some(tmdb)).refresh(true).await.unwrap();
    assert_eq!(watched(id).await, [(1, false), (2, true)]);
}

#[tokio::test]
async fn delayed_download() {
    use axum::{Json, Router, http::HeaderMap, routing::{get as route, post as route_post}};
    let store = Store::memory().await.unwrap();
    let dir = fixture();
    seed(&store).await;
    for d in ["movies", "tv", "downloads"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    sqlx::query("UPDATE movie SET file = NULL, want_quality = '1080p'").execute(&store.db).await.unwrap();
    let prowlarr = serve(Router::new()
        .route("/api/v1/search", route(|h: HeaderMap| async move { Json(json!([{"guid": "b", "title": "Pelisky (1999)(CZ)[1080p]", "indexer": "T", "protocol": "torrent", "size": 5_000_000_000i64, "seeders": 9, "downloadUrl": format!("http://{}/1/download", h["host"].to_str().unwrap()), "categories": [{"id": 2000}]}])) }))
        .route("/1/download", route(|| async { b"d4:infod4:name1:xee".to_vec() }))).await;
    let qbit = serve(Router::new()
        .route("/api/v2/auth/login", route_post(|| async { ([("set-cookie", "SID=abc; HttpOnly")], "Ok.") }))
        .route("/api/v2/torrents/info", route(|| async { Json(json!([])) }))
        .route("/api/v2/torrents/add", route_post(|| async { "Ok." }))).await;
    ransackarr::settings::Settings::update(&store, json!({"prowlarr_url": prowlarr, "prowlarr_api_key": "tajne"})).await.unwrap();
    let a = app_in(&store, None, &dir);
    let go = |method: &str, path: &str, body: Value| send(a.clone(), "10.0.0.2", Request::builder().method(method).uri(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap());
    let mut list = go("GET", "/api/profiles", json!({})).await.1["profiles"].clone();
    list[1]["cutoff"] = json!("1080-bluray");
    assert_eq!(go("PUT", "/api/profiles", list).await.0, 204);
    assert_eq!(go("PUT", "/api/settings", json!({"qbit_url": qbit, "qbit_auth": "password", "delay_hours": 5, "use_prowlarr": true, "min_free_gb": 0})).await.0, 200);

    for _ in 0..2 {
        assert_eq!(go("POST", "/api/run/rss", json!({})).await.1["picked"], 0);
    }
    let q = go("GET", "/api/queue", json!({})).await.1;
    assert_eq!((q["waiting"].as_array().unwrap().len(), q["downloads"].as_array().unwrap().len()), (1, 0));
    assert_eq!(a.after_wait().await.unwrap(), 0, "not the time yet");
    sqlx::query("UPDATE waiting SET until = 0").execute(&store.db).await.unwrap();
    // With too little space it keeps waiting and nothing is lost.
    assert_eq!(go("PUT", "/api/settings", json!({"min_free_gb": -1})).await.0, 400);
    assert_eq!(go("PUT", "/api/settings", json!({"min_free_gb": 100_000})).await.0, 200);
    assert_eq!(a.after_wait().await.unwrap(), 0, "little space");
    assert_eq!(store.waiting(true).await.unwrap().len(), 1);
    // When only the particular version does not fit, the title is put off and reported just once.
    store.stop_waiting(ransackarr::tmdb::Kind::Movie, 1, None).await.unwrap();
    for _ in 0..2 {
        assert_eq!(go("POST", "/api/run/rss", json!({})).await.1["picked"], 0);
    }
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM event WHERE text LIKE '%too little disk%'").fetch_one(&store.db).await.unwrap(), 1);
    assert_eq!(store.waiting(false).await.unwrap().len(), 1);
    sqlx::query("UPDATE waiting SET until = 0").execute(&store.db).await.unwrap();
    assert_eq!(go("PUT", "/api/settings", json!({"min_free_gb": 0})).await.0, 200);
    assert_eq!(a.after_wait().await.unwrap(), 1);
    let q = go("GET", "/api/queue", json!({})).await.1;
    assert_eq!((q["waiting"].as_array().unwrap().len(), q["downloads"].as_array().unwrap().len()), (0, 1));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn managing_files() {
    use axum::{Json, Router, extract::Query, routing::{get as route, post as route_post}};
    use ransackarr::tmdb::Kind;
    use std::{collections::HashMap, fs};
    let store = Store::memory().await.unwrap();
    let dir = fixture().canonicalize().unwrap();
    let write = |p: &str| { let p = dir.join(p); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, "x").unwrap(); };
    let there = |p: &str| dir.join(p).is_file();
    for d in ["movies", "tv", "druhy", "downloads"] { fs::create_dir_all(dir.join(d)).unwrap(); }
    let a = app_in(&store, Some(fake_tmdb().await), &dir);
    let me = "10.0.0.2";
    let go = |method: &str, path: String, body: Value| send(a.clone(), me, Request::builder().method(method).uri(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap());
    let second = dir.join("druhy").to_str().unwrap().to_string();
    a.add_root(Kind::Movie, &second).await.unwrap();

    // Adding without monitoring and into another folder. A foreign folder does not get through.
    let film = |root: &str| go("POST", "/api/add".into(), json!({"kind": "movie", "tmdb_id": 5, "quality": "1080p", "dub": true, "monitored": false, "root": root}));
    assert_ne!(film("/etc").await.0, 201);
    let id = film(&second).await.1["id"].as_i64().unwrap();
    let get_film = || async { json!(store.movie(id).await.unwrap().unwrap()) };
    let m = get_film().await;
    assert_eq!((&m["monitored"], m["path"].as_str().unwrap().starts_with(&second)), (&json!(false), true));
    let (_, d) = go("GET", format!("/api/movies/{id}"), json!({})).await;
    assert_eq!((&d["meta"]["crew"][0]["name"], &d["meta"]["crew"][0]["role"], d["meta"]["crew"].as_array().unwrap().len()), (&json!("Režisér"), &json!("Director"), 2));

    // Renaming together with subtitles, the same name for two files does not get through.
    let folder = "druhy/Dune - Part One (2021)";
    write(&format!("{folder}/Duna.2021.1080p.CZ.mkv"));
    write(&format!("{folder}/Duna.2021.1080p.CZ.cs.srt"));
    a.scan(Some(Kind::Movie), true, false).await.unwrap();
    let base = format!("/api/library/movie/{id}");
    let (_, plan) = go("GET", format!("{base}/rename"), json!({})).await;
    assert_eq!(plan, json!([{"from": "Duna.2021.1080p.CZ.mkv", "to": "Dune - Part One (2021) [1080p].mkv"}]));
    assert_eq!(go("POST", format!("{base}/rename"), json!({"files": ["ine.mkv"]})).await.1["renamed"], 0);
    assert_eq!(go("POST", format!("{base}/rename"), json!({})).await.1["renamed"], 1);
    assert!(there(&format!("{folder}/Dune - Part One (2021) [1080p].mkv")) && there(&format!("{folder}/Dune - Part One (2021) [1080p].cs.srt")));
    assert_eq!(get_film().await["file"], "Dune - Part One (2021) [1080p].mkv");
    assert_eq!(go("GET", format!("{base}/rename"), json!({})).await.1, json!([]));
    assert_eq!(go("PUT", "/api/settings".into(), json!({"episode_pattern": "{title}"})).await.0, 400);

    // A second file: a version, then the main one. Deleting the main one brings back the first one.
    write(&format!("{folder}/Duna.2160p.mkv"));
    let put = |v: Value| go("PUT", format!("{base}/files"), v);
    assert_eq!(put(json!({"file": "../../tajne.mkv"})).await.0, 502);
    assert_eq!(put(json!({"file": "Duna.2160p.mkv"})).await.0, 204);
    assert_eq!(put(json!({"file": "Duna.2160p.mkv", "main": true})).await.0, 204);
    let (_, l) = go("GET", format!("{base}/files"), json!({})).await;
    let role = |l: &Value, f: &str| l["files"].as_array().unwrap().iter().find(|x| x["file"] == f).unwrap()["role"].clone();
    assert_eq!((role(&l, "Duna.2160p.mkv"), role(&l, "Dune - Part One (2021) [1080p].mkv")), (json!("main"), json!("version")));
    assert_eq!(go("DELETE", format!("{base}/files"), json!({"file": "Duna.2160p.mkv"})).await.0, 204);
    assert_eq!(get_film().await["file"], "Dune - Part One (2021) [1080p].mkv");
    assert!(store.versions(id).await.unwrap().is_empty() && !there(&format!("{folder}/Duna.2160p.mkv")));

    // A move to the main folder.
    assert_eq!(go("POST", "/api/move".into(), json!({"kind": "movie", "ids": [id], "root": "/nikde"})).await.0, 502);
    a.clone().move_titles(Kind::Movie, vec![id], "/movies".into()).await;
    assert_eq!(get_film().await["path"], "/movies/Dune - Part One (2021)");
    assert!(there("movies/Dune - Part One (2021)/Dune - Part One (2021) [1080p].mkv") && !dir.join(folder).exists());
    let r = a.scan(Some(Kind::Movie), true, false).await.unwrap();
    assert!(r.gone.is_empty() && r.found.is_empty(), "{r:?}");

    // A foreign torrent is assigned to a series, its unidentified file then to an episode.
    let qbit = serve(Router::new()
        .route("/api/v2/auth/login", route_post(|| async { ([("set-cookie", "SID=abc; HttpOnly")], "Ok.") }))
        .route("/api/v2/torrents/files", route(|| async { Json(json!([{"name": "Pack/prva.mkv", "size": 1, "progress": 1, "priority": 1}, {"name": "Pack/druha.mkv", "size": 1, "progress": 1, "priority": 1}])) }))
        .route("/api/v2/torrents/info", route(|Query(_): Query<HashMap<String, String>>| async { Json(json!([{"hash": "AABB", "name": "Pack", "progress": 1.0, "state": "stalledUP", "save_path": "/downloads"}])) }))).await;
    write("downloads/Pack/prva.mkv");
    write("downloads/Pack/druha.mkv");
    go("PUT", "/api/settings".into(), json!({"qbit_url": qbit, "qbit_auth": "password", "import_files": true})).await;
    let show = go("POST", "/api/add".into(), json!({"kind": "series", "tmdb_id": 8, "quality": "any", "dub": false, "follow": "all"})).await.1["id"].as_i64().unwrap();
    let claim = |hash: &str| go("POST", format!("/api/queue/{hash}/claim"), json!({"kind": "series", "id": show}));
    assert_eq!(claim("ccdd").await.0, 502);
    assert_eq!(claim("aabb").await.0, 204);
    assert_eq!(claim("aabb").await.0, 502, "not the second time");
    assert!(!store.has_release("aabb").await.unwrap());
    a.import_done().await.unwrap();
    let (_, q) = go("GET", "/api/queue".into(), json!({})).await;
    assert!(q["downloads"][0]["problem"].as_str().is_some(), "{q}");
    let assign = |v: Value| go("PUT", "/api/queue/aabb/files".into(), v);
    assert_eq!(assign(json!([{"file": "Pack/prva.mkv", "season": 1, "episodes": [9]}])).await.0, 502);
    assert_eq!(assign(json!([{"file": "Pack/prva.mkv", "season": 1, "episodes": [1]}, {"file": "Pack/druha.mkv", "season": 1, "episodes": [1]}])).await.0, 502);
    assert_eq!(assign(json!([{"file": "Pack/druha.mkv", "season": 1, "episodes": [1]}])).await.0, 204);
    assert_eq!(a.import_done().await.unwrap(), 1);
    let (_, l) = go("GET", format!("/api/library/series/{show}/files"), json!({})).await;
    assert_eq!((l["files"].as_array().unwrap().len(), &l["files"][0]["file"], &l["files"][0]["episodes"]), (1, &json!("Season 1/Show - S01E01.mkv"), &json!([1])));
    assert_eq!(store.seeding().await.unwrap().len(), 1);
    // A file can be reassigned to another episode.
    let put = |v: Value| go("PUT", format!("/api/library/series/{show}/files"), v);
    assert_eq!(put(json!({"file": "Season 1/Show - S01E01.mkv", "season": 2, "episodes": [1]})).await.0, 204);
    let (_, l) = go("GET", format!("/api/library/series/{show}/files"), json!({})).await;
    assert_eq!(l["files"][0]["season"], 2);
    let (_, plan) = go("GET", format!("/api/library/series/{show}/rename"), json!({})).await;
    assert_eq!(plan[0]["to"], "Season 1/Show - S02E01.mkv");
    // Parsing a name shows the profiles too.
    let (_, p) = go("GET", "/api/parse?name=Duna.2021.1080p.WEB-DL.CZ".into(), json!({})).await;
    assert_eq!((&p["tier"], &p["profiles"][1]["enough"], &p["profiles"][2]["allowed"]), (&json!("1080p WEB"), &json!(true), &json!(false)));
    assert_eq!(go("GET", "/api/pulse".into(), json!({})).await.1["downloads"], 0);
    fs::remove_dir_all(dir).unwrap();
}

fn ask(method: &str, path: &str, body: Value) -> Request<Body> {
    Request::builder().method(method).uri(path).header("content-type", "application/json").body(Body::from(if body.is_null() { String::new() } else { body.to_string() })).unwrap()
}

#[tokio::test]
async fn protection_from_a_foreign_page() {
    let store = Store::memory().await.unwrap();
    let a = app(&store, None);
    let me = "10.0.0.2";
    let go = async |m: &str, p: &str, b: Value| send(a.clone(), me, ask(m, p, b)).await;
    // A request started on a foreign page does not get through even with the JSON type.
    let from = |m: &str, p: &str, site: &str, mode: &str| Request::builder().method(m).uri(p).header("content-type", "application/json").header("sec-fetch-site", site).header("sec-fetch-mode", mode).body(Body::empty()).unwrap();
    for (m, p, site, mode, bad) in [("GET", "/api/status", "same-origin", "cors", false), ("GET", "/", "cross-site", "navigate", false), ("GET", "/icon.png", "cross-site", "no-cors", false), ("GET", "/api/status", "same-site", "no-cors", false),
        ("GET", "/api/movies", "cross-site", "no-cors", true), ("POST", "/api/backups", "cross-site", "navigate", true), ("POST", "/api/backups", "same-site", "cors", true)] {
        assert_eq!(send(a.clone(), me, from(m, p, site, mode)).await.0 == 403, bad, "{m} {p} {site}");
    }
    assert_eq!(send(a.clone(), me, Request::delete("/api/library/movie/1").body(Body::empty()).unwrap()).await.0, 415);
    // The proxy password must not go to a changed FlareSolverr address.
    assert_eq!(go("PUT", "/api/settings", json!({"proxy_url": "http://u:h@p.example:1", "flaresolverr_url": "http://f1:1"})).await.0, 200);
    assert_eq!(go("PUT", "/api/settings", json!({"flaresolverr_url": "http://f2:1"})).await.0, 400);
    assert_eq!(go("PUT", "/api/settings", json!({"flaresolverr_url": ""})).await.0, 200);
    // The Ruddarr interface ended in 0.9.2.
    for p in ["/radarr/api/v3/movie", "/sonarr/api/v3/series", "/ping"] {
        assert_eq!(go("GET", p, Value::Null).await.0, 404, "{p}");
    }
    // The page can be added to the phone's home screen.
    let (code, m) = go("GET", "/manifest.webmanifest", Value::Null).await;
    assert_eq!((code, &m["display"], &m["icons"][0]["src"]), (200, &json!("standalone"), &json!("/touch.png")));
    assert_eq!(go("GET", "/touch.png", Value::Null).await.0, 200);
    // The calendar for the phone.
    let res = web::router(a.clone()).layer(MockConnectInfo(SocketAddr::from(([10, 0, 0, 2], 1)))).oneshot(Request::get("/calendar.ics?kind=movie").header("host", "localhost").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!((res.status().as_u16(), res.headers()["content-type"].to_str().unwrap()), (200, "text/calendar; charset=utf-8"));
}

#[tokio::test]
async fn changing_the_category() {
    use axum::{Form, Json, Router, extract::Query, routing::{get as route, post as route_post}};
    use std::{collections::HashMap, sync::Mutex};
    let dir = fixture();
    let store = Store::open(&dir.join("k.db")).await.unwrap();
    seed(&store).await;
    sqlx::query("INSERT INTO seeding (hash, name, movie_id) VALUES ('AA', 'Môj', 1)").execute(&store.db).await.unwrap();
    // Torrents (hash, category) and categories with a folder.
    type Fake = Arc<Mutex<(Vec<(String, String)>, HashMap<String, String>)>>;
    let st: Fake = Arc::new(Mutex::new((vec![("aa".into(), "stara".into()), ("cc".into(), "stara".into())], HashMap::from([("stara".into(), "/downloads/x".into())]))));
    let (s1, s2, s3, s4, s5) = (st.clone(), st.clone(), st.clone(), st.clone(), st.clone());
    type F = Form<HashMap<String, String>>;
    let qbit = serve(Router::new()
        .route("/api/v2/torrents/categories", route(move || async move { Json(json!(s1.lock().unwrap().1.iter().map(|(k, v)| (k.clone(), json!({"name": k, "savePath": v}))).collect::<serde_json::Map<_, _>>())) }))
        .route("/api/v2/torrents/info", route(move |Query(q): Query<HashMap<String, String>>| async move { Json(json!(s2.lock().unwrap().0.iter().filter(|t| t.1 == q["category"]).map(|t| json!({"hash": t.0, "name": "x", "progress": 1.0})).collect::<Vec<_>>())) }))
        .route("/api/v2/torrents/createCategory", route_post(move |Form(f): F| async move { if f["category"] == "zla" { return axum::http::StatusCode::CONFLICT; } s3.lock().unwrap().1.insert(f["category"].clone(), f["savePath"].clone()); axum::http::StatusCode::OK }))
        .route("/api/v2/torrents/setCategory", route_post(move |Form(f): F| async move { for t in &mut s4.lock().unwrap().0 { if f["hashes"].split('|').any(|h| h == t.0) { t.1 = f["category"].clone(); } } }))
        .route("/api/v2/torrents/removeCategories", route_post(move |Form(f): F| async move { s5.lock().unwrap().1.remove(&f["categories"]); }))).await;
    sqlx::query("INSERT INTO setting VALUES ('settings', ?)").bind(json!({"qbit_url": qbit, "qbit_auth": "key", "qbit_api_key": "k", "qbit_category": "stara"}).to_string()).execute(&store.db).await.unwrap();
    let a = app_in(&store, None, &dir);
    let save = async |c: &str| send(a.clone(), "10.0.0.2", ask("PUT", "/api/settings", json!({"qbit_category": c}))).await;

    // A refused category is not saved.
    assert_eq!(save("zla").await.0, 400);
    assert_eq!(get_settings(&a).await.1["qbit_category"], "stara");
    // A foreign torrent stays, so the old category stays too.
    assert_eq!(save("nova").await.0, 200);
    assert_eq!(st.lock().unwrap().0, [("aa".into(), "nova".into()), ("cc".into(), "stara".into())]);
    assert_eq!(st.lock().unwrap().1, HashMap::from([("stara".into(), "/downloads/x".into()), ("nova".into(), "/downloads/x".into())]));
    // An empty original category is removed.
    assert_eq!(save("dalsia").await.0, 200);
    assert!(!st.lock().unwrap().1.contains_key("nova") && st.lock().unwrap().0[0].1 == "dalsia");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn backup_and_restore() {
    let dir = fixture();
    let file = dir.join("ransackarr.db");
    let store = Store::open(&file).await.unwrap();
    seed(&store).await;
    let a = app_in(&store, None, &dir);
    let me = "10.0.0.2";
    let go = async |m: &str, p: &str, b: Value| send(a.clone(), me, ask(m, p, b)).await;
    // An empty new database is not backed up before the start.
    assert_eq!(go("GET", "/api/backups", Value::Null).await.1["list"], json!([]));
    sqlx::query("INSERT INTO tracker (definition, name, url, settings, source) VALUES ('x', 'Tajný', 'http://x', '{}', '')").execute(&store.db).await.unwrap();
    // An orphaned record does not get in the way of a restore.
    let mut raw = store.db.acquire().await.unwrap();
    sqlx::raw_sql("PRAGMA foreign_keys = OFF; INSERT INTO tracker_log (tracker, kind, text) VALUES (77, 'manual', 'x'); PRAGMA foreign_keys = ON;").execute(&mut *raw).await.unwrap();
    drop(raw);
    let (code, made) = go("POST", "/api/backups", Value::Null).await;
    assert_eq!(code, 200);
    let name = made["name"].as_str().unwrap().to_string();
    let path = dir.join("backups").join(&name);
    let mode = |p: &std::path::Path| std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(p).unwrap().permissions()) & 0o777;
    assert_eq!((mode(&path), mode(&dir.join("backups"))), (0o600, 0o700));

    sqlx::query("DELETE FROM series").execute(&store.db).await.unwrap();
    sqlx::query("DELETE FROM tracker").execute(&store.db).await.unwrap();
    sqlx::query("INSERT INTO movie (tmdb_id, title, monitored, path) VALUES (99, 'Neskorší', 1, '/movies/N')").execute(&store.db).await.unwrap();
    // An account created after the backup stays valid.
    assert_eq!(go("PUT", "/api/account", json!({"name": "ja", "password": "dlhe-heslo-1"})).await.0, 200);
    sqlx::query("INSERT INTO session (hash) VALUES ('x')").execute(&store.db).await.unwrap();
    assert_eq!(go("POST", &format!("/api/backups/{name}"), Value::Null).await.0, 204);
    let count = async |q: &'static str| sqlx::query_scalar::<_, i64>(q).fetch_one(&store.db).await.unwrap();
    assert_eq!((count("SELECT count(*) FROM movie").await, count("SELECT count(*) FROM series").await, count("SELECT count(*) FROM episode").await, count("SELECT count(*) FROM tracker").await), (1, 1, 2, 1));
    assert_eq!(count("SELECT count(*) FROM pragma_foreign_key_check").await, 0);
    assert_eq!((count("SELECT count(*) FROM setting WHERE key = 'account'").await, count("SELECT count(*) FROM session").await), (1, 1));
    // The connections are fine: foreign keys apply and the copy is not attached.
    for _ in 0..6 {
        assert_eq!(count("PRAGMA temp_store").await, 2);
        assert_eq!((count("PRAGMA foreign_keys").await, count("SELECT count(*) FROM pragma_database_list WHERE name = 'zaloha'").await), (1, 0));
    }
    // The state before the restore stayed in another backup, temporary files did not.
    let (_, l) = go("GET", "/api/backups", Value::Null).await;
    assert_eq!(l["list"].as_array().unwrap().iter().map(|b| b["reason"].as_str().unwrap()).collect::<std::collections::HashSet<_>>(), ["manual", "restore"].into());
    assert!(std::fs::read_dir(dir.join("backups")).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with('.')));

    // The second copy: neither our own folder nor a non-existent one can be chosen, all missing backups are added.
    let second = std::env::temp_dir().join(format!("ransackarr-druha-{}", std::process::id()));
    std::fs::create_dir_all(&second).unwrap();
    for bad in [dir.join("backups"), dir.clone(), dir.join("nie"), "/etc".into(), "/".into()] {
        assert_eq!(go("PUT", "/api/settings", json!({"backup_copy": bad})).await.0, 400, "{}", bad.display());
    }
    assert_eq!(go("PUT", "/api/settings", json!({"backup_copy": &second})).await.0, 200);
    let state = async || go("GET", "/api/health", Value::Null).await.1["items"].as_array().unwrap().iter().find(|i| i["key"] == "backupcopy").map(|i| i["state"].clone());
    assert_eq!(state().await, Some(json!("warn")));
    assert_eq!((a.copy_backups().await.unwrap(), a.copy_backups().await.unwrap()), (2, 0));
    assert_eq!(state().await, Some(json!("ok")));
    assert_eq!(go("POST", "/api/backups", Value::Null).await.0, 200);
    let copies: Vec<_> = std::fs::read_dir(&second).unwrap().flatten().collect();
    assert!(copies.len() >= 2 && copies.iter().all(|e| mode(&e.path()) == 0o600 && e.file_name().to_string_lossy().starts_with("ransackarr-")));
    // An unmounted disk does not stop the backup and the other settings can still be changed.
    std::fs::remove_dir_all(&second).unwrap();
    assert_eq!(state().await, Some(json!("bad")));
    assert_eq!(go("POST", "/api/backups", Value::Null).await.0, 200);
    assert_eq!(go("PUT", "/api/settings", json!({"backup_keep": 5})).await.0, 200);
    assert_eq!(go("PUT", "/api/settings", json!({"backup_copy": ""})).await.0, 200);
    assert_eq!(state().await, None);

    // The backup check: a good one passes, a damaged one shows on the Status page and the database is not touched.
    let newest = go("GET", "/api/backups", Value::Null).await.1["list"][0]["name"].as_str().unwrap().to_string();
    let health = async || go("GET", "/api/health", Value::Null).await.1["items"].as_array().unwrap().iter().find(|i| i["key"] == "backup").unwrap().clone();
    assert_eq!(go("POST", &format!("/api/backups/{newest}/check"), Value::Null).await.0, 204);
    assert!(health().await["text"].as_str().unwrap().contains(", verified"));
    let (archive, good) = (dir.join("backups").join(&newest), std::fs::read(dir.join("backups").join(&newest)).unwrap());
    std::fs::write(&archive, &good[..good.len() / 2]).unwrap();
    assert!(a.check_newest().await.is_err());
    let h = health().await;
    assert!(h["state"] == "bad" && h["text"].as_str().unwrap().contains("cannot be restored"), "{h}");
    std::fs::write(&archive, &good).unwrap();
    a.check_newest().await.unwrap();
    assert_eq!(health().await["state"], "ok");
    assert!(std::fs::read_dir(dir.join("backups")).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with('.')));

    // Neither a damaged nor a foreign backup changes anything.
    let bad = "ransackarr-20200101T000000Z-0.8.0-manual.zip";
    std::fs::write(dir.join("backups").join(bad), "nie je zip").unwrap();
    assert_eq!(go("POST", &format!("/api/backups/{bad}"), Value::Null).await.0, 502);
    assert_eq!(go("POST", "/api/backups/..%2Fransackarr.db", Value::Null).await.0, 502);
    assert_eq!(count("SELECT count(*) FROM movie").await, 1);
    assert_eq!(go("DELETE", &format!("/api/backups/{bad}"), Value::Null).await.0, 204);

    // A new version backs up the database before the start, the next start of the same one does not.
    sqlx::query("UPDATE setting SET value = '0.7.9' WHERE key = 'app_version'").execute(&store.db).await.unwrap();
    store.db.close().await;
    for _ in 0..2 {
        Store::open(&file).await.unwrap().db.close().await;
    }
    let updates = std::fs::read_dir(dir.join("backups")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with("-0.7.9-update.zip")).count();
    assert_eq!(updates, 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn status_and_new_version() {
    use axum::{Json, Router, http::HeaderMap, routing::get};
    let store = Store::memory().await.unwrap();
    let dir = fixture();
    let git = serve(Router::new().route("/api/v1/repos/ja/projekt/tags", get(|h: HeaderMap| async move {
        assert!(h.get("authorization").is_none());
        Json(json!([{"name": "v0.8.0"}, {"name": "v99.10.0"}, {"name": "v99.9.0"}, {"name": "pokus"}]))
    }))).await;
    let a = app_in(&store, None, &dir);
    let go = async |m: &str, p: &str, b: Value| send(a.clone(), "10.0.0.2", ask(m, p, b)).await;
    // The check is on and points to the public repository without any setup.
    let (_, s) = go("PUT", "/api/settings", json!({"min_free_gb": 0})).await;
    assert_eq!((&s["update_check"], &s["update_url"]), (&json!(true), &json!(ransackarr::health::REPO)));
    assert_eq!(go("PUT", "/api/settings", json!({"update_url": "nic"})).await.0, 400);
    assert_eq!(go("PUT", "/api/settings", json!({"update_url": format!("{git}/ja/projekt")})).await.0, 200);
    assert!(go("POST", "/api/test/version", Value::Null).await.1["text"].as_str().unwrap().contains("99.10.0"));
    assert_eq!(go("GET", "/api/status", Value::Null).await.1["update"]["version"], "99.10.0");
    assert_eq!(go("PUT", "/api/settings", json!({"update_url": "http://127.0.0.1:1/ja/projekt"})).await.0, 200);
    assert_eq!(go("GET", "/api/status", Value::Null).await.1["update"], Value::Null);

    std::fs::create_dir_all(dir.join("movies")).unwrap();
    let state = |h: &Value, key: &str| h["items"].as_array().unwrap().iter().find(|i| i["key"] == key).unwrap()["state"].clone();
    let (_, h) = go("GET", "/api/health", Value::Null).await;
    assert!(state(&h, "disk /movies") != "bad" && state(&h, "disk /tv") == "bad" && state(&h, "qbit") == "off" && state(&h, "tmdb") == "bad" && state(&h, "trackers") == "warn");
    assert!(go("GET", "/api/pulse", Value::Null).await.1["failing"].as_i64().unwrap() >= 2);
    std::fs::create_dir_all(dir.join("tv")).unwrap();
    go("GET", "/api/health", Value::Null).await;
    let texts: Vec<String> = sqlx::query_scalar("SELECT text FROM event WHERE area = 'Status' AND text LIKE 'Series%' ORDER BY id").fetch_all(&store.db).await.unwrap();
    assert_eq!(texts, ["Series: The folder is not available", "Series: fine again"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn choosing_notifications() {
    use axum::{Router, routing::post};
    use std::sync::Mutex;
    let store = Store::memory().await.unwrap();
    let dir = fixture();
    std::fs::create_dir_all(dir.join("movies")).unwrap();
    let got: Arc<Mutex<Vec<String>>> = Default::default();
    let g = got.clone();
    let hook = serve(Router::new().route("/", post(move |body: String| async move { g.lock().unwrap().push(body); }))).await;
    let a = app_in(&store, None, &dir);
    let set = async |space: bool| {
        sqlx::query("INSERT OR REPLACE INTO setting VALUES ('settings', ?)").bind(json!({"discord_webhook": hook, "tell_space": space, "min_free_gb": 0}).to_string()).execute(&store.db).await.unwrap();
    };
    let tv = dir.join("tv");
    // A missing disk is reported only when this kind is turned on.
    for (space, count) in [(true, 1), (false, 1)] {
        std::fs::create_dir_all(&tv).unwrap();
        set(space).await;
        a.health().await.unwrap();
        got.lock().unwrap().retain(|m| m.contains("Series"));
        std::fs::remove_dir_all(&tv).unwrap();
        a.health().await.unwrap();
        assert_eq!(got.lock().unwrap().iter().filter(|m| m.contains("Series")).count(), count, "{space}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A mail server that speaks just enough SMTP. Returns everything it was sent.
async fn fake_mail() -> (u16, Arc<std::sync::Mutex<String>>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (port, got) = (l.local_addr().unwrap().port(), Arc::new(std::sync::Mutex::new(String::new())));
    let g = got.clone();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let mut s = BufReader::new(s);
            s.write_all(b"220 test\r\n").await.unwrap();
            let (mut line, mut data) = (String::new(), false);
            while s.read_line(&mut line).await.unwrap_or(0) > 0 {
                g.lock().unwrap().push_str(&line);
                let answer = match line.trim_end() {
                    "." => { data = false; "250 ok" }
                    _ if data => "",
                    "DATA" => { data = true; "354 go" }
                    x if x.starts_with("RCPT TO:<nobody@") => "550 no such user",
                    "QUIT" => "221 bye",
                    _ => "250 ok",
                };
                if !answer.is_empty() { s.write_all(format!("{answer}\r\n").as_bytes()).await.unwrap(); }
                line.clear();
            }
        }
    });
    (port, got)
}

#[tokio::test]
async fn notification_services() {
    use axum::{Router, extract::Path, http::HeaderMap, routing::post};
    use ransackarr::{notify, settings::Settings};
    let got: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let (g, g2) = (got.clone(), got.clone());
    let url = serve(Router::new()
        .route("/{bot}/{method}", post(move |Path((bot, method)): Path<(String, String)>, body: String| async move {
            if bot != "bot123:good" { return (axum::http::StatusCode::UNAUTHORIZED, axum::Json(json!({"ok": false}))); }
            g.lock().unwrap().push(format!("{method} {body}"));
            (axum::http::StatusCode::OK, axum::Json(json!({"ok": true, "result": if method == "getUpdates" { json!([{"message": {"chat": {"id": 5, "first_name": "Old"}}}, {"message": {"chat": {"id": -42, "title": "Home"}}}, {"other": 1}]) } else { json!({}) }})))
        }))
        .route("/topic", post(move |h: HeaderMap, body: String| async move {
            let head = |n: &str| h.get(n).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
            if head("authorization") != "Bearer tk" { return axum::http::StatusCode::FORBIDDEN; }
            g2.lock().unwrap().push(format!("{} {} {body}", head("title"), head("priority")));
            axum::http::StatusCode::OK
        }))).await;
    let base = url.trim_end_matches('/');
    let mut s = Settings { language: "sk".into(), telegram_token: "123:good".into(), ntfy_url: format!("{base}/topic"), ntfy_token: "tk".into(), ..Settings::default() };

    // Telegram: the chat is found by itself and the token never gets into an error.
    assert_eq!(notify::telegram_chat(base, &s).await.unwrap(), ("-42".into(), "Home".into()));
    s.telegram_chat = "-42".into();
    notify::telegram(base, &s, "Test message from Ransackarr").await.unwrap();
    assert!(got.lock().unwrap().last().unwrap().starts_with(r#"sendMessage {"chat_id":"-42","text":"Skúšobná správa"#), "{:?}", got.lock().unwrap());
    s.telegram_token = "123:secret".into();
    for at in [base, "http://127.0.0.1:1"] {
        assert!(!format!("{:#}", notify::telegram(at, &s, "x").await.unwrap_err()).contains("secret"));
    }

    notify::ntfy(&s, "In the library: Žltá", true).await.unwrap();
    assert_eq!(got.lock().unwrap().last().unwrap(), "Ransackarr high V knižnici: Žltá");
    s.ntfy_token = String::new();
    assert!(notify::ntfy(&s, "x", false).await.unwrap_err().to_string().contains("refused access"));
    s.ntfy_url = "http://127.0.0.1:1/hidden-topic".into();
    assert!(!format!("{:#}", notify::ntfy(&s, "x", false).await.unwrap_err()).contains("hidden"));

    let (port, mail) = fake_mail().await;
    let mut s = Settings { mail_host: "127.0.0.1".into(), mail_port: port, mail_security: "none".into(), mail_from: "app@example.com".into(), mail_to: "a@example.com, b@example.com".into(), ..Settings::default() };
    notify::mail(&s, "In the library: Movie\r\nBcc: x@example.com").await.unwrap();
    let text = std::mem::take(&mut *mail.lock().unwrap());
    assert!(text.contains("RCPT TO:<a@example.com>") && text.contains("RCPT TO:<b@example.com>") && text.contains("Subject: In the library: Movie\r\n"), "{text}");
    assert!(!text.split("\r\n\r\n").next().unwrap().contains("Bcc"), "{text}");
    s.mail_to = "nobody@example.com".into();
    assert!(notify::mail(&s, "x").await.unwrap_err().to_string().contains("refused the message"));
    // A server without encryption gets nothing when encryption is asked for.
    mail.lock().unwrap().clear();
    s.mail_security = "starttls".into();
    assert!(notify::mail(&s, "x").await.is_err());
    assert!(!mail.lock().unwrap().contains("DATA"));
}

#[tokio::test]
async fn notification_settings() {
    let store = Store::memory().await.unwrap();
    let a = app(&store, None);
    let put = async |v: Value| send(a.clone(), "10.0.0.2", ask("PUT", "/api/settings", v)).await;
    let token = "123:abcdefghijklmnopqrstuvwxyz";
    let (code, v) = put(json!({"telegram_token": token, "telegram_chat": "5", "ntfy_url": "https://ntfy.example/t", "ntfy_token": "tk", "mail_host": "smtp.example", "mail_user": "u", "mail_password": "p", "mail_from": "a@example.com", "mail_to": "b@example.com"})).await;
    assert_eq!(code, 200, "{v}");
    // Secrets do not leave the server.
    for k in ["telegram_token", "ntfy_url", "ntfy_token", "mail_password"] { assert_eq!(v[k], true, "{k}"); }
    // A secret stays with the server it was entered for.
    assert_eq!(put(json!({"ntfy_url": "https://other.example/t"})).await.1["ntfy_token"], false);
    assert_eq!(put(json!({"mail_security": "none"})).await.0, 400);
    assert_eq!(put(json!({"mail_host": "other.example"})).await.1["mail_password"], false);
    assert_eq!(put(json!({"telegram_token": format!("{token}x")})).await.1["telegram_chat"], "");
    for bad in [json!({"telegram_token": "https://x"}), json!({"telegram_token": "1:aaaaaaaaaaaaaaaaaaaaaaaa/../x"}), json!({"ntfy_url": "https://ntfy.sh"}), json!({"mail_host": "http://x"}), json!({"mail_to": "nic"}), json!({"mail_from": "a@x.eu, b@x.eu"}), json!({"mail_port": 0}), json!({"mail_security": "x"})] {
        assert_eq!(put(bad.clone()).await.0, 400, "{bad}");
    }
}

#[tokio::test]
async fn interface_language() {
    let store = Store::memory().await.unwrap();
    let a = app(&store, Some(fake_tmdb().await));
    let page = async |path: &str, accept: &str| {
        let mut req = Request::get(path).header("host", "localhost").header("accept-language", accept).body(Body::empty()).unwrap();
        req.extensions_mut().insert(axum::extract::ConnectInfo("10.0.0.2:1000".parse::<SocketAddr>().unwrap()));
        String::from_utf8(web::router(a.clone()).oneshot(req).await.unwrap().into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
    };
    let go = async |m: &str, p: &str, b: Value| send(a.clone(), "10.0.0.2", ask(m, p, b)).await;
    let missing = async || go("GET", "/api/movies/999", json!({})).await.1["error"].clone();

    // A new installation picks the language by the first browser and then it does not change.
    assert!(page("/", "fr-FR,en;q=0.8").await.contains("lang=\"en\""));
    assert!(page("/", "sk").await.contains("lang=\"en\""));
    let js = page("/app.js", "sk").await;
    assert!(js.contains("Interactive search") && !js.contains("Interaktívne"));
    assert!(page("/api/changelog", "sk").await.starts_with("# Changes"));
    assert_eq!(missing().await, "Not found");
    assert_eq!(go("PUT", "/api/settings", json!({"language": "xx"})).await.1["error"], "Unknown language");

    // A translated profile name is not written to the database when saving.
    assert!(go("PUT", "/api/settings", json!({"language": "sk"})).await.0 < 300);
    let list = go("GET", "/api/profiles", json!({})).await.1["profiles"].clone();
    assert_eq!(list[0]["name"], "Akákoľvek");
    assert_eq!(missing().await, "Nenašlo sa");
    assert!(page("/", "en").await.contains("lang=\"sk\"") && page("/app.js", "en").await.contains("Interaktívne"));
    assert!(go("PUT", "/api/profiles", list).await.0 < 300);
    assert!(go("PUT", "/api/settings", json!({"language": "en"})).await.0 < 300);
    assert_eq!(go("GET", "/api/profiles", json!({})).await.1["profiles"][0]["name"], "Any");
    assert_eq!(missing().await, "Not found");
}

#[tokio::test]
async fn changing_the_language_changes_titles() {
    let store = Store::memory().await.unwrap();
    let a = app(&store, Some(fake_tmdb().await));
    let go = async |m: &str, p: &str, b: Value| send(a.clone(), "10.0.0.2", ask(m, p, b)).await;
    let episode = async || sqlx::query_scalar::<_, String>("SELECT title FROM episode WHERE season = 1").fetch_one(&store.db).await.unwrap();
    assert!(go("PUT", "/api/settings", json!({"language": "sk"})).await.0 < 300);
    for (kind, id) in [("movie", 5), ("series", 8)] {
        assert!(go("POST", "/api/add", json!({"kind": kind, "tmdb_id": id, "quality": "1080p", "dub": false, "seasons": [1, 2]})).await.0 < 300);
    }
    a.load_collections().await.unwrap();
    a.refresh(true).await.unwrap();
    assert_eq!((store.collections().await.unwrap()[0].name.as_str(), episode().await.as_str()), ("Duna (kolekcia)", "Prvá"));
    assert!(store.due("collections", 3600).await.unwrap() && !store.due("collections", 3600).await.unwrap());

    assert!(go("PUT", "/api/settings", json!({"language": "de"})).await.0 < 300);
    assert!(store.due("collections", 3600).await.unwrap());
    assert_eq!(go("GET", "/api/movies/999", json!({})).await.1["error"], "Nicht gefunden");
    // An opened detail stores the data in the new language sooner than the refresh, the episodes are renamed anyway.
    let id = go("GET", "/api/series", json!({})).await.1["series"][0]["id"].clone();
    assert!(go("GET", &format!("/api/series/{id}"), json!({})).await.0 < 300);
    a.load_collections().await.unwrap();
    a.refresh(true).await.unwrap();
    assert_eq!((store.collections().await.unwrap()[0].name.as_str(), episode().await.as_str()), ("Dune Filmreihe", "Die Erste"));
    assert_eq!(store.meta(ransackarr::tmdb::Kind::Movie, 5).await.unwrap().unwrap().0.lang, "de");
}

/// Signing in from outside with a real signature, the way a phone does it.
#[tokio::test]
async fn signing_in_from_outside() {
    use aws_lc_rs::{digest, encoding::AsDer, rand::SystemRandom, signature::{self, KeyPair}};
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    const HOST: &str = "ransackarr.example";
    let store = Store::memory().await.unwrap();
    seed(&store).await;
    let mut a = app(&store, None);
    a.access = Arc::new(Access::new(HOME, "172.19.0.9", HOST).unwrap());
    // Everything goes through the proxy, only the visitor's address differs.
    let go = async |from: &str, cookie: &str, method: &str, path: &str, body: Value| {
        let mut req = Request::builder().method(method).uri(path).header("host", HOST).header("x-forwarded-for", from).header("x-forwarded-proto", "https")
            .header("content-type", "application/json").header("cookie", cookie).header("user-agent", "Mozilla/5.0 (iPhone) Safari/604").body(Body::from(body.to_string())).unwrap();
        req.extensions_mut().insert(axum::extract::ConnectInfo("172.19.0.9:1000".parse::<SocketAddr>().unwrap()));
        let res = web::router(a.clone()).oneshot(req).await.unwrap();
        let cookie = res.headers().get("set-cookie").map(|c| c.to_str().unwrap().to_string()).unwrap_or_default();
        let status = res.status().as_u16();
        let body = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice::<Value>(&body).unwrap_or_default(), cookie)
    };
    let (home, out, none) = ("10.0.0.2", "8.8.8.8", json!({}));
    let secret = json!({"name": "Owner", "password": "a long secret password"});

    // Without an account and the switch everything is closed from outside, including the sign-in page.
    assert_eq!(go(out, "", "GET", "/", none.clone()).await.0, 403);
    assert_eq!(go(home, "", "PUT", "/api/account/access", json!({"outside": true})).await.0, 400);
    assert_eq!(go(home, "", "PUT", "/api/account", json!({"name": "Owner", "password": "short"})).await.0, 502);
    assert_eq!(go(home, "", "PUT", "/api/account", secret.clone()).await.0, 200);
    assert_eq!(go(out, "", "POST", "/api/login", secret.clone()).await.0, 403);
    assert_eq!(go(home, "", "PUT", "/api/account/access", json!({"outside": true})).await.0, 200);

    // From outside only the sign-in page, none of the data.
    assert_eq!(go(out, "", "GET", "/", none.clone()).await.0, 200);
    for (m, p) in [("GET", "/api/movies"), ("GET", "/api/settings"), ("GET", "/calendar.ics"), ("GET", "/api/account"), ("PUT", "/api/account"), ("POST", "/api/run/rss"), ("DELETE", "/api/library/movie/1"), ("GET", "/api/login/"), ("GET", "//api/movies")] {
        assert_eq!(go(out, "", m, p, secret.clone()).await.0, 401, "{p}");
    }
    assert_eq!(go(home, "", "GET", "/api/movies", none.clone()).await.0, 200);
    assert_eq!(go(out, "", "POST", "/api/login", json!({"name": "Owner", "password": "wrong password"})).await.0, 403);
    assert_eq!(go(out, "", "POST", "/api/login", json!({"name": "other", "password": "a long secret password"})).await.0, 403);
    let (status, _, set) = go(out, "", "POST", "/api/login", secret.clone()).await;
    assert_eq!(status, 200);
    for flag in ["__Host-ransackarr=", "Secure", "HttpOnly", "SameSite=Lax", "Path=/"] { assert!(set.contains(flag), "{set}"); }
    let cookie = set.split(';').next().unwrap().to_string();
    assert_eq!(go(out, &cookie, "GET", "/api/movies", none.clone()).await.0, 200);
    let stored: String = sqlx::query_scalar("SELECT hash FROM session").fetch_one(&store.db).await.unwrap();
    assert!(!cookie.contains(&stored));
    // Somebody signed in from outside cannot change the account or see the password hash.
    assert_eq!(go(out, &cookie, "PUT", "/api/account", secret.clone()).await.0, 403);
    assert_eq!(go(out, &cookie, "PUT", "/api/account/access", json!({"password": false})).await.0, 403);
    assert_eq!(go(out, &cookie, "POST", "/api/account/passkey/start", none.clone()).await.0, 403);
    assert_eq!(go(out, &cookie, "DELETE", "/api/account", none.clone()).await.0, 403);
    let me = go(out, &cookie, "GET", "/api/account", none.clone()).await.1;
    assert_eq!((me["local"].as_bool(), me["sessions"][0]["current"].as_bool(), me["sessions"][0]["name"].as_str()), (Some(false), Some(true), Some("iPhone, Safari")));
    assert!(!me.to_string().contains("salt") && !me.to_string().contains("hash"));
    let s = go(out, &cookie, "GET", "/api/settings", none.clone()).await.1;
    assert!(s.get("account").is_none());

    // Passkey: registration from home.
    assert_eq!(go(home, "", "PUT", "/api/account/access", json!({"password": false})).await.0, 400);
    let pair = signature::EcdsaKeyPair::generate(&signature::ECDSA_P256_SHA256_ASN1_SIGNING).unwrap();
    let spki = pair.public_key().as_der().unwrap();
    let client = |kind: &str, challenge: &Value, origin: &str| json!({"type": kind, "challenge": challenge, "origin": origin}).to_string();
    let auth = |host: &str, flags: u8, count: u32, new: bool| {
        let mut b = digest::digest(&digest::SHA256, host.as_bytes()).as_ref().to_vec();
        b.push(flags | if new { 0x40 } else { 0 });
        b.extend(count.to_be_bytes());
        if new { b.extend([0; 16]); b.extend(32u16.to_be_bytes()); b.extend([7; 32]); b.extend([0xa0; 40]); }
        b
    };
    let id = B64.encode([7; 32]);
    let origin = format!("https://{HOST}");
    let add = async |origin: &str, flags: u8| {
        let c = go(home, "", "POST", "/api/account/passkey/start", json!({})).await.1["challenge"].clone();
        go(home, "", "POST", "/api/account/passkey", json!({"id": id, "client": B64.encode(client("webauthn.create", &c, origin)), "auth": B64.encode(auth(HOST, flags, 0, true)), "key": B64.encode(spki.as_ref()), "alg": -7})).await.0
    };
    assert_eq!(add("https://zly.example", 5).await, 502);
    assert_eq!(add(&origin, 1).await, 502);
    assert_eq!(add(&origin, 5).await, 200);
    assert_eq!(go(home, "", "PUT", "/api/account/access", json!({"password": false})).await.0, 200);
    assert_eq!(go(out, "", "GET", "/api/login", none.clone()).await.1, json!({"setup": false, "password": false, "passkey": true}));
    assert_eq!(go(out, "", "POST", "/api/login", secret.clone()).await.0, 403);
    assert_eq!(go(home, "", "DELETE", "/api/account/passkey/1", none.clone()).await.0, 400);

    // Signing in with a passkey, with every possible mistake separately.
    let sign = async |origin: &str, host: &str, flags: u8, count: u32, broken: bool, used: Option<Value>| {
        let c = match used { Some(c) => c, None => go(out, "", "POST", "/api/login/start", json!({})).await.1["challenge"].clone() };
        let (client, auth) = (client("webauthn.get", &c, origin), auth(host, flags, count, false));
        let mut message = auth.clone();
        message.extend(digest::digest(&digest::SHA256, client.as_bytes()).as_ref());
        if broken { message.push(0); }
        let sig = pair.sign(&SystemRandom::new(), &message).unwrap();
        let r = go(out, "", "POST", "/api/login/finish", json!({"id": id, "client": B64.encode(client), "auth": B64.encode(auth), "signature": B64.encode(sig.as_ref())})).await;
        (r.0, r.2, c)
    };
    assert_eq!(sign("https://zly.example", HOST, 5, 1, false, None).await.0, 403);
    assert_eq!(sign(&origin, "zly.example", 5, 1, false, None).await.0, 403);
    assert_eq!(sign(&origin, HOST, 1, 1, false, None).await.0, 403);
    assert_eq!(sign(&origin, HOST, 5, 1, true, None).await.0, 403);
    assert_eq!(sign(&origin, HOST, 5, 1, false, Some(json!("made up"))).await.0, 403);
    let (status, set, used) = sign(&origin, HOST, 5, 2, false, None).await;
    assert_eq!(status, 200);
    let key_cookie = set.split(';').next().unwrap().to_string();
    assert_eq!(go(out, &key_cookie, "GET", "/api/movies", none.clone()).await.0, 200);
    // Neither a repeated challenge nor an older counter gets through.
    assert_eq!(sign(&origin, HOST, 5, 3, false, Some(used)).await.0, 403);
    assert_eq!(sign(&origin, HOST, 5, 2, false, None).await.0, 403);

    // Signing out, an old session, turning the access off.
    assert_eq!(go(out, &key_cookie, "POST", "/api/logout", none.clone()).await.0, 200);
    assert_eq!(go(out, &key_cookie, "GET", "/api/movies", none.clone()).await.0, 401);
    sqlx::query("UPDATE session SET seen = unixepoch() - 31 * 86400").execute(&store.db).await.unwrap();
    assert_eq!(go(out, &cookie, "GET", "/api/movies", none.clone()).await.0, 401);
    let (_, set, _) = sign(&origin, HOST, 5, 9, false, None).await;
    let last = set.split(';').next().unwrap().to_string();
    assert_eq!(go(home, "", "PUT", "/api/account/access", json!({"outside": false, "password": true})).await.0, 200);
    assert_eq!(go(out, &last, "GET", "/api/movies", none.clone()).await.0, 403);
    assert_eq!(go(home, "", "PUT", "/api/account/access", json!({"outside": true})).await.0, 200);
    assert_eq!(go(out, &last, "GET", "/api/movies", none.clone()).await.0, 401);

    // Password guessing is stopped, even with the right password, it does not limit anything from home.
    for _ in 0..5 { assert_eq!(go("9.9.9.9", "", "POST", "/api/login", json!({"name": "x", "password": "y"})).await.0, 403); }
    assert_eq!(go("9.9.9.9", "", "POST", "/api/login", secret.clone()).await.0, 429);
    assert_eq!(go(out, "", "POST", "/api/login", secret.clone()).await.0, 200);
    assert_eq!(go(home, "", "DELETE", "/api/account", none.clone()).await.0, 200);
    assert_eq!(go(out, "", "GET", "/", none).await.0, 403);
}

#[tokio::test]
async fn transfers_are_small() {
    let store = Store::memory().await.unwrap();
    let router = web::router(app(&store, None)).layer(MockConnectInfo("10.0.0.2:1000".parse::<SocketAddr>().unwrap()));
    let get = |name: &'static str, value: String| router.clone().oneshot(Request::get("/app.js").header("host", "localhost").header(name, value).body(Body::empty()).unwrap());
    let packed = get("accept-encoding", "gzip".into()).await.unwrap();
    assert_eq!((packed.status().as_u16(), &packed.headers()["content-encoding"]), (200, &"gzip".parse().unwrap()));
    let tag = packed.headers()["etag"].to_str().unwrap().to_string();
    let same = get("if-none-match", tag).await.unwrap();
    assert_eq!(same.status(), 304);
    assert!(same.headers().contains_key("content-security-policy") && same.into_body().collect().await.unwrap().to_bytes().is_empty());
    assert_eq!(get("if-none-match", "W/\"0\"".into()).await.unwrap().status(), 200);
}

/// A fake Plex server, the Plex catalogue and Trakt in one. Writes change the state like the real services.
#[derive(Default)]
struct World {
    /// Watched on Trakt: `m5`, `s8:1:2`.
    watched: std::collections::BTreeSet<String>,
    ratings: std::collections::BTreeMap<String, i64>,
    wanted: std::collections::BTreeSet<i64>,
    /// Plex: the number in the library, watched, rating.
    seen: std::collections::BTreeSet<String>,
    stars: std::collections::BTreeMap<String, i64>,
    list: std::collections::BTreeSet<String>,
    writes: Vec<String>,
    refreshes: usize,
    signed: bool,
    broken: bool,
    film: &'static str,
    plays: Vec<Value>,
    sessions: Vec<Value>,
}

type Shared = Arc<std::sync::Mutex<World>>;

/// Catalogue keys and TMDB numbers.
const CATALOG: [(&str, i64, &str); 5] = [("aaa5", 5, "Duna"), ("aaa6", 6, "Matrix"), ("aaa7", 7, "Heat"), ("aaa8", 8, "Alien"), ("aaa9", 9, "Alien")];

async fn world(axum::extract::State(w): axum::extract::State<Shared>, req: axum::extract::Request) -> axum::response::Response {
    use axum::{Json, http::StatusCode, response::IntoResponse};
    let (path, query, method) = (req.uri().path().to_string(), req.uri().query().unwrap_or_default().to_string(), req.method().to_string());
    let headers = req.headers().clone();
    let head = |n: &str| headers.get(n).and_then(|h| h.to_str().ok()).unwrap_or_default().to_string();
    let (bearer, plex) = (head("authorization"), head("x-plex-token"));
    let body: Value = serde_json::from_slice(&req.into_body().collect().await.unwrap().to_bytes()).unwrap_or(Value::Null);
    let arg = |k: &str| query.split('&').find_map(|p| p.strip_prefix(&format!("{k}="))).unwrap_or_default().to_string();
    let mut w = w.lock().unwrap();
    if path.starts_with("/sync/") || path.starts_with("/users/") {
        assert_eq!(bearer, format!("Bearer pristup{}", w.refreshes));
        if w.broken { return StatusCode::BAD_GATEWAY.into_response(); }
    } else if path.starts_with("/actions") || path.contains("watchlist") || (path.starts_with("/library/metadata") && !["105", "200"].iter().any(|k| path.ends_with(k))) || path == "/library/search" {
        assert_eq!(plex, "token-uctu");
    } else if !path.starts_with("/oauth") {
        assert_eq!(plex, "token-servera");
    }
    if method != "GET" && path.starts_with("/sync") { w.writes.push(format!("{path} {body}")); }
    let token = |n: usize| json!({"access_token": format!("pristup{n}"), "refresh_token": format!("obnova{n}"), "expires_in": 604800});
    let media = |l: Vec<Value>| Json(json!({"MediaContainer": {"totalSize": l.len(), "Metadata": l}})).into_response();
    let film = |id: i64| json!({"title": CATALOG.iter().find(|c| c.1 == id).unwrap().2, "ids": {"trakt": 1, "tmdb": id}});
    match path.as_str() {
        "/oauth/device/code" => Json(json!({"device_code": "tajne", "user_code": "AB12CD34", "verification_url": "https://zle.example/x", "expires_in": 600, "interval": 5})).into_response(),
        "/oauth/device/token" => if w.signed { Json(token(0)).into_response() } else { StatusCode::BAD_REQUEST.into_response() },
        "/oauth/token" => {
            if body["refresh_token"] != format!("obnova{}", w.refreshes) { return StatusCode::BAD_REQUEST.into_response(); }
            w.refreshes += 1;
            Json(token(w.refreshes)).into_response()
        }
        "/users/settings" => Json(json!({"user": {"username": "divak"}})).into_response(),
        // Movies one per page, to verify the paging.
        "/sync/watched/movies" => {
            let all: Vec<i64> = w.watched.iter().filter_map(|k| k.strip_prefix('m')?.parse().ok()).collect();
            let page: usize = arg("page").parse().unwrap();
            let l: Vec<Value> = all.get(page - 1).map(|id| json!({"plays": 1, "movie": film(*id)})).into_iter().collect();
            ([("x-pagination-page-count", all.len().to_string())], Json(l)).into_response()
        }
        "/sync/watched/shows" => {
            assert_eq!(arg("extended"), "progress");
            let eps: Vec<Value> = w.watched.iter().filter_map(|k| k.strip_prefix("s8:1:")?.parse::<i64>().ok()).map(|n| json!({"number": n, "plays": 1, "last_watched_at": "2026-01-01T00:00:00.000Z"})).collect();
            Json(if eps.is_empty() { json!([]) } else { json!([{"reset_at": null, "show": {"ids": {"tmdb": 8}}, "seasons": [{"number": 1, "episodes": eps}]}]) }).into_response()
        }
        "/sync/ratings/movies" => Json(w.ratings.iter().map(|(k, r)| json!({"rating": r, "movie": film(k.parse().unwrap())})).collect::<Vec<_>>()).into_response(),
        "/sync/ratings/shows" | "/sync/ratings/episodes" | "/sync/watchlist/shows" => Json(json!([])).into_response(),
        "/sync/watchlist/movies" => Json(w.wanted.iter().map(|id| json!({"movie": film(*id)})).collect::<Vec<_>>()).into_response(),
        "/sync/history" => {
            for m in body["movies"].as_array().unwrap() { let id = m["ids"]["tmdb"].as_i64().unwrap(); w.watched.insert(format!("m{id}")); }
            let mut lost = vec![];
            for s in body["shows"].as_array().unwrap() { for x in s["seasons"].as_array().unwrap() { for e in x["episodes"].as_array().unwrap() {
                // Trakt does not know the third episode.
                if e["number"] == 3 { lost.push(json!({"ids": s["ids"], "seasons": [{"number": x["number"], "episodes": [{"number": 3}]}]})); } else { w.watched.insert(format!("s{}:{}:{}", s["ids"]["tmdb"], x["number"], e["number"])); }
            } } }
            Json(json!({"added": {}, "not_found": {"movies": [], "shows": lost}})).into_response()
        }
        "/sync/ratings" => {
            for m in body["movies"].as_array().unwrap() { w.ratings.insert(m["ids"]["tmdb"].to_string(), m["rating"].as_i64().unwrap()); }
            (StatusCode::CREATED, Json(json!({"not_found": {}}))).into_response()
        }
        "/sync/watchlist" | "/sync/watchlist/remove" => {
            for m in body["movies"].as_array().unwrap() { let id = m["ids"]["tmdb"].as_i64().unwrap(); if path.ends_with("remove") { w.wanted.remove(&id); } else { w.wanted.insert(id); } }
            Json(json!({"not_found": {}})).into_response()
        }
        "/library/sections" => Json(json!({"MediaContainer": {"Directory": [{"key": "1", "type": "movie", "title": "Filmy"}, {"key": "2", "type": "show", "title": "Series"}, {"key": "3", "type": "movie", "title": "Private"}, {"key": "4", "type": "artist", "title": "Hudba"}]}})).into_response(),
        "/library/sections/1/all" | "/library/sections/3/all" => {
            let ids = if path.contains('1') { vec![(w.film.to_string(), 5), ("106".into(), 6)] } else { vec![("107".into(), 7)] };
            media(ids.into_iter().map(|(key, id)| {
                let mut v = json!({"ratingKey": key, "title": film(id)["title"], "guid": format!("plex://movie/aaa{id}"), "Guid": [{"id": format!("tmdb://{id}")}]});
                if w.seen.contains(&key) { v["viewCount"] = json!(1); v["lastViewedAt"] = json!(1700000000); }
                if let Some(r) = w.stars.get(&key) { v["userRating"] = json!(*r as f64); }
                v
            }).collect())
        }
        "/library/sections/2/all" if arg("type") == "2" => media(vec![json!({"ratingKey": "200", "title": "TV series", "guid": "plex://show/bbb8", "Guid": [{"id": "tmdb://8"}]})]),
        "/library/sections/2/all" => media((1..=3).map(|n| {
            let key = format!("20{n}");
            let mut v = json!({"ratingKey": key, "title": "x", "grandparentRatingKey": "200", "parentIndex": 1, "index": n, "guid": "plex://episode/c"});
            if w.seen.contains(&key) { v["viewCount"] = json!(2); }
            v
        }).collect()),
        "/status/sessions" => media(w.sessions.clone()),
        "/library/metadata/105" => media(vec![json!({"ratingKey": "105", "Guid": [{"id": "tmdb://5"}]})]),
        "/library/metadata/200" => media(vec![json!({"ratingKey": "200", "Guid": [{"id": "tmdb://8"}]})]),
        "/status/sessions/history/all" => {
            assert_eq!(arg("sort"), "viewedAt%3Adesc");
            media(w.plays.iter().rev().cloned().collect())
        }
        "/:/scrobble" => { w.writes.push(format!("plex videne {}", arg("key"))); w.seen.insert(arg("key")); StatusCode::OK.into_response() }
        "/:/rate" => { assert_eq!(method, "PUT"); w.writes.push(format!("plex hviezdy {} {}", arg("key"), arg("rating"))); w.stars.insert(arg("key"), arg("rating").parse().unwrap()); StatusCode::OK.into_response() }
        "/library/sections/watchlist/all" => media(w.list.iter().map(|k| json!({"ratingKey": k, "type": "movie", "title": CATALOG.iter().find(|c| c.0 == k).unwrap().2})).collect()),
        "/library/search" => Json(json!({"MediaContainer": {"SearchResults": [{"id": "external", "SearchResult": CATALOG.iter().filter(|c| c.2 == arg("query")).map(|c| json!({"Metadata": {"ratingKey": c.0, "type": "movie", "title": c.2}})).collect::<Vec<_>>()}]}})).into_response(),
        "/actions/addToWatchlist" => { w.list.insert(arg("ratingKey")); w.writes.push(format!("plex chcem {}", arg("ratingKey"))); StatusCode::OK.into_response() }
        "/actions/removeFromWatchlist" => { w.list.remove(&arg("ratingKey")); w.writes.push(format!("plex nechcem {}", arg("ratingKey"))); StatusCode::OK.into_response() }
        p if p.starts_with("/library/metadata/") => {
            let c = CATALOG.iter().find(|c| p.ends_with(c.0)).unwrap();
            media(vec![json!({"ratingKey": c.0, "Guid": [{"id": format!("tmdb://{}", c.1)}]})])
        }
        p => panic!("unknown address {method} {p}"),
    }
}

async fn synced_app(w: &Shared) -> (web::App, String) {
    let url = serve(axum::Router::new().fallback(world).with_state(w.clone())).await;
    let store = Store::memory().await.unwrap();
    let mut a = app(&store, None);
    a.plex = Arc::new(ransackarr::plex::Login::new(&url, &url));
    a.trakt = Arc::new(ransackarr::trakt::Login::new(&url, &url));
    ransackarr::settings::Settings::update(&store, json!({"trakt_id": "klient", "plex_url": url, "plex_token": "token-servera", "sync_skip": ["Private"]})).await.unwrap();
    store.set_json("plex_account", &"token-uctu").await.unwrap();
    (a, url)
}

async fn tap(a: &web::App, path: &str) -> (u16, Value) {
    send(a.clone(), "10.0.0.2", Request::post(path).header("content-type", "application/json").body(Body::from("{}")).unwrap()).await
}

fn set<T: Ord>(l: impl IntoIterator<Item = T>) -> std::collections::BTreeSet<T> {
    l.into_iter().collect()
}

#[tokio::test]
async fn watched_titles() {
    let movie = |n: i64, key: &str, at: i64| json!({"historyKey": format!("/status/sessions/history/{n}"), "type": "movie", "key": format!("/library/metadata/{key}"), "ratingKey": key, "title": "x", "viewedAt": at, "accountID": 77});
    let part = |n: i64, e: i64, at: i64| json!({"historyKey": format!("/status/sessions/history/{n}"), "type": "episode", "ratingKey": "1", "grandparentKey": "/library/metadata/200", "parentIndex": 1, "index": e, "viewedAt": at, "accountID": 78});
    let w: Shared = Arc::new(std::sync::Mutex::new(World { film: "105", plays: vec![
        movie(1, "105", 1000), part(2, 1, 5000), part(3, 1, 6000),
        // Not in our library, deleted from Plex, a song.
        movie(4, "107", 6500), json!({"historyKey": "/status/sessions/history/5", "type": "movie", "viewedAt": 6600}), json!({"historyKey": "/status/sessions/history/6", "type": "track", "ratingKey": "9", "viewedAt": 6700}),
    ], ..Default::default() }));
    let (a, _) = synced_app(&w).await;
    sqlx::query("INSERT INTO movie (id, tmdb_id, title, monitored, path) VALUES (50, 5, 'Five', 1, 'Five'), (51, 6, 'Six', 1, 'Six')").execute(&a.store.db).await.unwrap();
    sqlx::query("INSERT INTO series (id, tmdb_id, title, monitored, path) VALUES (60, 8, 'Eight', 1, 'Eight')").execute(&a.store.db).await.unwrap();
    sqlx::query("INSERT INTO episode (series_id, season, number, monitored) VALUES (60, 1, 1, 1), (60, 1, 2, 1)").execute(&a.store.db).await.unwrap();
    let get = async |p: &str| send(a.clone(), "10.0.0.2", ask("GET", p, Value::Null)).await.1;
    let s = ransackarr::settings::Settings::load(&a.store).await.unwrap();

    // Before the first load nothing is claimed.
    assert_eq!(get("/api/movies/50").await["plays"], Value::Null);
    a.watched_tick(&s).await.unwrap();
    assert_eq!(get("/api/movies/50").await["plays"], json!({"count": 1, "last": 1000}));
    assert_eq!(get("/api/movies/51").await["plays"], json!({"count": 0, "last": null}));
    let show = get("/api/series/60").await;
    assert_eq!((&show["plays"], &show["episodes"][0]["seen"], &show["episodes"][1]["seen"]), (&json!({"count": 2, "last": 6000}), &json!(6000), &Value::Null));

    // Nothing is counted twice, a new play is added. A title added later gets its older plays with the daily full load.
    w.lock().unwrap().plays.push(movie(7, "105", 9000));
    assert_eq!(a.load_watched(&s, false).await.unwrap(), 1);
    assert_eq!(a.load_watched(&s, false).await.unwrap(), 0);
    sqlx::query("INSERT INTO movie (id, tmdb_id, title, monitored, path) VALUES (52, 7, 'Seven', 1, 'Seven')").execute(&a.store.db).await.unwrap();
    assert_eq!(a.load_watched(&s, true).await.unwrap(), 1);
    assert_eq!(get("/api/movies/50").await["plays"], json!({"count": 2, "last": 9000}));
    assert_eq!(get("/api/movies/52").await["plays"], json!({"count": 1, "last": 6500}));

    // Who watched is nowhere in the database.
    let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('play')").fetch_all(&a.store.db).await.unwrap();
    assert_eq!(columns, ["id", "movie_id", "series_id", "season", "episode", "at"]);

    // A deleted title takes its plays along, turning it off deletes everything.
    sqlx::query("DELETE FROM movie WHERE id = 52").execute(&a.store.db).await.unwrap();
    let left = async || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM play").fetch_one(&a.store.db).await.unwrap();
    assert_eq!(left().await, 4);
    assert_eq!(send(a.clone(), "10.0.0.2", ask("PUT", "/api/settings", json!({"watched": false}))).await.0, 200);
    assert_eq!((left().await, get("/api/movies/50").await["plays"].clone()), (0, Value::Null));
    a.watched_tick(&ransackarr::settings::Settings::load(&a.store).await.unwrap()).await.unwrap();
    assert_eq!(left().await, 0);
}

/// Answers of a real Jellyfin 12.4, shortened.
#[tokio::test]
async fn watched_in_jellyfin() {
    use axum::{Json, Router, extract::{Query, State}, http::{HeaderMap, StatusCode}, routing::get as route};
    use ransackarr::settings::Settings;
    use std::collections::HashMap;
    #[derive(Default)]
    struct Jf { plays: HashMap<String, Value>, sessions: Value, down: bool }
    type Shared = Arc<std::sync::Mutex<Jf>>;
    let film = |at: &str, done: bool, ticks: i64| json!({"Id": "aa5", "Type": "Movie", "UserData": {"LastPlayedDate": at, "Played": done, "PlaybackPositionTicks": ticks}});
    let part = |e: i64, at: &str| json!({"Id": format!("ee{e}"), "Type": "Episode", "SeriesId": "bb8", "ParentIndexNumber": 1, "IndexNumber": e, "UserData": {"LastPlayedDate": at, "Played": true, "PlaybackPositionTicks": 0}});
    let never = json!({"Id": "aa6", "Type": "Movie", "UserData": {"Played": false, "PlaybackPositionTicks": 0}});
    let w: Shared = Arc::new(std::sync::Mutex::new(Jf { plays: [
        ("u1".to_string(), json!([film("2026-12-30T12:11:43.9788697Z", true, 0), part(1, "2026-12-20T10:00:00.91461Z"), never])),
        // Only opened, then an unfinished one.
        ("u2".to_string(), json!([{"Id": "aa6", "Type": "Movie", "UserData": {"LastPlayedDate": "2026-12-30T13:00:00Z", "Played": false, "PlaybackPositionTicks": 0}}, film("2026-12-29T12:00:00Z", false, 3_000_000_000)])),
    ].into(), sessions: json!([]), down: false }));
    async fn items(State(w): State<Shared>, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> (StatusCode, Json<Value>) {
        let w = w.lock().unwrap();
        if w.down || h["authorization"] != "MediaBrowser Token=\"kluc\"" {
            return (StatusCode::SERVICE_UNAVAILABLE, Json(Value::Null));
        }
        let titles = json!([{"Id": "aa5", "Type": "Movie", "ProviderIds": {"Imdb": "tt5", "Tmdb": "5"}}, {"Id": "aa6", "Type": "Movie", "ProviderIds": {"Tmdb": "6"}}, {"Id": "bb8", "Type": "Series", "ProviderIds": {"Tmdb": "8"}}]);
        let list = match (q.get("userId"), q.get("ids")) {
            (Some(u), _) => w.plays[u].clone(),
            (_, Some(i)) => titles.as_array().unwrap().iter().filter(|t| t["Id"] == i.as_str()).cloned().collect(),
            _ => titles,
        };
        (StatusCode::OK, Json(json!({"Items": list})))
    }
    let url = serve(Router::new().route("/Items", route(items)).route("/Users", route(|| async { Json(json!([{"Id": "u1", "Name": "Somebody"}, {"Id": "u2"}])) }))
        .route("/Sessions", route(|State(w): State<Shared>| async move { Json(w.lock().unwrap().sessions.clone()) })).with_state(w.clone())).await;
    let store = Store::memory().await.unwrap();
    let a = app(&store, None);
    sqlx::query("INSERT INTO movie (id, tmdb_id, title, monitored, path) VALUES (50, 5, 'Five', 1, '/movies/Five'), (51, 6, 'Six', 1, '/movies/Six')").execute(&store.db).await.unwrap();
    sqlx::query("INSERT INTO series (id, tmdb_id, title, monitored, path) VALUES (60, 8, 'Eight', 1, '/tv/Eight')").execute(&store.db).await.unwrap();
    sqlx::query("INSERT INTO episode (series_id, season, number, monitored, file) VALUES (60, 1, 1, 1, 'a.mkv')").execute(&store.db).await.unwrap();
    let go = async |m: &str, p: &str, b: Value| send(a.clone(), "10.0.0.2", ask(m, p, b)).await.1;
    let plays = async |p: &str| go("GET", p, Value::Null).await["plays"].clone();
    // The history of Plex is there already. Until Jellyfin is read too, nothing is claimed.
    sqlx::query("INSERT INTO play (id, movie_id, at) VALUES ('plex:1:1000', 51, 1000)").execute(&store.db).await.unwrap();
    store.set_json("watched_at", &1).await.unwrap();
    assert_eq!(plays("/api/movies/51").await, json!({"count": 1, "last": 1000}));
    let s = Settings::update(&store, json!({"jellyfin_url": url, "jellyfin_key": "kluc"})).await.unwrap();
    assert_eq!((plays("/api/movies/51").await, go("GET", "/api/cleanup", Value::Null).await), (Value::Null, Value::Null));
    a.watched_tick(&s).await.unwrap();
    let (full, half) = (1_798_632_703, 1_798_545_600);
    assert_eq!(plays("/api/movies/50").await, json!({"count": 2, "last": full}));
    assert_eq!(plays("/api/movies/51").await, json!({"count": 1, "last": 1000}), "only opened");
    assert_eq!(plays("/api/series/60").await["count"], 1);
    assert_eq!(a.load_watched(&s, false).await.unwrap(), 0);
    assert_eq!(a.load_watched(&s, true).await.unwrap(), 0);

    // Continuing moves the unfinished play, finishing replaces it. A repeated play is added.
    let ids = async || sqlx::query_as::<_, (String, i64)>("SELECT id, at FROM play WHERE movie_id = 50 ORDER BY at").fetch_all(&store.db).await.unwrap();
    assert_eq!(ids().await, [("jellyfin:aa5:part".into(), half), (format!("jellyfin:aa5:{full}"), full)]);
    w.lock().unwrap().plays.insert("u2".into(), json!([film("2026-12-30T14:00:00Z", false, 5_000_000_000)]));
    a.load_watched(&s, false).await.unwrap();
    assert_eq!(ids().await, [(format!("jellyfin:aa5:{full}"), full), ("jellyfin:aa5:part".into(), 1_798_639_200)]);
    w.lock().unwrap().plays.insert("u2".into(), json!([film("2026-12-30T15:00:00Z", true, 0)]));
    a.load_watched(&s, false).await.unwrap();
    assert_eq!(ids().await, [(format!("jellyfin:aa5:{full}"), full), ("jellyfin:aa5:1798642800".into(), 1_798_642_800)]);

    // Playing now, with protection.
    w.lock().unwrap().sessions = json!([{"DeviceId": "x"}, {"UserName": "Somebody", "NowPlayingItem": {"Id": "aa5", "Type": "Movie", "ProviderIds": {"Tmdb": "5"}, "RunTimeTicks": 6_000_000_000i64}, "PlayState": {"PositionTicks": 2_000_000_000i64, "IsPaused": true}},
        {"NowPlayingItem": {"Id": "ee1", "Type": "Episode", "SeriesId": "bb8", "ParentIndexNumber": 1, "IndexNumber": 1, "ProviderIds": {"Tmdb": "999"}, "RunTimeTicks": 6_000_000_000i64}, "PlayState": {"PositionTicks": 1_250_000_000, "IsPaused": false}}, {"NowPlayingItem": {"Id": "zz", "Type": "Audio"}}]);
    assert_eq!(without_how(go("GET", "/api/playing", Value::Null).await), json!([{"kind": "movie", "id": 50, "part": null, "title": "Five", "at": 200, "length": 600, "paused": true}, {"kind": "series", "id": 60, "part": [1, 1], "title": "Eight", "at": 125, "length": 600, "paused": false}]));
    assert!(go("DELETE", "/api/library/series/60", json!({"what": "files"})).await["error"].as_str().unwrap().contains("watching"));

    // An outage loses nothing, disconnecting deletes only what came from Jellyfin.
    w.lock().unwrap().down = true;
    assert!(a.load_watched(&s, true).await.is_err());
    assert_eq!(ids().await.len(), 2);
    Settings::update(&store, json!({"plex_url": "http://127.0.0.1:1"})).await.unwrap();
    go("PUT", "/api/settings", json!({"jellyfin_url": "", "jellyfin_key": ""})).await;
    let left: Vec<String> = sqlx::query_scalar("SELECT id FROM play").fetch_all(&store.db).await.unwrap();
    assert_eq!(left, ["plex:1:1000"]);
}

#[tokio::test]
async fn cleanup_suggestions() {
    let store = Store::memory().await.unwrap();
    let a = app(&store, None);
    let go = async |m: &str, p: &str, b: Value| send(a.clone(), "10.0.0.2", ask(m, p, b)).await;
    assert_eq!(go("GET", "/api/cleanup", Value::Null).await, (200, Value::Null));
    let now: i64 = sqlx::query_scalar("SELECT unixepoch()").fetch_one(&store.db).await.unwrap();
    store.set_json("watched_at", &now).await.unwrap();
    let ago = |days: i64| now - days * 86400;
    // 1 old and never watched, 2 old but watched lately, 3 new, 4 old without a file, 5 old with a new version, 6 being downloaded.
    for (id, days, size) in [(1, 400, Some(10)), (2, 400, Some(20)), (3, 5, Some(30)), (4, 400, None), (5, 400, Some(50)), (6, 400, Some(60))] {
        sqlx::query("INSERT INTO movie (id, tmdb_id, title, monitored, path, file, size, added) VALUES (?1, ?1, 'M' || ?1, 1, 'M' || ?1, 'f', ?2, strftime('%Y-%m-%dT%H:%M:%SZ', ?3, 'unixepoch'))")
            .bind(id).bind(size).bind(ago(days)).execute(&store.db).await.unwrap();
    }
    sqlx::query("INSERT INTO series (id, tmdb_id, title, monitored, path, added) VALUES (7, 7, 'S7', 1, 'S7', '2020-01-01T00:00:00Z'), (8, 8, 'S8', 1, 'S8', '2020-01-01T00:00:00Z')").execute(&store.db).await.unwrap();
    sqlx::query("INSERT INTO episode (series_id, season, number, monitored, file, size) VALUES (7, 1, 1, 1, 'a', 40), (7, 1, 2, 1, 'b', 45), (8, 1, 1, 1, 'c', 50), (8, 2, 1, 1, 'd', 60)").execute(&store.db).await.unwrap();
    sqlx::query("INSERT INTO movie_version (movie_id, file, size) VALUES (1, 'g', 5)").execute(&store.db).await.unwrap();
    sqlx::query("INSERT INTO play (id, movie_id, series_id, season, episode, at) VALUES ('a', 2, NULL, NULL, NULL, ?1), ('b', NULL, 7, 1, 1, ?2), ('c', NULL, 8, 2, 1, ?1)").bind(ago(10)).bind(ago(300)).execute(&store.db).await.unwrap();
    sqlx::query("INSERT INTO history (origin, movie_id, event, name, date) VALUES ('app', 5, 'downloadFolderImported', 'x', strftime('%Y-%m-%dT%H:%M:%SZ', ?, 'unixepoch')), ('app', 1, 'fileFound', 'x', strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))").bind(ago(3)).execute(&store.db).await.unwrap();
    sqlx::query("INSERT INTO download (hash, name, movie_id) VALUES ('h', 'n', 6)").execute(&store.db).await.unwrap();

    let names = |c: &Value| c["titles"].as_array().unwrap().iter().map(|t| (t["title"].as_str().unwrap().to_string(), t["season"].as_i64(), t["size"].as_i64().unwrap(), t["kept"].as_bool().unwrap())).collect::<Vec<_>>();
    let (_, c) = go("GET", "/api/cleanup", Value::Null).await;
    // S7 is wholly idle (no separate seasons), S8 has active S2 so only idle S1 is suggested, M1 is an idle movie.
    assert_eq!(names(&c), [("S7".into(), None, 85, false), ("S8".into(), Some(1), 50, false), ("M1".into(), None, 15, false)]);
    assert_eq!((&c["months"], &c["since"], &c["titles"][0]["count"], &c["titles"][2]["last"]), (&json!(6), &json!(ago(300)), &json!(1), &Value::Null));

    assert_eq!(go("PUT", "/api/cleanup/movie/1", Value::Null).await.0, 204);
    assert_eq!(names(&go("GET", "/api/cleanup", Value::Null).await.1)[2], ("M1".into(), None, 15, true));
    assert_eq!(go("DELETE", "/api/cleanup/movie/1", Value::Null).await.0, 204);
    assert_eq!(names(&go("GET", "/api/cleanup", Value::Null).await.1)[2], ("M1".into(), None, 15, false));

    // Keeping and unkeeping an individual season of an active series.
    assert_eq!(go("PUT", "/api/cleanup/series/8/1", Value::Null).await.0, 204);
    assert_eq!(names(&go("GET", "/api/cleanup", Value::Null).await.1)[1], ("S8".into(), Some(1), 50, true));
    assert_eq!(go("DELETE", "/api/cleanup/series/8/1", Value::Null).await.0, 204);
    assert_eq!(names(&go("GET", "/api/cleanup", Value::Null).await.1)[1], ("S8".into(), Some(1), 50, false));

    assert_eq!(go("PUT", "/api/settings", json!({"idle_months": 0})).await.0, 400);
    assert_eq!(go("PUT", "/api/settings", json!({"idle_months": 12})).await.0, 200);
    assert_eq!(names(&go("GET", "/api/cleanup", Value::Null).await.1), [("S8".into(), Some(1), 50, false), ("M1".into(), None, 15, false)]);
}

fn without_how(mut v: Value) -> Value {
    v.as_array_mut().unwrap().iter_mut().for_each(|p| assert!(p.as_object_mut().unwrap().remove("how").is_some()));
    v
}

#[tokio::test]
async fn statistics() {
    let play = |convert: bool| {
        let mut m = json!({"type": "movie", "ratingKey": "105", "sessionKey": "7", "User": {"title": "Somebody"}, "Player": {"state": "playing", "machineIdentifier": "phone"}, "viewOffset": 1000, "duration": 9000,
            "Media": [{"width": 3840, "height": 1600, "videoCodec": "hevc", "audioCodec": "eac3", "audioChannels": 6, "bitrate": 20000}]});
        if convert {
            m["Media"] = json!([{"width": 1280, "height": 534, "videoCodec": "h264", "audioCodec": "aac", "audioChannels": 2, "bitrate": 4000}]);
            m["TranscodeSession"] = json!({"videoDecision": "transcode", "audioDecision": "transcode", "subtitleDecision": "burn", "videoCodec": "h264", "audioCodec": "aac", "transcodeHwEncoding": "vaapi"});
        }
        m
    };
    let w: Shared = Arc::new(std::sync::Mutex::new(World { film: "105", sessions: vec![play(false)], plays: vec![
        json!({"historyKey": "/status/sessions/history/1", "type": "movie", "ratingKey": "105", "viewedAt": 5000}), json!({"historyKey": "/status/sessions/history/2", "type": "episode", "ratingKey": "1", "grandparentKey": "/library/metadata/200", "parentIndex": 1, "index": 1, "viewedAt": 6000})], ..Default::default() }));
    let (a, _) = synced_app(&w).await;
    sqlx::query("INSERT INTO movie (id, tmdb_id, title, monitored, path) VALUES (50, 5, 'Five', 1, 'Five')").execute(&a.store.db).await.unwrap();
    sqlx::query("INSERT INTO series (id, tmdb_id, title, monitored, path) VALUES (60, 8, 'Eight', 1, 'Eight')").execute(&a.store.db).await.unwrap();
    let get = async |p: &str| send(a.clone(), "10.0.0.2", ask("GET", p, Value::Null)).await.1;
    assert_eq!(get("/api/stats").await, Value::Null);
    a.load_watched(&ransackarr::settings::Settings::load(&a.store).await.unwrap(), true).await.unwrap();

    // One session is one record, a conversion that begins later is remembered even when it ends again.
    let mut open = ransackarr::watched::Open::new();
    a.note_streams(&mut open).await.unwrap();
    assert_eq!(get("/api/stats").await["streams"], json!([]), "too short");
    w.lock().unwrap().sessions = vec![play(true)];
    a.note_streams(&mut open).await.unwrap();
    w.lock().unwrap().sessions = vec![play(false)];
    a.note_streams(&mut open).await.unwrap();
    sqlx::query("UPDATE stream SET at = at - 100").execute(&a.store.db).await.unwrap();
    let s = get("/api/stats").await;
    assert_eq!((&s["since"], &s["plays"]), (&json!(5000), &json!([[5000, true, 50], [6000, false, 60]])));
    assert_eq!(s["titles"], json!([[true, 50, "Five"], [false, 60, "Eight"]]));
    let how = &s["streams"][0]["how"];
    assert_eq!((s["streams"].as_array().unwrap().len(), &how["video"], &how["subtitles"], &how["hardware"]), (1, &json!(true), &json!(true), &json!(true)));
    assert_eq!(how["target"], json!({"height": 720, "video": "H.264", "sound": "AAC 2.0", "kbps": 4000}));
    assert_eq!(get("/api/movies/50").await["plays"], json!({"count": 1, "last": 5000, "converted": 1}));

    // The viewer and the device are nowhere, turning it off deletes everything.
    let row: (String, String) = sqlx::query_as("SELECT server, how FROM stream").fetch_one(&a.store.db).await.unwrap();
    assert!(row.0 == "plex" && !row.1.contains("phone") && !row.1.contains("Somebody"));
    send(a.clone(), "10.0.0.2", ask("PUT", "/api/settings", json!({"watched": false}))).await;
    a.note_streams(&mut open).await.unwrap();
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM stream").fetch_one(&a.store.db).await.unwrap(), 0);
}

#[tokio::test]
async fn watched_files_are_protected() {
    let w: Shared = Arc::new(std::sync::Mutex::new(World { film: "105", sessions: vec![
        json!({"type": "movie", "ratingKey": "105", "viewOffset": 300_000, "duration": 1_000_000, "User": {"title": "Somebody"}, "Player": {"state": "paused"}}),
        json!({"type": "episode", "ratingKey": "1", "grandparentRatingKey": "200", "parentIndex": 1, "index": 2, "viewOffset": 10_000, "duration": 40_000, "Player": {"state": "playing"}}),
        json!({"type": "track", "ratingKey": "9"}),
    ], ..Default::default() }));
    let (a, _) = synced_app(&w).await;
    for sql in ["INSERT INTO movie (id, tmdb_id, title, monitored, path, file) VALUES (50, 5, 'Five', 1, '/movies/Five', 'f.mkv')", "INSERT INTO series (id, tmdb_id, title, monitored, path) VALUES (60, 8, 'Eight', 1, '/tv/Eight')",
        "INSERT INTO episode (series_id, season, number, monitored, file) VALUES (60, 1, 1, 1, 'a.mkv'), (60, 1, 2, 1, 'b.mkv'), (60, 2, 1, 1, 'c.mkv')"] {
        sqlx::query(sql).execute(&a.store.db).await.unwrap();
    }
    let go = async |m: &str, p: &str, b: Value| send(a.clone(), "10.0.0.2", ask(m, p, b)).await;
    let (_, now) = go("GET", "/api/playing", Value::Null).await;
    let now = without_how(now);
    assert_eq!(now, json!([{"kind": "movie", "id": 50, "part": null, "title": "Five", "at": 300, "length": 1000, "paused": true}, {"kind": "series", "id": 60, "part": [1, 2], "title": "Eight", "at": 10, "length": 40, "paused": false}]));

    let refused = |r: (u16, Value)| r.1["error"].as_str().is_some_and(|e| e.contains("watching"));
    let files = json!({"what": "files"});
    assert!(refused(go("DELETE", "/api/library/movie/50", json!({"what": "all"})).await));
    assert!(refused(go("DELETE", "/api/library/series/60", files.clone()).await));
    assert!(refused(go("DELETE", "/api/library/series/60", json!({"what": "files", "season": 1, "episode": 2})).await));
    assert!(refused(go("DELETE", "/api/library/movie/50/files", json!({"file": "f.mkv"})).await));
    assert!(refused(go("POST", "/api/library/movie/50/rename", json!({})).await));
    // Another episode and another season are free, so is removing only the title.
    assert!(!refused(go("DELETE", "/api/library/series/60", json!({"what": "files", "season": 1, "episode": 1})).await));
    assert!(!refused(go("DELETE", "/api/library/series/60", json!({"what": "files", "season": 2})).await));
    assert!(!refused(go("DELETE", "/api/library/movie/50", json!({"what": "title"})).await));

    // With Plex unavailable nothing is blocked.
    ransackarr::settings::Settings::update(&a.store, json!({"plex_url": "http://127.0.0.1:1"})).await.unwrap();
    assert_eq!(go("GET", "/api/playing", Value::Null).await, (200, json!([])));
    assert!(!refused(go("DELETE", "/api/library/series/60", files).await));
}

#[tokio::test]
async fn plex_and_trakt() {
    let w: Shared = Arc::new(std::sync::Mutex::new(World {
        film: "105", watched: set(["m6".into(), "s8:1:2".into()]), ratings: [("6".into(), 9)].into(), wanted: set([7, 9]),
        seen: set(["105".into(), "201".into(), "203".into()]), stars: [("105".into(), 8)].into(), list: set(["aaa6".into()]), ..Default::default()
    }));
    let (a, _) = synced_app(&w).await;
    let writes = || std::mem::take(&mut w.lock().unwrap().writes);

    // Signing in with a code. A foreign address from the response is not shown and the accesses are not revealed anywhere.
    assert_eq!(tap(&a, "/api/sync/check").await.0, 502);
    let (_, r) = tap(&a, "/api/sync/login").await;
    assert_eq!(r, json!({"code": "AB12CD34", "url": "https://trakt.tv/activate", "interval": 5}));
    assert_eq!(tap(&a, "/api/sync/check").await.1["state"], "waiting");
    w.lock().unwrap().signed = true;
    assert_eq!(tap(&a, "/api/sync/check").await.1, json!({"state": "done", "name": "divak"}));
    let state = || async { send(a.clone(), "10.0.0.2", Request::get("/api/sync").body(Body::empty()).unwrap()).await.1 };
    let s = state().await;
    assert_eq!((&s["trakt"], &s["watchlist"], &s["libraries"]), (&json!("divak"), &json!(true), &json!(["Filmy", "Series", "Private"])));
    let all = format!("{s}{}", get_settings(&a).await.1);
    assert!(!["pristup", "restore", "token-", "klient"].iter().any(|x| all.contains(x)), "{all}");

    // A trial run writes nothing.
    let r = a.sync(false).await.unwrap();
    let count = |r: &ransackarr::sync::Report| r.lines.iter().map(|l| l.count).collect::<Vec<_>>();
    assert_eq!(count(&r), [3, 2, 1, 1, 1, 2], "{r:?}");
    assert_eq!((r.movies, r.episodes, r.seen), (2, 3, 3));
    assert!(writes().is_empty());
    assert_eq!(state().await["preview"]["dry"], true);

    let r = a.sync(true).await.unwrap();
    assert_eq!(count(&r), [2, 2, 1, 1, 1, 2], "{r:?}");
    assert_eq!(r.notes, ["Trakt does not know: TV series 1x03"]);
    {
        let w = w.lock().unwrap();
        assert_eq!(w.watched, set(["m5".into(), "m6".into(), "s8:1:1".into(), "s8:1:2".into()]));
        assert_eq!(w.seen, set(["105".into(), "106".into(), "201".into(), "202".into(), "203".into()]));
        assert_eq!((w.ratings["5"], w.stars["106"]), (8, 9));
        // Of two movies with the same title the one with the right number is picked.
        assert_eq!((w.wanted.clone(), w.list.clone()), (set([6, 7, 9]), set(["aaa6".into(), "aaa7".into(), "aaa9".into()])));
        assert!(w.writes.iter().any(|x| x.contains(r#""watched_at":"2023-11-14T22:13:20Z""#)) && w.writes.iter().any(|x| x.contains(r#""watched_at":"unknown""#)));
    }
    writes();

    // The second run has nothing to do, not even with the episode Trakt does not know.
    assert_eq!(count(&a.sync(true).await.unwrap()), [0; 0]);
    assert!(writes().is_empty());

    // Deliberate changes by the user are not reverted, the Watchlist entry is removed on the other side too.
    {
        let mut w = w.lock().unwrap();
        w.seen.remove("105");
        w.watched.remove("m6");
        w.ratings.insert("5".into(), 4);
        w.wanted.remove(&7);
        w.list.remove("aaa6");
    }
    a.sync(true).await.unwrap();
    {
        let w = w.lock().unwrap();
        assert!(!w.seen.contains("105") && !w.watched.contains("m6"));
        assert_eq!(w.stars["105"], 4, "the newer change is from Trakt");
        assert_eq!((w.wanted.clone(), w.list.clone()), (set([9]), set(["aaa9".into()])));
    }
    // A movie added again has another number, its watched state is filled in.
    w.lock().unwrap().film = "155";
    a.sync(true).await.unwrap();
    assert!(w.lock().unwrap().seen.contains("155"));
    // A title that was removed can be added again.
    w.lock().unwrap().wanted.insert(7);
    a.sync(true).await.unwrap();
    assert!(w.lock().unwrap().list.contains("aaa7"));

    // The access is renewed before it expires and the new refresh key is stored.
    let expire = || async { sqlx::query("UPDATE setting SET value = json_set(value, '$.expires', 5) WHERE key = 'trakt'").execute(&a.store.db).await.unwrap(); };
    for n in 1..=2 {
        expire().await;
        a.sync(true).await.unwrap();
        assert_eq!(w.lock().unwrap().refreshes, n);
    }
    // A Trakt outage changes or disconnects nothing.
    writes();
    w.lock().unwrap().broken = true;
    assert!(a.sync(true).await.is_err());
    assert!(writes().is_empty());
    assert_eq!(state().await["last"]["problem"], "Trakt returned status 502");
    w.lock().unwrap().broken = false;
    // An invalid key means a new sign-in.
    expire().await;
    w.lock().unwrap().refreshes = 9;
    assert_eq!(a.sync(true).await.unwrap_err().to_string(), "Trakt revoked the access, sign in again");
    assert_eq!(state().await["lost"], true);
    assert_eq!(tap(&a, "/api/sync/off").await.0, 200);
    assert_eq!(state().await["trakt"], Value::Null);
}

#[tokio::test]
async fn the_watchlist_is_not_wiped_at_once() {
    let w: Shared = Arc::new(std::sync::Mutex::new(World { film: "105", signed: true, wanted: set([5, 6, 7, 8]), list: set(["aaa5".into(), "aaa6".into(), "aaa7".into(), "aaa8".into()]), ..Default::default() }));
    let (a, _) = synced_app(&w).await;
    tap(&a, "/api/sync/login").await;
    tap(&a, "/api/sync/check").await;
    a.sync(true).await.unwrap();
    w.lock().unwrap().wanted.clear();
    let r = a.sync(true).await.unwrap();
    assert!(r.notes[0].starts_with("Many titles disappeared from the Watchlist at once (4)"), "{r:?}");
    assert_eq!(w.lock().unwrap().list.len(), 4);
}

#[tokio::test]
async fn import_from_the_plex_watchlist() {
    let w: Shared = Arc::new(std::sync::Mutex::new(World { list: set(["aaa5".into()]), ..Default::default() }));
    let (mut a, _) = synced_app(&w).await;
    a.tmdb = app(&a.store, Some(fake_tmdb().await)).tmdb;
    let go = |path: String, body: Value| send(a.clone(), "10.0.0.2", Request::post(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap());
    let (status, l) = go("/api/lists".into(), json!({"name": "Moje", "kind": "movie", "source": "plex", "quality": "1080p", "dub": true, "limit": 20, "enabled": true})).await;
    assert_eq!(status, 200, "{l}");
    assert_eq!(go(format!("/api/lists/{}", l["id"]), json!({})).await, (200, json!({"added": 1})));
    // After Plex is disconnected the access to the account is deleted.
    let off = Request::put("/api/settings").header("content-type", "application/json").body(Body::from(json!({"plex_url": "", "plex_token": ""}).to_string())).unwrap();
    assert!(send(a.clone(), "10.0.0.2", off).await.0 < 300);
    assert_eq!(a.store.json::<String>("plex_account").await.unwrap(), None);
}

#[tokio::test]
async fn sync_without_a_connection() {
    use ransackarr::settings::Settings;
    let w: Shared = Arc::new(std::sync::Mutex::new(World { film: "105", signed: true, ..Default::default() }));
    let (a, _) = synced_app(&w).await;
    let put = |body: Value| send(a.clone(), "10.0.0.2", Request::put("/api/settings").header("content-type", "application/json").body(Body::from(body.to_string())).unwrap());
    let events = || async { sqlx::query_scalar::<_, i64>("SELECT count(*) FROM event WHERE area = 'Trakt'").fetch_one(&a.store.db).await.unwrap() };
    let trakt = || async { a.health().await.unwrap().into_iter().find(|i| i.key == "trakt").map(|i| json!(i)["state"].clone()) };

    // Without Trakt it can be neither turned on nor started.
    let (status, r) = put(json!({"sync_on": true})).await;
    assert_eq!((status, r["error"].as_str()), (400, Some("Trakt is not connected")));
    assert_eq!(tap(&a, "/api/sync/now").await.0, 502);
    // Turned on by an older version: it turns itself off, without an error and with the old result forgotten.
    Settings::update(&a.store, json!({"sync_on": true})).await.unwrap();
    a.store.set_json("sync_report", &json!({"at": 1, "dry": false, "movies": 0, "episodes": 0, "seen": 0, "lines": [], "notes": [], "problem": "Trakt is not connected"})).await.unwrap();
    a.sync_tick(&Settings::load(&a.store).await.unwrap()).await.unwrap();
    assert!(!Settings::load(&a.store).await.unwrap().sync_on);
    assert_eq!(a.store.json::<Value>("sync_report").await.unwrap(), None);
    assert_eq!((events().await, trakt().await), (0, None));

    // With both accounts it can be turned on.
    tap(&a, "/api/sync/login").await;
    tap(&a, "/api/sync/check").await;
    assert_eq!(put(json!({"sync_on": true})).await.0, 200);
    assert_eq!(trakt().await, Some(json!("ok")));
    // A revoked access: the switch stays, nothing runs and Status warns.
    sqlx::query("UPDATE setting SET value = json_set(value, '$.lost', json('true')) WHERE key = 'trakt'").execute(&a.store.db).await.unwrap();
    a.sync_tick(&Settings::load(&a.store).await.unwrap()).await.unwrap();
    assert!(Settings::load(&a.store).await.unwrap().sync_on);
    assert_eq!((events().await, trakt().await), (0, Some(json!("warn"))));
    // Disconnecting Plex turns it off at the next check.
    put(json!({"plex_url": "", "plex_token": ""})).await;
    a.sync_tick(&Settings::load(&a.store).await.unwrap()).await.unwrap();
    assert!(!Settings::load(&a.store).await.unwrap().sync_on);
}

#[tokio::test]
async fn jellyfin() {
    use axum::{Json, Router, http::{HeaderMap, StatusCode}, routing::{get as route, post as route_post}};
    use ransackarr::{settings::Settings, tmdb::Kind};
    use std::sync::atomic::{AtomicU32, Ordering};
    let count = Arc::new(AtomicU32::new(0));
    let hits = count.clone();
    let asked = Arc::new(AtomicU32::new(0));
    let ok = |h: &HeaderMap| h["authorization"] == "MediaBrowser Token=\"tajny-kluc\"";
    let url = serve(Router::new()
        .route("/jf/Library/VirtualFolders", route(move |h: HeaderMap| async move { if ok(&h) { (StatusCode::OK, r#"[{"Name":"Filmy"},{"Name":"Serialy"}]"#) } else { (StatusCode::UNAUTHORIZED, "") } }))
        .route("/jf/Library/Refresh", route_post(move |h: HeaderMap| async move { assert!(ok(&h)); hits.fetch_add(1, Ordering::Relaxed); StatusCode::NO_CONTENT }))
        .route("/jf/Users/AuthenticateByName", route_post(|h: HeaderMap, Json(b): Json<Value>| async move {
            assert!(h["authorization"].to_str().unwrap().contains("DeviceId="));
            if b["Pw"] == "dobre" { (StatusCode::OK, Json(json!({"AccessToken": "tajny-kluc", "User": {"Policy": {"IsAdministrator": b["Username"] == "ja"}}}))) } else { (StatusCode::UNAUTHORIZED, Json(Value::Null)) }
        }))
        .route("/jf/QuickConnect/Initiate", route_post(|| async { Json(json!({"Code": "123456", "Secret": "abc"})) }))
        .route("/jf/QuickConnect/Connect", route(move || async move { Json(json!({"Authenticated": asked.fetch_add(1, Ordering::Relaxed) > 0})) }))
        .route("/jf/Users/AuthenticateWithQuickConnect", route_post(|Json(b): Json<Value>| async move { assert_eq!(b["Secret"], "abc"); Json(json!({"AccessToken": "tajny-kluc", "User": {"Policy": {"IsAdministrator": true}}})) }))
        .route("/stary/Library/Refresh", route_post(|| async { (StatusCode::MOVED_PERMANENTLY, [("location", "/jf/Library/Refresh")]) }))
        .route("/start/Library/VirtualFolders", route(|| async { StatusCode::SERVICE_UNAVAILABLE }))).await;
    let store = Store::memory().await.unwrap();
    seed(&store).await;
    let dir = fixture();
    let a = app_in(&store, None, &dir);
    let put = |body: Value| send(a.clone(), "10.0.0.2", Request::put("/api/settings").header("content-type", "application/json").body(Body::from(body.to_string())).unwrap());
    let state = async || a.health().await.unwrap().into_iter().find(|i| i.key == "jellyfin").map(|i| i.text);

    // When not set up it does nothing and is not on the Status page.
    a.jellyfin_refresh(&Settings::load(&store).await.unwrap()).await.unwrap();
    assert_eq!(state().await, None);
    assert_eq!(tap(&a, "/api/test/jellyfin").await.1["error"], "Jellyfin is not set up");
    assert_eq!(put(json!({"jellyfin_url": "jellyfin:8096"})).await.0, 400);

    let (_, s) = put(json!({"jellyfin_url": format!("{url}/jf/"), "jellyfin_key": "tajny-kluc"})).await;
    assert!(s["jellyfin_key"] == true && !s.to_string().contains("tajny-kluc"));
    assert_eq!(tap(&a, "/api/test/jellyfin").await.1["text"], "The connection works, libraries: 2");
    assert_eq!(state().await.unwrap(), "Connected, libraries: 2");

    // A name and a password or a code: only the access is stored, the password stays nowhere. An account without administrator rights is refused.
    let sign = |what: &str, body: Value| send(a.clone(), "10.0.0.2", ask("POST", &format!("/api/jellyfin/{what}"), body));
    let jf = format!("{url}/jf/");
    put(json!({"jellyfin_url": "", "jellyfin_key": ""})).await;
    assert_eq!(sign("login", json!({"url": jf, "name": "ja", "password": "zle"})).await.1["error"], "Jellyfin refused the sign-in");
    assert_eq!(sign("login", json!({"url": jf, "name": "host", "password": "dobre"})).await.1["error"], "Sign in with an account that is an administrator in Jellyfin");
    assert_eq!(sign("check", json!({})).await.0, 502);
    assert_eq!(get_settings(&a).await.1["jellyfin_key"], false);
    assert_eq!(sign("login", json!({"url": jf, "name": "ja", "password": "dobre"})).await, (200, json!({"done": true})));
    assert_eq!(get_settings(&a).await.1["jellyfin_key"], true);
    let raw: String = sqlx::query_scalar("SELECT value FROM setting WHERE key = 'settings'").fetch_one(&store.db).await.unwrap();
    assert!(raw.contains("tajny-kluc") && !raw.contains("dobre"));
    put(json!({"jellyfin_url": "", "jellyfin_key": ""})).await;
    assert_eq!(sign("code", json!({"url": jf})).await, (200, json!({"code": "123456"})));
    assert_eq!(sign("check", json!({})).await.1, json!({"done": false}));
    assert_eq!(sign("check", json!({})).await.1, json!({"done": true}));
    assert_eq!(tap(&a, "/api/test/jellyfin").await.0, 200);

    // Deleting a file through the app refreshes it.
    std::fs::create_dir_all(dir.join("movies/P")).unwrap();
    std::fs::write(dir.join("movies/P/a.mkv"), "x").unwrap();
    a.scan(Some(Kind::Movie), true, false).await.unwrap();
    let del = Request::delete("/api/library/movie/1").header("content-type", "application/json").body(Body::from(r#"{"what":"files"}"#)).unwrap();
    assert_eq!(send(a.clone(), "10.0.0.2", del).await, (200, json!({"files": 1})));
    assert_eq!(count.load(Ordering::Relaxed), 1);
    let (_, bin) = send(a.clone(), "10.0.0.2", Request::get("/api/trash").body(Body::empty()).unwrap()).await;
    assert_eq!(tap(&a, &format!("/api/trash/movie/{}", bin[0]["id"].as_str().unwrap())).await.0, 204);
    assert_eq!(count.load(Ordering::Relaxed), 2);

    // A redirect must not look like a success, the key does not go to another address.
    put(json!({"jellyfin_url": format!("{url}/stary"), "jellyfin_key": "tajny-kluc"})).await;
    let e = a.jellyfin_refresh(&Settings::load(&store).await.unwrap()).await.unwrap_err();
    assert_eq!(e.to_string(), "Jellyfin redirects elsewhere, enter its final address");
    assert_eq!(put(json!({"jellyfin_url": format!("{url}/start")})).await.1["jellyfin_key"], false);
    put(json!({"jellyfin_key": "x"})).await;
    assert_eq!(state().await.unwrap(), "Jellyfin is still starting");
    put(json!({"jellyfin_url": format!("{url}/jf"), "jellyfin_key": "zly"})).await;
    assert_eq!(state().await.unwrap(), "Jellyfin refused the API key");
    std::fs::remove_dir_all(dir).unwrap();
}

/// uTorrent has no image to try it on, so this imitates its web interface.
#[tokio::test]
async fn utorrent() {
    use axum::{Json, Router, extract::Query, http::HeaderMap, routing::get as route};
    use ransackarr::{prowlarr::Torrent, qbit::info_hash, settings::Settings, torrent::Client};
    use std::{collections::HashMap, sync::Mutex};
    let torrent = b"d4:infod4:name1:xee".to_vec();
    let hash = info_hash(&Torrent::File(torrent.clone())).unwrap().to_uppercase();
    // A torrent row: hash, state, name, size, per mille, downloaded, uploaded, ratio, ..., label at 11, finished at 24, folder at 26.
    let state: Arc<Mutex<Option<String>>> = Default::default();
    let (live, id) = (state.clone(), hash.clone());
    let gui = move |h: HeaderMap, Query(q): Query<HashMap<String, String>>, body: axum::body::Bytes| {
        let (live, id) = (live.clone(), id.clone());
        async move {
            assert!(h["authorization"].to_str().unwrap().starts_with("Basic ") && h["cookie"] == "GUID=g1");
            assert_eq!(q["token"], "t".repeat(64));
            let mut one = live.lock().unwrap();
            match q.get("action").map(String::as_str) {
                Some("add-file") => { assert!(String::from_utf8_lossy(&body).contains("name=\"torrent_file\"")); *one = Some(String::new()); }
                Some("setprops") => { assert_eq!((&q["hash"], &q["s"]), (&id, &"label".to_string())); *one = Some(q["v"].clone()); }
                Some("removedatatorrent") => { assert_eq!(q["hash"], id); *one = None; }
                Some("getfiles") => return Json(json!({"build": 47196, "files": [id, [["x\\film.mkv", 1000, 1000, 2], ["x\\nie.txt", 10, 0, 0]]]})),
                _ => {}
            }
            let row = |label: &String| json!([id, 201, "x", 1000, 1000, 1000, 500, 500, 0, 0, -1, label, 0, 0, 0, 0, 65536, 1, 0, "", "", "Seeding", "", 1, 1, "", "C:\\Stiahnute\\x", 0, ""]);
            Json(json!({"build": 47196, "torrents": one.iter().map(row).collect::<Vec<_>>()}))
        }
    };
    let url = serve(Router::new()
        .route("/gui/token.html", route(|| async { ([("set-cookie", "GUID=g1; path=/")], format!("<html><div id='token' style='display:none;'>{}</div></html>", "t".repeat(64))) }))
        .route("/gui/", route(gui.clone()).post(gui))).await;
    let s = Settings { torrent_client: "utorrent".into(), qbit_url: format!("{url}/gui/"), qbit_user: "admin".into(), qbit_password: "h".into(), ..Default::default() };
    let c = Client::connect(&s).await.unwrap();
    assert_eq!(c.version().await.unwrap(), "47196");
    c.add(Torrent::File(torrent.clone()), &hash, "ransackarr").await.unwrap();
    assert!(c.add(Torrent::File(torrent), &hash, "ina").await.is_err(), "a foreign or the same torrent is not taken over");
    let list = c.list("ransackarr").await.unwrap();
    assert_eq!((list.len(), list[0].progress, list[0].state.as_str(), list[0].ratio, list[0].save_path.as_str()), (1, 1.0, "uploading", 0.5, "C:\\Stiahnute\\x"));
    let files = c.files(&hash).await.unwrap();
    assert_eq!((files[0].name.as_str(), files[0].progress, files[1].priority), ("x/film.mkv", 1.0, 0));
    c.move_category("ransackarr", "druha", &[hash.to_lowercase()].into()).await.unwrap();
    assert_eq!((c.list("ransackarr").await.unwrap().len(), c.list("druha").await.unwrap().len()), (0, 1));
    c.delete(&hash).await.unwrap();
    assert!(!c.exists(&hash).await.unwrap());
}

/// For a Plex that lets the Ransackarr address in without signing in, the address is enough.
#[tokio::test]
async fn plex_by_address_only() {
    use axum::{Json, Router, http::{HeaderMap, StatusCode}, routing::get as route};
    let url = serve(Router::new().route("/library/sections", route(|h: HeaderMap| async move {
        assert!(!h.contains_key("x-plex-token"));
        (StatusCode::OK, Json(json!({"MediaContainer": {"Directory": [{"key": "1", "type": "movie", "Location": [{"path": "/movies"}]}]}})))
    }))).await;
    let store = Store::memory().await.unwrap();
    let a = app(&store, None);
    assert_eq!(send(a.clone(), "10.0.0.2", ask("PUT", "/api/settings", json!({"plex_url": url}))).await.0, 200);
    assert_eq!(tap(&a, "/api/test/plex").await, (200, json!({"text": "The connection works, libraries: 1"})));
}

/// A new installation: no network without a password, the account is created when first opened and the password is asked at home too.
#[tokio::test]
async fn password_by_default() {
    let store = Store::memory().await.unwrap();
    seed(&store).await;
    let mut a = app(&store, None);
    a.access = Arc::new(Access::new("", "172.19.0.9", "ransackarr.example").unwrap());
    let go = async |from: &str, cookie: &str, method: &str, path: &str, body: Value| {
        let mut req = Request::builder().method(method).uri(path).header("content-type", "application/json").header("cookie", cookie);
        // At home directly over HTTP, from outside through the proxy and HTTPS.
        let peer = if from == "8.8.8.8" { req = req.header("host", "ransackarr.example").header("x-forwarded-for", from).header("x-forwarded-proto", "https"); "172.19.0.9" } else { req = req.header("host", "192.168.1.5:7979"); from };
        let mut req = req.body(Body::from(body.to_string())).unwrap();
        req.extensions_mut().insert(axum::extract::ConnectInfo(format!("{peer}:1000").parse::<SocketAddr>().unwrap()));
        let res = web::router(a.clone()).oneshot(req).await.unwrap();
        let cookie = res.headers().get("set-cookie").map(|c| c.to_str().unwrap().to_string()).unwrap_or_default();
        let status = res.status().as_u16();
        (status, serde_json::from_slice::<Value>(&res.into_body().collect().await.unwrap().to_bytes()).unwrap_or_default(), cookie)
    };
    let (home, tv, out, none) = ("192.168.1.20", "192.168.1.30", "8.8.8.8", json!({}));
    let secret = json!({"name": "ja", "password": "dlhe-heslo-1"});

    // Without an account nothing works except creating one, from outside not even that.
    assert_eq!(go(home, "", "GET", "/", none.clone()).await.0, 200);
    assert_eq!(go(home, "", "GET", "/api/movies", none.clone()).await.0, 401);
    assert_eq!(go(home, "", "PUT", "/api/account/networks", json!({"list": ["192.168.1.0/24"]})).await.0, 401);
    assert_eq!(go(home, "", "GET", "/api/login", none.clone()).await.1, json!({"setup": true, "password": false, "passkey": false}));
    assert_eq!(go(out, "", "POST", "/api/login/setup", secret.clone()).await.0, 403);
    assert_eq!(go("8.8.4.4", "", "GET", "/", none.clone()).await.0, 403);
    // A private address is not enough, the code from the server log is needed.
    assert_eq!(go(home, "", "POST", "/api/login/setup", secret.clone()).await.0, 403);
    assert_eq!(go(home, "", "POST", "/api/login/setup", json!({"name": "ja", "password": "dlhe-heslo-1", "code": "ABCDEFGH1"})).await.0, 403);
    let code = a.door.setup_code().unwrap();
    let (status, _, set) = go(home, "", "POST", "/api/login/setup", json!({"name": "ja", "password": "dlhe-heslo-1", "code": code.to_lowercase()})).await;
    assert_eq!(status, 200);
    assert!(set.starts_with("ransackarr-home=") && set.contains("HttpOnly") && !set.contains("Secure"), "{set}");
    let cookie = set.split(';').next().unwrap().to_string();
    assert_eq!(go(home, &cookie, "GET", "/api/movies", none.clone()).await.0, 200);
    // A second account is not created and other devices at home have to sign in.
    assert_eq!(go(tv, "", "POST", "/api/login/setup", json!({"name": "iny", "password": "ine-dlhe-heslo", "code": code})).await.0, 409);
    assert_eq!(go(tv, "", "GET", "/api/movies", none.clone()).await.0, 401);
    assert_eq!(go(tv, "", "GET", "/api/login", none.clone()).await.1["setup"], false);

    // Important changes want the current password.
    for (m, p, b) in [("PUT", "/api/account", json!({"name": "zly", "password": "ine-dlhe-heslo"})), ("PUT", "/api/account/networks", json!({"list": ["192.168.1.0/24"]})), ("POST", "/api/account/passkey/start", json!({"old": "zle"})), ("PUT", "/api/account/access", json!({"outside": true})), ("DELETE", "/api/account/passkey/1", none.clone())] {
        assert_eq!(go(home, &cookie, m, p, b).await.0, 403, "{p}");
    }
    assert_eq!(go(home, &cookie, "DELETE", "/api/account", json!({"old": "dlhe-heslo-1"})).await.0, 400, "the account is needed when no network is free of the password");

    // The calendar on the phone: the key in the address, only at home.
    let key = go(home, &cookie, "GET", "/api/calendar", none.clone()).await.1["key"].as_str().unwrap().to_string();
    assert_eq!(go(tv, "", "GET", "/calendar.ics", none.clone()).await.0, 401);
    assert_eq!(go(tv, "", "GET", "/calendar.ics?key=zly", none.clone()).await.0, 401);
    assert_eq!(go(tv, "", "GET", &format!("/calendar.ics?kind=movie&key={key}"), none.clone()).await.0, 200);
    assert_eq!(go(tv, "", "GET", &format!("/api/movies?key={key}"), none.clone()).await.0, 401);

    // A session created over HTTP is not valid from outside, even when it pretends to be secure.
    assert_eq!(go(home, &cookie, "PUT", "/api/account/access", json!({"outside": true, "old": "dlhe-heslo-1"})).await.0, 200);
    let token = cookie.split_once('=').unwrap().1;
    for name in ["ransackarr-home", "__Host-ransackarr"] { assert_eq!(go(out, &format!("{name}={token}"), "GET", "/api/movies", none.clone()).await.0, 401); }
    assert_eq!(go(out, "", "GET", &format!("/calendar.ics?key={key}"), none.clone()).await.0, 401);
    // Turning outside access off does not sign out those at home.
    let away = go(out, "", "POST", "/api/login", secret.clone()).await.2;
    assert!(away.starts_with("__Host-ransackarr="));
    assert_eq!(go(home, &cookie, "PUT", "/api/account/access", json!({"outside": false})).await.0, 200);
    assert_eq!(go(home, &cookie, "PUT", "/api/account/access", json!({"outside": true, "old": "dlhe-heslo-1"})).await.0, 200);
    assert_eq!(go(out, away.split(';').next().unwrap(), "GET", "/api/movies", none.clone()).await.0, 401);
    assert_eq!(go(home, &cookie, "GET", "/api/movies", none.clone()).await.0, 200);

    // A network without a password: only a private one, valid right away and only for itself.
    let nets = async |list: Value| go(home, &cookie, "PUT", "/api/account/networks", json!({"list": list, "old": "dlhe-heslo-1"})).await.0;
    assert_eq!(nets(json!(["0.0.0.0/0"])).await, 400);
    assert_eq!(nets(json!(["192.168.1.30/24", "192.168.1.0/24"])).await, 200);
    let me = go(tv, "", "GET", "/api/account", none.clone()).await.1;
    assert_eq!((&me["free"], &me["networks"], &me["fixed"]), (&json!(true), &json!(["192.168.1.0/24"]), &json!([])));
    assert_eq!(go("10.0.0.9", "", "GET", "/api/movies", none.clone()).await.0, 401);
    assert_eq!(go(out, "", "GET", "/api/movies", none.clone()).await.0, 401);
    assert_eq!(nets(json!([])).await, 200);
    assert_eq!(go(tv, "", "GET", "/api/movies", none.clone()).await.0, 401);

    // Changing the password signs the others out, whoever did it gets a new session.
    let (status, _, set) = go(home, &cookie, "PUT", "/api/account", json!({"name": "ja", "password": "nove-heslo-22", "old": "dlhe-heslo-1"})).await;
    assert_eq!(status, 200);
    assert_eq!(go(home, &cookie, "GET", "/api/movies", none.clone()).await.0, 401);
    assert_eq!(go(home, set.split(';').next().unwrap(), "GET", "/api/movies", none.clone()).await.0, 200);
    assert_eq!(go(tv, "", "GET", &format!("/calendar.ics?key={key}"), none.clone()).await.0, 401);

    // A forgotten password: removing the account on the server takes the page back to the beginning.
    store.reset_login().await.unwrap();
    assert_eq!(go(tv, "", "GET", "/api/login", none.clone()).await.1["setup"], true);
    // When networks without a password are allowed, only they may create the account.
    a.store.set_json("networks", &["192.168.1.0/24"]).await.unwrap();
    assert_eq!(go("10.0.0.9", "", "POST", "/api/login/setup", secret).await.0, 403);
}

#[tokio::test]
async fn introduction() {
    let store = Store::memory().await.unwrap();
    let base = fake_tmdb().await.base().to_string();
    let mut a = app(&store, None);
    a.tmdb = Arc::new(ransackarr::tmdb::Link::new(&base, None));
    let me = "10.0.0.2";
    let page = |lang: &str| { let mut r = Request::get("/").body(Body::empty()).unwrap(); r.headers_mut().insert("accept-language", lang.parse().unwrap()); r };
    send(a.clone(), me, page("en")).await;
    let settings = || Request::get("/api/settings").body(Body::empty()).unwrap();
    assert_eq!(send(a.clone(), me, settings()).await.1["welcomed"], false);
    assert_eq!(send(a.clone(), me, Request::get("/api/search?q=duna").body(Body::empty()).unwrap()).await.0, 503);
    // A bad token is refused and not stored, a good one works right away and is never shown.
    for bad in ["bad", "", "0123456789abcdef0123456789abcdef", "a b"] {
        assert_eq!(send(a.clone(), me, ask("PUT", "/api/settings", json!({"tmdb_token": bad}))).await.0, 400, "{bad}");
    }
    assert_eq!(send(a.clone(), me, settings()).await.1["tmdb_token"], false);
    let (status, s) = send(a.clone(), me, ask("PUT", "/api/settings", json!({"tmdb_token": " good "}))).await;
    assert_eq!((status, &s["tmdb_token"]), (200, &json!(true)));
    assert_eq!(send(a.clone(), me, Request::get("/api/search?q=duna").body(Body::empty()).unwrap()).await.0, 200);
    assert_eq!(send(a.clone(), me, ask("POST", "/api/test/tmdb", json!({}))).await.0, 200);
    assert_eq!(send(a.clone(), me, ask("PUT", "/api/settings", json!({"welcomed": true}))).await.1["welcomed"], true);
    // Whoever used the app before does not see it.
    sqlx::query("UPDATE setting SET value = json_remove(value, '$.welcomed') WHERE key = 'settings'").execute(&store.db).await.unwrap();
    assert_eq!(send(a, me, settings()).await.1["welcomed"], true);
}

#[tokio::test]
async fn audio_language_settings() {
    let store = Store::memory().await.unwrap();
    let go = |body: Value| call(&store, "10.0.0.2", None, ask("PUT", "/api/settings", body));
    assert_eq!(go(json!({"min_seeders": 1})).await.1["audio"], json!(["en"]));
    assert_eq!(go(json!({"audio": ["de", "", "en", "de"]})).await.1["audio"], json!(["de", "en"]));
    for bad in [json!([]), json!([""]), json!(["xx"])] {
        assert_eq!(go(json!({"audio": bad})).await.0, 400);
    }
}

/// An installation from before the public version keeps the Slovak interface and the Slovak and Czech audio.
#[tokio::test]
async fn older_installation_keeps_its_languages() {
    let dir = fixture();
    let path = dir.join("old.db");
    let store = Store::open_file(&path).await.unwrap();
    sqlx::query("INSERT OR REPLACE INTO setting (key, value) VALUES ('settings', '{\"min_seeders\": 3}')").execute(&store.db).await.unwrap();
    sqlx::query("DROP TABLE play; DROP TABLE kept; DROP TABLE kept_season; DROP TABLE stream; PRAGMA user_version = 19").execute(&store.db).await.unwrap();
    store.db.close().await;
    let store = Store::open_file(&path).await.unwrap();
    let s = ransackarr::settings::Settings::load(&store).await.unwrap();
    assert_eq!((s.lang(), s.audio.clone(), s.min_seeders, s.welcomed), ("sk", vec!["sk".to_string(), "cs".into()], 3, true));
}

#[tokio::test]
async fn auto_stop_seeding() {
    use axum::{Json, Router, routing::{get as route, post as route_post}};
    use std::sync::Mutex;
    let store = Store::memory().await.unwrap();
    let deleted: Arc<Mutex<Vec<String>>> = Default::default();
    let log = deleted.clone();
    let live: Arc<Mutex<Value>> = Arc::new(Mutex::new(json!([
        {"hash": "h1", "name": "Film.One", "progress": 1.0, "state": "uploading", "size": 1000, "ratio": 1.25, "uploaded": 1250, "seeding_time": 3600, "save_path": "/downloads"},
        {"hash": "h2", "name": "Film.Two", "progress": 1.0, "state": "uploading", "size": 1000, "ratio": 0.9, "uploaded": 900, "seeding_time": 3600, "save_path": "/downloads"},
        {"hash": "h3", "name": "Film.Three", "progress": 1.0, "state": "uploading", "size": 1000, "ratio": 1.5, "uploaded": 1500, "seeding_time": 3600, "save_path": "/downloads"},
    ])));
    let list = live.clone();
    let qbit = serve(Router::new()
        .route("/api/v2/auth/login", route_post(|| async { ([("set-cookie", "SID=abc; HttpOnly")], "Ok.") }))
        .route("/api/v2/torrents/info", route(move || { let l = list.clone(); async move { Json(l.lock().unwrap().clone()) } }))
        .route("/api/v2/torrents/delete", route_post(move |b: String| async move { log.lock().unwrap().push(b); "" }))).await;
    let a = app(&store, None);
    let go = async |m: &str, p: &str, b: Value| send(a.clone(), "10.0.0.2", ask(m, p, b)).await;
    assert_eq!(go("PUT", "/api/settings", json!({"seed_ratio": -1})).await.0, 400);
    assert_eq!(go("PUT", "/api/settings", json!({"qbit_url": qbit, "qbit_auth": "password", "seed_ratio": 1.2, "seed_hours": 48})).await.0, 200);
    sqlx::query("INSERT INTO movie (id, tmdb_id, title, monitored, path) VALUES (1, 1, 'One', 1, '/movies/One')").execute(&store.db).await.unwrap();
    sqlx::query("INSERT INTO tracker (id, definition, name, url, settings, source, options) VALUES (9, 't', 'Priv', 'https://t.invalid', '{}', '', '{\"seed_hours\": 72}')").execute(&store.db).await.unwrap();
    sqlx::query("INSERT INTO seeding (hash, name, movie_id, tracker) VALUES ('h1', 'Film.One', 1, NULL), ('h2', 'Film.Two', 1, NULL), ('h3', 'Film.Three', 1, 9)").execute(&store.db).await.unwrap();

    // Queue reflects global ratio for h1/h2 and tracker-only hours (72h) for h3.
    let (_, q) = go("GET", "/api/queue", Value::Null).await;
    assert_eq!(q["seed_auto_stop"], false);
    let by = |h: &str| q["seeding"].as_array().unwrap().iter().find(|x| x["hash"] == h).unwrap().clone();
    assert_eq!((&by("h1")["goal_ratio"], &by("h1")["goal_hours"]), (&json!(1.2), &json!(48.0)));
    assert_eq!((&by("h3")["goal_ratio"], &by("h3")["goal_hours"]), (&Value::Null, &json!(72.0)));

    // With auto-stop off, import_done leaves h1 alone.
    a.import_done().await.unwrap();
    assert!(deleted.lock().unwrap().is_empty());

    // Manual "stop finished" removes only h1 (h2 is at 0.9 < 1.2; h3 needs 72h on its tracker).
    assert_eq!(go("DELETE", "/api/seeding", Value::Null).await, (200, json!({"removed": 1})));
    assert_eq!(deleted.lock().unwrap().len(), 1);
    assert!(deleted.lock().unwrap()[0].contains("h1"));
    assert_eq!(store.seeding().await.unwrap().len(), 2);

    // Turn auto-stop on and push h2 past 1.2 -> import_done removes h2 automatically, h3 stays.
    assert_eq!(go("PUT", "/api/settings", json!({"seed_auto_stop": true})).await.0, 200);
    live.lock().unwrap()[1]["ratio"] = json!(1.2);
    a.import_done().await.unwrap();
    assert_eq!(deleted.lock().unwrap().len(), 2);
    assert!(deleted.lock().unwrap()[1].contains("h2"));
    let left = store.seeding().await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].hash, "h3");
}

#[tokio::test]
async fn multi_season_pack_search_and_queue() {
    use axum::{Json, Router, routing::get as route};
    let store = Store::memory().await.unwrap();
    let prowlarr = serve(Router::new().route("/api/v1/search", route(|| async {
        Json(json!([
            {"protocol": "torrent", "guid": "g1", "title": "Dark.S01-S02.1080p.WEB-DL.H264-GRP", "indexer": "Test", "size": 12_000_000_000i64, "seeders": 25, "leechers": 2, "downloadUrl": "http://127.0.0.1/t.torrent"},
            {"protocol": "torrent", "guid": "g2", "title": "Dark.S03.1080p.WEB-DL.H264-GRP", "indexer": "Test", "size": 6_000_000_000i64, "seeders": 25, "leechers": 2, "downloadUrl": "http://127.0.0.1/t2.torrent"},
        ]))
    }))).await;
    let a = app(&store, None);
    let go = async |m: &str, p: &str, b: Value| send(a.clone(), "10.0.0.2", ask(m, p, b)).await;
    assert_eq!(go("PUT", "/api/settings", json!({"prowlarr_url": prowlarr, "prowlarr_api_key": "k"})).await.0, 200);
    sqlx::query("INSERT INTO series (id, tmdb_id, title, monitored, path, want_quality, want_dub) VALUES (1, 10, 'Dark', 1, '/tv/Dark', '1080p', 0)").execute(&store.db).await.unwrap();
    sqlx::query("INSERT INTO episode (series_id, season, number, air_date, monitored) VALUES (1, 1, 1, '2017-12-01', 1), (1, 1, 2, '2017-12-01', 1), (1, 2, 1, '2019-06-21', 1), (1, 2, 2, '2019-06-21', 1)").execute(&store.db).await.unwrap();

    // Whole-series search accepts S01-S02 pack and rejects S03 (not in library).
    let (status, list) = go("POST", "/api/releases", json!({"kind": "series", "id": 1})).await;
    assert_eq!(status, 200);
    let arr = list.as_array().unwrap();
    assert_eq!(arr[0]["title"], "Dark.S01-S02.1080p.WEB-DL.H264-GRP");
    assert_eq!(arr[0]["accepted"], true);
    assert_eq!(arr[1]["accepted"], false);

    // A multi-season download (season = NULL) marks both seasons as queued.
    sqlx::query("INSERT INTO download (hash, name, series_id, season) VALUES ('pack1', 'Dark.S01-S02', 1, NULL)").execute(&store.db).await.unwrap();
    let (_, show) = go("GET", "/api/series/1", Value::Null).await;
    assert!(show["episodes"].as_array().unwrap().iter().all(|e| e["queued"] == true));
}
