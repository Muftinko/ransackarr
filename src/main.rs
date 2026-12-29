use anyhow::{Context, Result, bail};
use ransackarr::{
    auth,
    files::Dirs,
    legacy,
    plex,
    store::Store,
    settings::Settings,
    tmdb::{Link, Tmdb},
    trakt,
    tracker::catalog::{PACKAGE, Pool},
    tvmaze,
    web,
};
use std::{env, net::SocketAddr, sync::Arc};

const TMDB: &str = "https://api.themoviedb.org/3";

const HELP: &str = "Usage:
  ransackarr                     starts the server
  ransackarr check               prints what a disk scan and a refresh would change, writes nothing
  ransackarr reset-login         removes a forgotten account, its passkeys and all sessions

Environment variables:
  RANSACKARR_DB              database (data/ransackarr.db)
  RANSACKARR_TMDB_TOKEN_FILE file with the TMDB token (data/tmdb.token), when it is not entered in Settings
  RANSACKARR_TRACKERS_URL    where the tracker list is downloaded from
  RANSACKARR_DOWNLOADS       where the folder the torrent client calls /downloads is
  RANSACKARR_MOVIES, RANSACKARR_TV  where the library folders are (/movies, /tv)
  RANSACKARR_LISTEN          address and port (127.0.0.1:7979)
  RANSACKARR_LOCAL_NETWORKS  networks without a password, none by default (can also be added in Settings)
  RANSACKARR_TRUSTED_PROXIES addresses of a trusted proxy
  RANSACKARR_HOSTS           allowed domains, for example ransackarr.lan";

fn var(name: &str, default: &str) -> String {
    env::var(name).unwrap_or_else(|_| default.into())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if !matches!(args[..], [] | ["check"] | ["reset-login"]) {
        bail!("{HELP}");
    }
    let db = std::path::PathBuf::from(var("RANSACKARR_DB", "data/ransackarr.db"));
    legacy::data(&db);
    let store = Store::open(&db).await?;
    if args == ["reset-login"] {
        store.reset_login().await?;
        println!("The account is removed. Open Ransackarr from your home network and create a new one.");
        return Ok(());
    }
    // The token entered in the interface wins over the file.
    let mut token = Settings::load(&store).await?.tmdb_token;
    if token.is_empty() {
        token = std::fs::read_to_string(var("RANSACKARR_TMDB_TOKEN_FILE", "data/tmdb.token")).unwrap_or_default().trim().into();
    }
    if token.is_empty() {
        eprintln!("The TMDB token is missing, titles cannot be added.");
    }
    let tmdb = if token.is_empty() { None } else { Some(Tmdb::new(&token, TMDB)?) };
    let access = auth::Access::new(
        &var("RANSACKARR_LOCAL_NETWORKS", ""),
        &var("RANSACKARR_TRUSTED_PROXIES", ""),
        &var("RANSACKARR_HOSTS", ""),
    )?;
    let dirs = Dirs {
        downloads: var("RANSACKARR_DOWNLOADS", "/downloads").into(),
        movies: var("RANSACKARR_MOVIES", "/movies").into(),
        tv: var("RANSACKARR_TV", "/tv").into(),
    };
    let app = web::App { plex: Arc::new(plex::Login::new("https://plex.tv", "https://discover.provider.plex.tv")), trakt: Arc::new(trakt::Login::new("https://auth.trakt.tv", "https://api.trakt.tv")), dirs: Arc::new(dirs), store, access: Arc::new(access), tmdb: Arc::new(Link::new(TMDB, tmdb)), tvmaze: Some(tvmaze::Tvmaze::new("https://api.tvmaze.com")?), trackers: Arc::new(Pool::new(&db, &var("RANSACKARR_TRACKERS_URL", PACKAGE))?), bad: Default::default(), door: Default::default(), quick: Default::default(), cache: Default::default() };
    match args[..] {
        ["check"] => {
            println!("{}", serde_json::to_string_pretty(&app.scan(None, false, true).await?)?);
            for line in app.refresh(false).await? {
                println!("{line}");
            }
        }
        _ => {
            let addr: SocketAddr = var("RANSACKARR_LISTEN", "127.0.0.1:7979").parse().context("RANSACKARR_LISTEN")?;
            let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("port {addr}"))?;
            println!("Ransackarr is running on http://{}", listener.local_addr()?);
            app.rename_old().await;
            tokio::spawn(app.clone().automation());
            let app = web::router(app);
            axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
                .with_graceful_shutdown(async {
                    // Docker sends SIGTERM and process number 1 ignores it without a handler.
                    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
                    tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
                })
                .await?;
        }
    }
    Ok(())
}
