//! Signing in: an account with a password, passkeys and signed-in devices.
//!
//! The password is asked everywhere except in networks the user allowed. The account changes only from the home network and outside
//! a network without a password the current password is needed too, so a stolen session is not enough.

use crate::{auth, events::Level, store::Store, web::{Api, App, error, failed}};
use anyhow::{Context, Result, bail, ensure};
use argon2::{Algorithm, Argon2, Params, Version};
use aws_lc_rs::{constant_time::verify_slices_are_equal, digest, rand, signature};
use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{AppendHeaders, IntoResponse, Response},
    routing::{delete, get, post, put},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, net::IpAddr, sync::Mutex, time::{Duration, Instant}};
use tokio::sync::Semaphore;

const COOKIE: &str = "__Host-ransackarr";
/// At home over HTTP. A browser does not accept a cookie with the Secure flag there, so this session is not valid from outside.
const COOKIE_HOME: &str = "ransackarr-home";
/// An unused session ends after 30 days, every one after half a year at the latest.
const IDLE: i64 = 30 * 86400;
const LONGEST: i64 = 180 * 86400;
const WINDOW: Duration = Duration::from_secs(15 * 60);
const TRIES: u32 = 5;
/// Wrong passwords from all addresses together. A passkey works even after they are used up.
const TRIES_ALL: u32 = 50;
const CHALLENGE: Duration = Duration::from_secs(5 * 60);

/// Who sent the request. The guard adds it before every request.
#[derive(Debug, Clone)]
pub struct Who {
    /// From a network without a password.
    pub free: bool,
    /// From the home network, with or without a password.
    pub local: bool,
    /// The connection to the proxy is over HTTPS.
    pub secure: bool,
    pub session: Option<i64>,
    pub ip: IpAddr,
    pub host: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub name: String,
    salt: String,
    hash: String,
    /// A random account number for passkeys.
    user: String,
    pub outside: bool,
    /// Whether a password is enough from outside.
    pub password: bool,
}

#[derive(Default)]
struct Memory {
    /// Issued challenges and whether they are for adding a passkey (otherwise for signing in).
    challenges: HashMap<String, (Instant, bool)>,
    tries: HashMap<IpAddr, (u32, Instant)>,
}

pub struct Door {
    memory: Mutex<Memory>,
    /// The code for creating the account. It is printed to the log, so only the owner of the server can create one.
    code: Mutex<Option<String>>,
    /// Argon2 is expensive on purpose, only one runs at a time.
    hashing: Semaphore,
}

impl Default for Door {
    fn default() -> Self {
        Self { memory: Mutex::default(), code: Mutex::default(), hashing: Semaphore::new(1) }
    }
}

/// One household connected over IPv6 has a whole /64 network.
fn group(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(a) => (u128::from(a) >> 64 << 64).to_be_bytes().into(),
        v4 => v4,
    }
}

impl Door {
    fn memory(&self) -> std::sync::MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts the attempt before it is verified, so that parallel ones do not get past the limit.
    fn attempt(&self, ip: IpAddr, local: bool) -> bool {
        let mut m = self.memory();
        m.tries.retain(|_, t| t.1.elapsed() < WINDOW);
        let all: u32 = m.tries.values().map(|t| t.0).sum();
        let one = m.tries.entry(group(ip)).or_insert((0, Instant::now()));
        // Guessing from the internet must not lock out somebody at home.
        if one.0 >= TRIES || (!local && all >= TRIES_ALL) {
            return false;
        }
        *one = (one.0 + 1, Instant::now());
        true
    }

    /// Issues the code for creating the account and prints it the first time. Valid until the account is created or the server restarts.
    pub fn setup_code(&self) -> Result<String> {
        let mut code = self.code.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = &*code {
            return Ok(c.clone());
        }
        // Without characters that are easy to mix up. 32 divides 256 without a remainder, all of them are equally likely.
        const SIGNS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let c: String = random::<8>()?.iter().map(|b| char::from(SIGNS[usize::from(b % 32)])).collect();
        println!("Setup code: {c}");
        *code = Some(c.clone());
        Ok(c)
    }

    fn forgive(&self, ip: IpAddr) {
        self.memory().tries.remove(&group(ip));
    }

    fn challenge(&self, register: bool) -> Result<String> {
        let c = B64.encode(random::<32>()?);
        let mut m = self.memory();
        m.challenges.retain(|_, v| v.0.elapsed() < CHALLENGE);
        // Somebody outside could keep asking for challenges forever.
        while m.challenges.len() >= 1000 {
            let Some(old) = m.challenges.iter().min_by_key(|(_, v)| v.0).map(|(k, _)| k.clone()) else { break };
            m.challenges.remove(&old);
        }
        m.challenges.insert(c.clone(), (Instant::now(), register));
        Ok(c)
    }

    /// A challenge is valid once.
    fn redeem(&self, challenge: &str, register: bool) -> bool {
        self.memory().challenges.remove(challenge).is_some_and(|v| v.1 == register && v.0.elapsed() < CHALLENGE)
    }
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0; N];
    rand::fill(&mut b).map_err(|_| anyhow::anyhow!("random numbers are not available"))?;
    Ok(b)
}

fn sha256(b: &[u8]) -> Vec<u8> {
    digest::digest(&digest::SHA256, b).as_ref().to_vec()
}

/// Parameters recommended by OWASP for Argon2id.
fn stretch(password: &str, salt: &[u8]) -> Result<[u8; 32]> {
    let mut out = [0; 32];
    let params = Params::new(19 * 1024, 2, 1, Some(32)).map_err(|e| anyhow::anyhow!("argon2: {e}"))?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params).hash_password_into(password.as_bytes(), salt, &mut out).map_err(|e| anyhow::anyhow!("argon2: {e}"))?;
    Ok(out)
}

/// The data a passkey signs.
struct AuthData<'a> {
    count: u32,
    /// The number of a newly created passkey, only when adding one.
    credential: Option<&'a [u8]>,
}

fn auth_data<'a>(b: &'a [u8], host: &str) -> Result<AuthData<'a>> {
    ensure!(b.len() >= 37 && b[..32] == sha256(host.as_bytes()), "The passkey belongs to another address");
    // Both the presence and the verification of the user (Face ID, a fingerprint or a PIN).
    ensure!(b[32] & 0b101 == 0b101, "The device did not verify that it is you");
    let credential = if b[32] & 0x40 == 0 { None } else {
        let len = b.get(53..55).map(|l| u16::from_be_bytes([l[0], l[1]]) as usize);
        len.and_then(|l| b.get(55..55 + l))
    };
    Ok(AuthData { count: u32::from_be_bytes([b[33], b[34], b[35], b[36]]), credential })
}

fn verify(key: &[u8], alg: i64, message: &[u8], signature: &[u8]) -> bool {
    let algorithm: &dyn signature::VerificationAlgorithm = match alg {
        -7 => &signature::ECDSA_P256_SHA256_ASN1,
        -8 => &signature::ED25519,
        -257 => &signature::RSA_PKCS1_2048_8192_SHA256,
        _ => return false,
    };
    signature::UnparsedPublicKey::new(algorithm, key).verify(message, signature).is_ok()
}

fn device(headers: &HeaderMap) -> String {
    let ua = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let find = |list: &[(&'static str, &'static str)]| list.iter().find(|(k, _)| ua.contains(k)).map(|(_, v)| *v);
    let system = find(&[("iPhone", "iPhone"), ("iPad", "iPad"), ("Android", "Android"), ("Windows", "Windows"), ("Macintosh", "Mac"), ("Linux", "Linux")]);
    let browser = find(&[("Edg/", "Edge"), ("OPR/", "Opera"), ("Firefox/", "Firefox"), ("FxiOS", "Firefox"), ("CriOS", "Chrome"), ("Chrome/", "Chrome"), ("Safari/", "Safari")]);
    [system, browser].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

#[derive(Serialize, sqlx::FromRow)]
struct Passkey {
    id: i64,
    host: String,
    name: String,
    created: i64,
    used: Option<i64>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Session {
    id: i64,
    name: String,
    ip: String,
    seen: i64,
    #[sqlx(default)]
    current: bool,
}

impl App {
    pub async fn account(&self) -> Result<Option<Account>> {
        self.store.json("account").await
    }

    /// Networks without a password added by the user.
    pub async fn networks(&self) -> Result<Vec<IpNet>> {
        let list: Vec<String> = self.store.json("networks").await?.unwrap_or_default();
        Ok(list.iter().filter_map(|n| auth::homely(n).ok()).collect())
    }

    /// A calendar on the phone cannot sign in, so it has its own key in the address.
    pub async fn calendar_ok(&self, uri: &Uri) -> bool {
        let key = uri.query().unwrap_or_default().split('&').find_map(|p| p.strip_prefix("key=")).unwrap_or_default();
        uri.path() == "/calendar.ics" && !key.is_empty()
            && self.store.json::<String>("calendar_key").await.is_ok_and(|k| k.is_some_and(|k| verify_slices_are_equal(k.as_bytes(), key.as_bytes()).is_ok()))
    }

    /// The session from the cookie, if it is still valid.
    pub async fn session(&self, headers: &HeaderMap, local: bool) -> Result<Option<i64>> {
        let tokens = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';'))
            .filter_map(|c| c.trim().split_once('=')).filter(|(k, t)| [COOKIE, COOKIE_HOME].contains(k) && t.len() == 43).map(|(_, t)| t).take(4);
        for token in tokens {
            let id: Option<i64> = sqlx::query_scalar("SELECT id FROM session WHERE hash = ? AND (plain = 0 OR ?) AND seen > unixepoch() - ? AND created > unixepoch() - ?")
                .bind(B64.encode(sha256(token.as_bytes()))).bind(local).bind(IDLE).bind(LONGEST).fetch_optional(&self.store.db).await?;
            if let Some(id) = id {
                sqlx::query("UPDATE session SET seen = unixepoch() WHERE id = ? AND seen < unixepoch() - 300").bind(id).execute(&self.store.db).await?;
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// Creates a session and returns a response with the cookie. The database holds only a hash.
    async fn enter(&self, who: &Who, headers: &HeaderMap, how: &str) -> Result<Response> {
        let (token, name) = (B64.encode(random::<32>()?), device(headers));
        sqlx::query("DELETE FROM session WHERE seen <= unixepoch() - ? OR created <= unixepoch() - ?").bind(IDLE).bind(LONGEST).execute(&self.store.db).await?;
        sqlx::query("INSERT INTO session (hash, name, ip, plain, home) VALUES (?, ?, ?, ?, ?)").bind(B64.encode(sha256(token.as_bytes()))).bind(&name).bind(who.ip.to_string()).bind(!who.secure).bind(who.local).execute(&self.store.db).await?;
        self.door.forgive(who.ip);
        self.store.say(Level::Info, "Sign-in", format!("Device {} signed in from {} ({how})", if name.is_empty() { "unknown" } else { &name }, who.ip)).await;
        let cookie = if who.secure { format!("{COOKIE}={token}; Path=/; Max-Age={LONGEST}; Secure; HttpOnly; SameSite=Lax") } else { format!("{COOKIE_HOME}={token}; Path=/; Max-Age={LONGEST}; HttpOnly; SameSite=Lax") };
        Ok(([(header::SET_COOKIE, cookie)], Json(json!({}))).into_response())
    }

    async fn password_ok(&self, account: &Account, name: &str, password: String) -> Result<bool> {
        let _one = self.door.hashing.acquire().await?;
        let (salt, want) = (B64.decode(&account.salt)?, B64.decode(&account.hash)?);
        let got = tokio::task::spawn_blocking(move || stretch(&password, &salt)).await??;
        // The name is compared only after the password, so that the response time does not reveal whether it matches.
        Ok(verify_slices_are_equal(&got, &want).is_ok() & (account.name.to_lowercase() == name.trim().to_lowercase()))
    }

    async fn passkeys(&self) -> Result<Vec<Passkey>> {
        Ok(sqlx::query_as("SELECT id, host, name, created, used FROM passkey ORDER BY created").fetch_all(&self.store.db).await?)
    }

    /// Checks what the browser signed and returns the bytes.
    fn client_data(&self, raw: &str, kind: &str, host: &str, register: bool) -> Result<Vec<u8>> {
        let bytes = B64.decode(raw).context("Invalid answer from the browser")?;
        let v: Value = serde_json::from_slice(&bytes).context("Invalid answer from the browser")?;
        ensure!(v["type"] == kind && v["crossOrigin"] != true, "Invalid answer from the browser");
        ensure!(v["origin"] == format!("https://{host}"), "The passkey belongs to another address");
        ensure!(self.door.redeem(v["challenge"].as_str().unwrap_or_default(), register), "The sign-in has expired, try again");
        Ok(bytes)
    }
}

impl Store {
    /// Removes the account, passkeys, sessions and the calendar address. Networks without a password stay.
    pub async fn reset_login(&self) -> Result<()> {
        sqlx::raw_sql("DELETE FROM setting WHERE key IN ('account', 'calendar_key'); DELETE FROM session; DELETE FROM passkey;").execute(&self.db).await?;
        Ok(())
    }
}

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/login", get(ways).post(sign_in))
        .route("/api/login/start", post(key_start))
        .route("/api/login/finish", post(key_finish))
        .route("/api/login/setup", post(setup))
        .route("/api/logout", post(sign_out))
        .route("/api/account", get(show).put(save).delete(drop_account))
        .route("/api/account/access", put(access))
        .route("/api/account/networks", put(save_networks))
        .route("/api/calendar", get(calendar))
        .route("/api/account/passkey/start", post(add_start))
        .route("/api/account/passkey", post(add_finish))
        .route("/api/account/passkey/{id}", delete(drop_passkey))
        .route("/api/account/session/{id}", delete(drop_session))
}

/// Paths needed to show the sign-in page. They contain no data from the library.
pub fn open(path: &str) -> bool {
    ["/", "/app.js", "/style.css", "/icon.png", "/touch.png", "/manifest.webmanifest", "/api/login", "/api/login/start", "/api/login/finish", "/api/login/setup"].contains(&path)
}

fn refuse(text: &str) -> Response {
    error(StatusCode::FORBIDDEN, text)
}

macro_rules! local {
    ($who:expr) => {
        if !$who.local {
            return Ok(refuse("The account can only be changed from the home network"));
        }
    };
}

async fn ways(State(app): State<App>, Extension(who): Extension<Who>) -> Api {
    let a = app.account().await?;
    let keys = app.passkeys().await?;
    let setup = a.is_none() && who.local;
    if setup && !who.free {
        app.door.setup_code()?;
    }
    Ok(Json(json!({"setup": setup, "password": a.is_some_and(|a| a.password || who.local), "passkey": keys.iter().any(|k| k.host == who.host)})).into_response())
}

#[derive(Deserialize)]
struct SignIn {
    name: String,
    password: String,
    /// Only when creating the account.
    #[serde(default)]
    code: String,
}

async fn sign_in(State(app): State<App>, Extension(who): Extension<Who>, headers: HeaderMap, Json(f): Json<SignIn>) -> Api {
    let Some(a) = app.account().await?.filter(|a| a.password || who.local) else { return Ok(refuse("The password does not work from outside, use a passkey")) };
    if f.password.len() > 1000 {
        return Ok(refuse("Wrong name or password"));
    }
    if !app.door.attempt(who.ip, who.local) {
        app.store.say(Level::Warn, "Sign-in", format!("Too many failed attempts, the last one from {}", who.ip)).await;
        return Ok(error(StatusCode::TOO_MANY_REQUESTS, "Too many attempts, try again in 15 minutes"));
    }
    if !app.password_ok(&a, &f.name, f.password).await? {
        app.store.say(Level::Warn, "Sign-in", format!("Wrong name or password from {}", who.ip)).await;
        return Ok(refuse("Wrong name or password"));
    }
    Ok(app.enter(&who, &headers, "with a password").await?)
}

async fn key_start(State(app): State<App>, Extension(who): Extension<Who>) -> Api {
    Ok(Json(json!({"challenge": app.door.challenge(false)?, "rpId": who.host, "userVerification": "required", "timeout": 120_000})).into_response())
}

#[derive(Deserialize)]
struct Assertion {
    id: String,
    client: String,
    auth: String,
    signature: String,
}

async fn key_finish(State(app): State<App>, Extension(who): Extension<Who>, headers: HeaderMap, Json(f): Json<Assertion>) -> Api {
    let result = async {
        let client = app.client_data(&f.client, "webauthn.get", &who.host, false)?;
        let row: Option<(i64, Vec<u8>, i64, i64)> = sqlx::query_as("SELECT id, key, alg, count FROM passkey WHERE credential = ? AND host = ?").bind(&f.id).bind(&who.host).fetch_optional(&app.store.db).await?;
        let Some((id, key, alg, count)) = row else { bail!("This passkey does not belong to the account") };
        let auth = B64.decode(&f.auth).context("Invalid answer from the browser")?;
        let data = auth_data(&auth, &who.host)?;
        ensure!(verify(&key, alg, &[&auth[..], &sha256(&client)].concat(), &B64.decode(&f.signature).context("Invalid answer from the browser")?), "The passkey signature does not match");
        // A counter that went back reveals a copied key. Synchronised passkeys always send zero.
        ensure!((data.count == 0 && count == 0) || i64::from(data.count) > count, "The passkey signature does not match");
        sqlx::query("UPDATE passkey SET count = ?, used = unixepoch() WHERE id = ?").bind(i64::from(data.count)).bind(id).execute(&app.store.db).await?;
        app.enter(&who, &headers, "with a passkey").await
    };
    Ok(result.await.unwrap_or_else(|e| {
        // Details of an internal error are not shown to somebody who is not signed in.
        if e.is::<sqlx::Error>() { eprintln!("sign-in: {e:#}"); error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error") } else { refuse(&e.to_string()) }
    }))
}

async fn sign_out(State(app): State<App>, Extension(who): Extension<Who>) -> Api {
    if let Some(id) = who.session {
        sqlx::query("DELETE FROM session WHERE id = ?").bind(id).execute(&app.store.db).await.map_err(anyhow::Error::from)?;
    }
    let gone = [format!("{COOKIE}=; Path=/; Max-Age=0; Secure; HttpOnly; SameSite=Lax"), format!("{COOKIE_HOME}=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax")];
    Ok((AppendHeaders(gone.map(|c| (header::SET_COOKIE, c))), Json(json!({}))).into_response())
}

async fn show(State(app): State<App>, Extension(who): Extension<Who>) -> Api {
    let a = app.account().await?;
    let mut sessions: Vec<Session> = sqlx::query_as("SELECT id, name, ip, seen FROM session WHERE seen > unixepoch() - ? AND created > unixepoch() - ? ORDER BY seen DESC").bind(IDLE).bind(LONGEST).fetch_all(&app.store.db).await.map_err(anyhow::Error::from)?;
    for s in &mut sessions {
        s.current = Some(s.id) == who.session;
    }
    Ok(Json(json!({
        "local": who.local, "free": who.free, "ip": who.ip, "networks": app.networks().await?.iter().map(ToString::to_string).collect::<Vec<_>>(), "fixed": app.access.free.iter().map(ToString::to_string).collect::<Vec<_>>(), "host": who.host, "domains": app.access.hosts,
        "name": a.as_ref().map(|a| &a.name), "outside": a.as_ref().is_some_and(|a| a.outside), "password": a.as_ref().is_none_or(|a| a.password),
        "passkeys": app.passkeys().await?, "sessions": sessions,
    })).into_response())
}

#[derive(Deserialize)]
struct Change {
    name: String,
    password: String,
    #[serde(default)]
    old: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Confirm {
    old: String,
}

/// Outside a network without a password an important change has to be confirmed with the current password. Returns a refusal if it does not match.
async fn confirm(app: &App, who: &Who, old: String) -> Result<Option<Response>> {
    let Some(a) = app.account().await?.filter(|_| !who.free) else { return Ok(None) };
    if old.is_empty() {
        return Ok(Some(refuse("Enter your current password too")));
    }
    if !app.door.attempt(who.ip, who.local) {
        return Ok(Some(error(StatusCode::TOO_MANY_REQUESTS, "Too many attempts, try again in 15 minutes")));
    }
    if old.len() > 1000 || !app.password_ok(&a, &a.name, old).await? {
        return Ok(Some(refuse("The current password is wrong")));
    }
    app.door.forgive(who.ip);
    Ok(None)
}

/// Creates the account or changes the name and password. Signed-in devices and calendars are signed out.
async fn store_account(app: &App, name: &str, password: String, first: bool) -> Result<()> {
    let name = name.trim().to_string();
    ensure!((1..=64).contains(&name.chars().count()), "The account needs a name");
    ensure!(password.chars().count() >= 10 && password.len() <= 1000, "The password must have at least 10 characters");
    ensure!(!password.to_lowercase().contains(&name.to_lowercase()) || name.chars().count() < 4, "The password must not contain the name");
    let salt = random::<16>()?;
    // While this is being computed, nobody else creates an account.
    let _one = app.door.hashing.acquire().await?;
    let old = app.account().await?;
    ensure!(!first || old.is_none(), "The account already exists, sign in");
    let hash = tokio::task::spawn_blocking(move || stretch(&password, &salt)).await??;
    let user = match &old { Some(o) => o.user.clone(), None => B64.encode(random::<16>()?) };
    let a = Account { name, salt: B64.encode(salt), hash: B64.encode(hash), user, outside: old.as_ref().is_some_and(|o| o.outside), password: old.is_none_or(|o| o.password) };
    app.store.set_json("account", &a).await?;
    sqlx::raw_sql("DELETE FROM session; DELETE FROM setting WHERE key = 'calendar_key';").execute(&app.store.db).await?;
    Ok(())
}

/// First start: the account is created by whoever can see the server log, and they are signed in right away. A private address
/// is not enough, Docker can show a visitor from the internet as its own gateway.
async fn setup(State(app): State<App>, Extension(who): Extension<Who>, headers: HeaderMap, Json(f): Json<SignIn>) -> Api {
    local!(who);
    if app.account().await?.is_some() {
        return Ok(error(StatusCode::CONFLICT, "The account already exists, sign in"));
    }
    if !who.free {
        if !app.door.attempt(who.ip, who.local) {
            return Ok(error(StatusCode::TOO_MANY_REQUESTS, "Too many attempts, try again in 15 minutes"));
        }
        if verify_slices_are_equal(app.door.setup_code()?.as_bytes(), f.code.trim().to_uppercase().as_bytes()).is_err() {
            return Ok(refuse("The code does not match. You will find it in the container log"));
        }
        app.door.forgive(who.ip);
    }
    if let Err(e) = store_account(&app, &f.name, f.password, true).await {
        return Ok(failed(e));
    }
    app.door.code.lock().unwrap_or_else(|e| e.into_inner()).take();
    Ok(app.enter(&who, &headers, "with a password").await?)
}

async fn save(State(app): State<App>, Extension(who): Extension<Who>, headers: HeaderMap, Json(f): Json<Change>) -> Api {
    local!(who);
    if let Some(no) = confirm(&app, &who, f.old).await? {
        return Ok(no);
    }
    if let Err(e) = store_account(&app, &f.name, f.password, false).await {
        return Ok(failed(e));
    }
    // Whoever made the change stays signed in.
    if who.free { Ok(Json(json!({})).into_response()) } else { Ok(app.enter(&who, &headers, "with a password").await?) }
}

async fn drop_account(State(app): State<App>, Extension(who): Extension<Who>, Json(f): Json<Confirm>) -> Api {
    local!(who);
    if app.access.free.is_empty() && app.networks().await?.is_empty() {
        return Ok(error(StatusCode::BAD_REQUEST, "Without a passwordless network the account is needed, otherwise nobody could sign in"));
    }
    if let Some(no) = confirm(&app, &who, f.old).await? {
        return Ok(no);
    }
    app.store.reset_login().await?;
    Ok(Json(json!({})).into_response())
}

#[derive(Deserialize)]
struct Networks {
    list: Vec<String>,
    #[serde(default)]
    old: String,
}

async fn save_networks(State(app): State<App>, Extension(who): Extension<Who>, Json(f): Json<Networks>) -> Api {
    local!(who);
    let mut list = vec![];
    for n in f.list.iter().map(|n| n.trim()).filter(|n| !n.is_empty()).take(50) {
        match auth::homely(n) {
            Ok(n) if !list.contains(&n.to_string()) => list.push(n.to_string()),
            Ok(_) => {}
            Err(e) => return Ok(error(StatusCode::BAD_REQUEST, e.to_string())),
        }
    }
    if list.is_empty() && app.access.free.is_empty() && app.account().await?.is_none() {
        return Ok(error(StatusCode::BAD_REQUEST, "Create an account first"));
    }
    if let Some(no) = confirm(&app, &who, f.old).await? {
        return Ok(no);
    }
    app.store.set_json("networks", &list).await?;
    app.store.say(Level::Info, "Sign-in", if list.is_empty() { "Networks without a password were removed".into() } else { format!("Networks without a password: {}", list.join(", ")) }).await;
    Ok(Json(json!({})).into_response())
}

/// The key for the calendar address, created when the instructions are first opened.
async fn calendar(State(app): State<App>) -> Api {
    let key = match app.store.json::<String>("calendar_key").await? {
        Some(k) => k,
        None => {
            let k = B64.encode(random::<24>()?);
            app.store.set_json("calendar_key", &k).await?;
            k
        }
    };
    Ok(Json(json!({"key": key})).into_response())
}

#[derive(Deserialize)]
struct Switches {
    outside: Option<bool>,
    password: Option<bool>,
    #[serde(default)]
    old: String,
}

async fn access(State(app): State<App>, Extension(who): Extension<Who>, Json(f): Json<Switches>) -> Api {
    local!(who);
    let Some(mut a) = app.account().await? else { return Ok(error(StatusCode::BAD_REQUEST, "Create an account first")) };
    if f.password == Some(false) && app.passkeys().await?.is_empty() {
        return Ok(error(StatusCode::BAD_REQUEST, "Add a passkey first"));
    }
    // Opening the access has to be confirmed, anybody signed in at home may close it.
    if ((f.outside == Some(true) && !a.outside) || (f.password == Some(true) && !a.password)) && let Some(no) = confirm(&app, &who, f.old).await? {
        return Ok(no);
    }
    a.outside = f.outside.unwrap_or(a.outside);
    a.password = f.password.unwrap_or(a.password);
    app.store.set_json("account", &a).await?;
    if f.outside == Some(false) {
        sqlx::query("DELETE FROM session WHERE home = 0").execute(&app.store.db).await.map_err(anyhow::Error::from)?;
    }
    Ok(Json(json!({})).into_response())
}

async fn add_start(State(app): State<App>, Extension(who): Extension<Who>, Json(f): Json<Confirm>) -> Api {
    local!(who);
    if let Some(no) = confirm(&app, &who, f.old).await? {
        return Ok(no);
    }
    let Some(a) = app.account().await? else { return Ok(error(StatusCode::BAD_REQUEST, "Create an account first")) };
    if !app.access.hosts.contains(&who.host) {
        return Ok(error(StatusCode::BAD_REQUEST, "A passkey only works on a domain with HTTPS, not on an IP address"));
    }
    let have: Vec<String> = sqlx::query_scalar("SELECT credential FROM passkey WHERE host = ?").bind(&who.host).fetch_all(&app.store.db).await.map_err(anyhow::Error::from)?;
    Ok(Json(json!({"challenge": app.door.challenge(true)?, "rpId": who.host, "user": a.user, "name": a.name, "have": have})).into_response())
}

#[derive(Deserialize)]
struct NewKey {
    id: String,
    client: String,
    auth: String,
    key: String,
    alg: i64,
}

async fn add_finish(State(app): State<App>, Extension(who): Extension<Who>, headers: HeaderMap, Json(f): Json<NewKey>) -> Api {
    local!(who);
    let result = async {
        ensure!(app.account().await?.is_some(), "Create an account first");
        app.client_data(&f.client, "webauthn.create", &who.host, true)?;
        let auth = B64.decode(&f.auth).context("Invalid answer from the browser")?;
        let data = auth_data(&auth, &who.host)?;
        ensure!(data.credential.is_some_and(|c| (16..=1023).contains(&c.len()) && B64.encode(c) == f.id), "Invalid answer from the browser");
        let key = B64.decode(&f.key).context("Invalid answer from the browser")?;
        ensure!([-7, -8, -257].contains(&f.alg) && (40..=1200).contains(&key.len()), "This kind of passkey is not supported");
        sqlx::query("INSERT INTO passkey (credential, key, alg, host, name, count) VALUES (?, ?, ?, ?, ?, ?)")
            .bind(&f.id).bind(key).bind(f.alg).bind(&who.host).bind(device(&headers)).bind(i64::from(data.count)).execute(&app.store.db).await?;
        app.store.say(Level::Info, "Sign-in", format!("Passkey added, {}", device(&headers))).await;
        anyhow::Ok(())
    };
    Ok(result.await.map_or_else(failed, |()| Json(json!({})).into_response()))
}

async fn drop_passkey(State(app): State<App>, Extension(who): Extension<Who>, Path(id): Path<i64>, Json(f): Json<Confirm>) -> Api {
    local!(who);
    if let Some(no) = confirm(&app, &who, f.old).await? {
        return Ok(no);
    }
    let last = app.passkeys().await?.iter().all(|k| k.id == id);
    if last && app.account().await?.is_some_and(|a| !a.password) {
        return Ok(error(StatusCode::BAD_REQUEST, "Allow the password sign-in first, otherwise you could not get in from outside"));
    }
    sqlx::query("DELETE FROM passkey WHERE id = ?").bind(id).execute(&app.store.db).await.map_err(anyhow::Error::from)?;
    Ok(Json(json!({})).into_response())
}

/// A device may be signed out from outside too, for example after losing a phone.
async fn drop_session(State(app): State<App>, Path(id): Path<i64>) -> Api {
    sqlx::query("DELETE FROM session WHERE id = ?").bind(id).execute(&app.store.db).await.map_err(anyhow::Error::from)?;
    Ok(Json(json!({})).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attempts_are_limited() {
        let d = Door::default();
        let (a, b): (IpAddr, IpAddr) = ("8.8.8.8".parse().unwrap(), "2001:db8::1".parse().unwrap());
        assert_eq!((0..8).filter(|_| d.attempt(a, false)).count(), 5);
        assert!(d.attempt(b, false));
        d.forgive(a);
        assert!(d.attempt(a, false));
        // A whole /64 network counts as one visitor.
        assert_eq!((2..20).filter(|i| d.attempt(format!("2001:db8::{i:x}").parse().unwrap(), false)).count(), 4);
        // A distributed attack hits the common limit.
        assert!((0..200).filter(|i| d.attempt(format!("9.9.9.{i}").parse().unwrap(), false)).count() < 50);
    }

    #[test]
    fn a_challenge_is_valid_once() {
        let d = Door::default();
        let c = d.challenge(true).unwrap();
        assert!(!d.redeem("ina", true));
        assert!(d.redeem(&c, true) && !d.redeem(&c, true));
        let c = d.challenge(false).unwrap();
        assert!(!d.redeem(&c, true));
    }

    #[test]
    fn the_password_cannot_be_read() {
        let a = stretch("correct horse", b"0123456789abcdef").unwrap();
        assert_ne!(a, stretch("correct horse", b"0123456789abcdeg").unwrap());
        assert_eq!(a, stretch("correct horse", b"0123456789abcdef").unwrap());
    }
}
