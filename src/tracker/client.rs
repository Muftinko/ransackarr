//! Talking to a tracker: signing in, searching and downloading a torrent.

use super::{Net, Options, guard::{Forbidden, Guard}, filters, list, pairs, parse, template::Vars, text};
use crate::{
    prowlarr::{Found, Torrent},
    tmdb::Kind,
};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Method, Url, cookie::Jar, header};
use serde_json::Value;
use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_BODY: usize = 20 << 20;
/// A gap between requests so as not to burden the tracker.
const DELAY: f64 = 2.0;

#[derive(Default)]
struct State {
    last: Option<Instant>,
    logged: bool,
    /// A refused sign-in is not repeated by itself, the tracker could block the account or the address.
    refused: Option<String>,
    /// The browser FlareSolverr pretends to be. The cookie is valid only with it.
    agent: Option<String>,
    /// An unfinished sign-in that waits for an image to be typed out.
    waiting: Option<(Url, parse::Form)>,
    answer: Option<String>,
}

pub struct Tracker {
    pub id: i64,
    pub name: String,
    pub options: Options,
    def: Value,
    base: Url,
    config: Vars,
    http: reqwest::Client,
    net: Net,
    jar: Arc<Jar>,
    enc: &'static encoding_rs::Encoding,
    delay: Duration,
    state: tokio::sync::Mutex<State>,
}

#[derive(Debug, Clone)]
struct Req {
    post: bool,
    url: Url,
    body: Option<String>,
    headers: Vec<(String, String)>,
    follow: bool,
    response: Value,
}

struct Page {
    url: Url,
    status: u16,
    location: Option<String>,
    challenge: bool,
    body: Vec<u8>,
}

/// The `.Config.…` variables from the settings the user entered and from the default values.
fn config(def: &Value, base: &Url, settings: &Value) -> Vars {
    let mut v = Vars::default();
    for f in fields(def) {
        let name = f["name"].as_str().unwrap_or_default();
        let value = settings.get(name).filter(|x| !x.is_null()).unwrap_or(&f["default"]);
        let value = match f["type"].as_str() {
            Some("checkbox") => if *value == true || *value == "true" || *value == "True" { "True".into() } else { String::new() },
            _ => text(value).unwrap_or_default(),
        };
        v.set(&format!(".Config.{name}"), value);
    }
    v.set(".Config.sitelink", base.as_str());
    v.set(".True", "True");
    v.set(".False", "");
    v.set(".Today.Year", &super::time::iso(super::time::now())[..4]);
    v
}

/// The settings of a tracker. When not stated, a name and a password apply.
pub fn fields(def: &Value) -> Vec<Value> {
    match def["settings"].as_array() {
        Some(l) => l.clone(),
        None => vec![serde_json::json!({"name": "username", "type": "text", "label": "Username"}), serde_json::json!({"name": "password", "type": "password", "label": "Password"})],
    }
}

pub fn secret(field: &Value) -> bool {
    let name = field["name"].as_str().unwrap_or_default().to_lowercase();
    field["type"] == "password" || (field["type"] == "text" && ["cookie", "key", "token", "pass", "pin", "secret", "2fa"].iter().any(|w| name.contains(w)))
}

impl Tracker {
    pub fn new(id: i64, name: &str, def: Value, url: &str, settings: &Value, options: Options, net: Net) -> Result<Self> {
        let mut base = Url::parse(url.trim()).context("The tracker address is not valid")?;
        ensure!(["http", "https"].contains(&base.scheme()) && base.host().is_some(), "The tracker address is not valid");
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        let jar = Arc::new(Jar::default());
        let mut http = reqwest::Client::builder()
            .timeout(Duration::from_secs(options.timeout.clamp(5, 180) as u64))
            .connect_timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .cookie_provider(jar.clone())
            .dns_resolver(Arc::new(Guard { entered: [base.as_str(), if options.proxy { &net.proxy } else { "" }].iter().filter_map(|u| Some(Url::parse(u).ok()?.host_str()?.to_string())).collect() }))
            .user_agent(crate::AGENT);
        if options.proxy {
            ensure!(!net.proxy.is_empty(), "No proxy is entered in settings");
            // The address can contain a password.
            http = http.proxy(reqwest::Proxy::all(&net.proxy).map_err(|_| anyhow::anyhow!("The proxy address is not valid"))?);
        }
        let http = http.build()?;
        let delay = if cfg!(test) { 0.0 } else { def["requestDelay"].as_f64().unwrap_or(0.0).clamp(DELAY, 60.0) };
        Ok(Self { id, name: name.into(), options, config: config(&def, &base, settings), enc: filters::encoding(&def), def, base, http, net, jar, delay: Duration::from_secs_f64(delay), state: Default::default() })
    }

    /// A cookie from an encrypted address is never sent without encryption.
    fn cookie(&self, pair: &str) {
        let secure = if self.base.scheme() == "https" { "; Secure" } else { "" };
        self.jar.add_cookie_str(&format!("{pair}; Path=/{secure}"), &self.base);
    }

    fn join(&self, base: &Url, path: &str) -> Result<Url> {
        let mut url = base.join(path.trim()).context("Invalid address in the tracker definition")?;
        ensure!(["http", "https"].contains(&url.scheme()), "Invalid address in the tracker definition");
        // Neither the definition nor the tracker may send the server into the home network.
        if url.host_str() != self.base.host_str() {
            let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']).trim_end_matches('.');
            // Other names are judged while connecting, by `Guard`.
            ensure!(host.parse::<std::net::IpAddr>().is_err() && host.contains('.') && !host.ends_with(".local") && !host.ends_with(".lan"), Forbidden);
        } else if self.base.scheme() == "https" && url.scheme() == "http" && url.port().is_none() {
            // The sign-in must not leave encryption on the way to the same tracker.
            let _ = url.set_scheme("https");
        }
        Ok(url)
    }

    fn headers(&self, blocks: &[&Value], vars: &Vars) -> Vec<(String, String)> {
        let block = blocks.iter().find(|b| b.is_object()).copied().unwrap_or(&Value::Null);
        pairs(block).filter_map(|(k, v)| Some((k.clone(), vars.render(&text(v.get(0).unwrap_or(v))?)))).collect()
    }

    fn query(&self, items: &[(String, String)], separator: &str) -> String {
        items.iter().map(|(k, v)| if k == "$raw" { v.trim_matches('&').to_string() } else { format!("{}={}", filters::encode(k, self.enc), filters::encode(v, self.enc)) }).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(separator)
    }

    fn request(&self, method: &Value, mut url: Url, inputs: Vec<(String, String)>, headers: Vec<(String, String)>, separator: &str) -> Req {
        let post = method.as_str().is_some_and(|m| m.eq_ignore_ascii_case("post"));
        let data = self.query(&inputs, separator);
        if !post && !data.is_empty() {
            let old = url.query().filter(|q| !q.is_empty()).map(|q| format!("{q}{separator}")).unwrap_or_default();
            url.set_query(Some(&(old + &data)));
        }
        Req { post, url, body: post.then_some(data), headers, follow: false, response: Value::Null }
    }

    async fn once(&self, state: &mut State, req: &Req) -> Result<Page> {
        let page = self.raw(state, req).await?;
        if !page.challenge {
            return Ok(page);
        }
        ensure!(!self.net.flaresolverr.is_empty(), "{} is protected by Cloudflare. Enter a FlareSolverr address in settings.", self.name);
        self.solve(state).await?;
        let page = self.raw(state, req).await?;
        ensure!(!page.challenge, "{} is protected by Cloudflare and FlareSolverr did not get through", self.name);
        Ok(page)
    }

    /// FlareSolverr opens the page in a real browser and returns the cookie. It gets only the tracker address.
    async fn solve(&self, state: &mut State) -> Result<()> {
        let mut body = serde_json::json!({"cmd": "request.get", "url": self.base.as_str(), "maxTimeout": 60000});
        if self.options.proxy {
            body["proxy"] = serde_json::json!({"url": self.net.proxy});
        }
        let url = format!("{}/v1", self.net.flaresolverr.trim_end_matches('/').trim_end_matches("/v1"));
        let http = reqwest::Client::builder().timeout(Duration::from_secs(90)).build()?;
        let v: Value = http.post(url).json(&body).send().await.map_err(|e| e.without_url()).context("FlareSolverr does not answer")?.json().await.map_err(|e| e.without_url()).context("FlareSolverr returned an invalid answer")?;
        ensure!(v["status"] == "ok", "FlareSolverr did not open the tracker");
        for c in list(&v["solution"]["cookies"]) {
            if let (Some(k), Some(x)) = (c["name"].as_str(), c["value"].as_str()) {
                self.cookie(&format!("{k}={x}"));
            }
        }
        state.agent = v["solution"]["userAgent"].as_str().map(String::from);
        Ok(())
    }

    async fn raw(&self, state: &mut State, req: &Req) -> Result<Page> {
        if let Some(wait) = state.last.and_then(|l| self.delay.checked_sub(l.elapsed())) {
            tokio::time::sleep(wait).await;
        }
        state.last = Some(Instant::now());
        let mut r = self.http.request(if req.post { Method::POST } else { Method::GET }, req.url.clone());
        if let Some(a) = state.agent.as_ref().filter(|_| !req.headers.iter().any(|h| h.0.eq_ignore_ascii_case("user-agent"))) {
            r = r.header(header::USER_AGENT, a);
        }
        for (k, v) in &req.headers {
            if let (Ok(k), Ok(v)) = (header::HeaderName::from_bytes(k.as_bytes()), header::HeaderValue::from_str(v)) {
                r = r.header(k, v);
            }
        }
        if let Some(b) = &req.body {
            r = r.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded").body(b.clone());
        }
        // The address can contain a key, it must not get into an error.
        let mut res = match r.send().await.map_err(|e| e.without_url()) {
            Ok(res) => res,
            Err(e) => {
                let mut why: Option<&(dyn std::error::Error + 'static)> = Some(&e);
                while let Some(w) = why {
                    ensure!(!w.is::<Forbidden>(), Forbidden);
                    why = w.source();
                }
                return Err(e).with_context(|| format!("{} does not answer", self.name));
            }
        };
        let head = |n: &str| res.headers().get(n).and_then(|l| l.to_str().ok()).map(String::from);
        let mut page = Page { url: req.url.clone(), status: res.status().as_u16(), location: head("location").filter(|_| res.status().is_redirection()), challenge: head("cf-mitigated").is_some(), body: vec![] };
        while let Some(chunk) = res.chunk().await.map_err(|e| e.without_url()).with_context(|| format!("{} cut off the answer", self.name))? {
            ensure!(page.body.len() + chunk.len() <= MAX_BODY, "The answer from the tracker is too large");
            page.body.extend_from_slice(&chunk);
        }
        page.challenge |= [403, 503].contains(&page.status) && page.body.windows(24).any(|w| w == b"<title>Just a moment...<");
        Ok(page)
    }

    async fn fetch(&self, state: &mut State, mut req: Req) -> Result<Page> {
        for _ in 0..6 {
            let page = self.once(state, &req).await?;
            let Some(to) = page.location.as_ref().filter(|l| req.follow && !l.starts_with("magnet:")) else { return Ok(page) };
            let url = self.join(&page.url, to)?;
            if url.host_str() != req.url.host_str() {
                // The headers can carry a key, they do not belong to another address.
                req.headers.clear();
            }
            req = Req { post: false, url, body: None, ..req };
        }
        bail!("{} redirects in circles", self.name)
    }

    fn text(&self, page: &Page) -> String {
        self.enc.decode_with_bom_removal(&page.body).0.into_owned()
    }

    async fn login(&self, state: &mut State) -> Result<()> {
        if let Some(why) = &state.refused {
            bail!("{why}");
        }
        let login = &self.def["login"];
        if !login.is_object() {
            state.logged = true;
            return Ok(());
        }
        let result = self.login_now(state, login).await;
        // A network outage is tried again next time, a refusal waits for the user.
        if let Err(e) = &result && !e.is::<Down>() && !e.chain().any(|c| c.is::<reqwest::Error>()) {
            state.refused = Some(e.to_string());
        }
        state.logged = result.is_ok();
        result
    }

    async fn login_now(&self, state: &mut State, login: &Value) -> Result<()> {
        let vars = &self.config;
        let method = login["method"].as_str().unwrap_or("form");
        let headers = self.headers(&[&login["headers"], &self.def["search"]["headers"]], vars);
        for f in fields(&self.def).iter().filter(|f| secret(f) || f["name"] == "username") {
            let name = f["name"].as_str().unwrap_or_default();
            let needed = pairs(&login["inputs"]).any(|(_, v)| text(v).is_some_and(|t| t.trim_matches(['{', '}', ' ']) == format!(".Config.{name}"))) || (method == "cookie" && name == "cookie");
            ensure!(!needed || !vars.get(&format!(".Config.{name}")).is_empty(), "Sign-in details are missing");
        }
        let put_cookies = |all: &str| all.split(';').map(str::trim).filter(|c| c.contains('=')).for_each(|c| self.cookie(c));
        for c in list(&login["cookies"]).iter().filter_map(Value::as_str) {
            put_cookies(&vars.render(c));
        }
        let inputs = || pairs(&login["inputs"]).map(|(k, v)| (k.clone(), vars.render(&text(v).unwrap_or_default()))).collect::<Vec<_>>();
        let url = self.join(&self.base, &vars.render(login["path"].as_str().unwrap_or_default()))?;
        let page = match method {
            "cookie" => {
                put_cookies(&vars.get(".Config.cookie"));
                None
            }
            "get" | "post" => {
                let mut req = self.request(&login["method"], url, inputs(), headers.clone(), "&");
                req.follow = true;
                Some(self.fetch(state, req).await?)
            }
            "form" => {
                // The answer belongs to the form the image came from.
                let ready = state.waiting.take().filter(|_| state.answer.is_some());
                let (at, mut form) = match ready {
                    Some(w) => w,
                    None => {
                        state.answer = None;
                        let mut req = self.request(&Value::Null, url, vec![], headers.clone(), "&");
                        req.follow = true;
                        let page = self.fetch(state, req).await?;
                        ensure!(page.status < 400, "The sign-in page returned status {}", page.status);
                        let form = parse::login_form(&self.def, &self.text(&page), vars)?;
                        (page.url, form)
                    }
                };
                if let (Some(src), None) = (&form.captcha, &state.answer) {
                    let mut req = self.request(&Value::Null, self.join(&at, src)?, vec![], headers.clone(), "&");
                    req.follow = true;
                    let image = self.fetch(state, req).await?;
                    let kind = match image.body.get(..4) {
                        Some([0x89, b'P', b'N', b'G']) => "png",
                        Some([0xff, 0xd8, ..]) => "jpeg",
                        Some(b"GIF8") => "gif",
                        Some(b"RIFF") => "webp",
                        _ => bail!("{} did not send the image to type out", self.name),
                    };
                    ensure!(image.body.len() < 1 << 20, "The image to type out is too large");
                    state.waiting = Some((at, form));
                    bail!(Captcha(format!("data:image/{kind};base64,{}", base64::Engine::encode(&base64::prelude::BASE64_STANDARD, &image.body))));
                }
                if let (Some(field), Some(text)) = (&form.answer, state.answer.take()) {
                    form.fields.retain(|f| f.0 != *field);
                    form.fields.push((field.clone(), text));
                }
                let target = login["submitpath"].as_str().map(|p| vars.render(p)).or(form.action).unwrap_or_default();
                let mut to = self.join(&at, &target)?;
                if !form.query.is_empty() {
                    to = self.request(&Value::Null, to, form.query, vec![], "&").url;
                }
                let mut req = self.request(&"post".into(), to, form.fields, headers.clone(), "&");
                req.headers.push(("Referer".into(), at.to_string()));
                req.follow = true;
                Some(self.fetch(state, req).await?)
            }
            m => bail!("Ransackarr does not know the sign-in method {m}"),
        };
        if let Some(page) = page {
            ensure!(page.status != 401 && page.status != 403, "{} refused the sign-in", self.name);
            // A tracker outage is not a wrong password.
            ensure!(page.status < 500, Down(page.status));
            if let Some(e) = parse::login_error(&self.def, &self.text(&page), vars) {
                bail!("{} refused the sign-in{}", self.name, if e.is_empty() { String::new() } else { format!(": {e}") });
            }
        }
        if let Some(path) = login["test"]["path"].as_str() {
            let mut req = self.request(&Value::Null, self.join(&self.base, &vars.render(path))?, vec![], headers, "&");
            req.follow = login["test"]["selector"].is_string();
            let page = self.fetch(state, req).await?;
            ensure!(page.status < 500, Down(page.status));
            ensure!(page.status < 300 && self.inside(&page), "{} did not accept the sign-in. Check the sign-in details.", self.name);
        }
        Ok(())
    }

    /// Whether the page belongs to somebody signed in.
    fn inside(&self, page: &Page) -> bool {
        self.def["login"]["test"]["selector"].as_str().is_none_or(|s| parse::has(&self.text(page), &self.config.render(s)))
    }

    fn categories(&self, kind: Kind) -> Option<Vec<String>> {
        let all = parse::categories(&self.def);
        let root = parse::root(kind);
        let mut out: Vec<String> = vec![];
        for (id, cat, ..) in &all {
            if cat.split('/').next() == Some(root) && !out.contains(id) && (self.options.categories.is_empty() || self.options.categories.contains(id)) {
                out.push(id.clone());
            }
        }
        if out.is_empty() { all.is_empty().then_some(out) } else { Some(out) }
    }

    fn requests(&self, query: &str, kind: Kind) -> Result<Vec<(Req, Vars)>> {
        let search = &self.def["search"];
        let Some(categories) = self.categories(kind) else { return Ok(vec![]) };
        let mut vars = self.config.clone();
        vars.set(".Query.Type", "search");
        vars.set(".Query.Q", query);
        vars.set(".Query.Keywords", query);
        let keywords = filters::apply(&search["keywordsfilters"], query.into(), &vars, self.enc);
        vars.set(".Keywords", keywords);
        let single;
        let paths = match list(&search["paths"]) {
            [] => {
                single = [serde_json::json!({"path": search["path"], "method": search["method"], "response": search["response"]})];
                &single[..]
            }
            l => l,
        };
        let (mut out, mut seen) = (vec![], HashSet::new());
        for p in paths {
            let mut mine = categories.clone();
            let only: Vec<String> = list(&p["categories"]).iter().filter_map(text).collect();
            if !only.is_empty() {
                let not = only[0] == "!";
                mine.retain(|c| only.contains(c) != not);
                if mine.is_empty() {
                    continue;
                }
            }
            let mut vars = vars.clone();
            vars.set_list(".Categories", mine);
            let mut inputs: Vec<(String, String)> = vec![];
            for block in [&search["inputs"], &p["inputs"]].into_iter().skip(usize::from(p["inheritinputs"] == false)) {
                for (k, v) in pairs(block) {
                    let raw = k == "$raw";
                    let v = text(v).unwrap_or_default();
                    let v = if raw { vars.render_with(&v, &|s| filters::encode(s, self.enc)) } else { vars.render(&v) };
                    inputs.retain(|i| raw || i.0 != *k);
                    if raw || !v.is_empty() || search["allowEmptyInputs"] == true {
                        inputs.push((k.clone(), v));
                    }
                }
            }
            let path = vars.render_with(p["path"].as_str().unwrap_or_default(), &|s| filters::encode(s, self.enc));
            let mut req = self.request(&p["method"], self.join(&self.base, &path)?, inputs, self.headers(&[&search["headers"]], &vars), "&");
            req.follow = p["followredirect"] == true;
            req.response = p["response"].clone();
            if req.post || seen.insert(req.url.to_string()) {
                out.push((req, vars));
            }
        }
        Ok(out)
    }

    /// An empty text returns the latest releases.
    pub async fn search(&self, query: &str, kind: Kind) -> Result<Vec<Found>> {
        let mut state = self.state.lock().await;
        let requests = self.requests(query, kind)?;
        if !state.logged && !requests.is_empty() {
            self.login(&mut state).await?;
        }
        let (mut out, mut seen) = (vec![], HashSet::new());
        for (req, vars) in requests {
            let html = !["json", "xml"].contains(&req.response["type"].as_str().unwrap_or_default());
            let outside = |p: &Page| self.def["login"].is_object() && (p.location.is_some() || p.status == 401 || (html && p.status < 400 && !self.inside(p)));
            let mut page = self.fetch(&mut state, req.clone()).await?;
            if outside(&page) {
                state.logged = false;
                self.login(&mut state).await?;
                page = self.fetch(&mut state, req.clone()).await?;
                ensure!(!outside(&page), "{} did not allow searching after the sign-in", self.name);
            }
            ensure!(page.location.is_none(), "{} redirected the search elsewhere, check the address", self.name);
            ensure!(page.status < 400, "{} returned status {}", self.name, page.status);
            for r in parse::releases(&self.def, &req.response, &self.text(&page), &vars, &page.url)? {
                let root = parse::root(kind);
                let unwanted = !self.options.categories.is_empty() && !r.site.is_empty() && !r.site.iter().any(|c| self.options.categories.contains(c));
                if unwanted || !r.categories.is_empty() && !r.categories.iter().any(|c| c.split('/').next() == Some(root)) {
                    continue;
                }
                // Prowlarr uses the same mark, so blocked releases stay blocked after the move from it.
                // Torznab gives another download link in every search, only the address of the detail is permanent.
                let ids = if self.def["id"] == "torznab" { [&r.details, &r.download] } else { [&r.download, &r.details] };
                let guid = ids.into_iter().flatten().next().cloned().unwrap_or_default();
                let download = if self.options.magnet { r.magnet.or(r.download) } else { r.download };
                if seen.insert((guid.clone(), r.title.clone())) {
                    out.push(Found { tracker: Some(self.id), priority: self.options.priority, min_seeders: self.options.min_seeders, guid, title: r.title, indexer: self.name.clone(), size: r.size, seeders: r.seeders, leechers: r.leechers, published: r.date.map(super::time::iso), info_url: r.details, download_url: download, dubbed: r.dubbed, cam: r.cam });
                }
            }
        }
        Ok(out)
    }

    pub async fn torrent(&self, found: &Found) -> Result<Torrent> {
        let link = found.download_url.as_deref().context("The release has no download link")?;
        if link.starts_with("magnet:") {
            return Ok(Torrent::Magnet(link.into()));
        }
        let mut state = self.state.lock().await;
        if !state.logged {
            self.login(&mut state).await?;
        }
        match self.download(&mut state, link).await? {
            Some(t) => Ok(t),
            None if self.def["login"].is_object() => {
                // The sign-in may have expired in the meantime.
                state.logged = false;
                self.login(&mut state).await?;
                self.download(&mut state, link).await?.context("The tracker sent something other than a torrent")
            }
            None => bail!("The tracker sent something other than a torrent"),
        }
    }

    async fn download(&self, state: &mut State, link: &str) -> Result<Option<Torrent>> {
        let d = &self.def["download"];
        let url = self.join(&self.base, link)?;
        let mut vars = self.config.clone();
        for (k, v) in [("AbsoluteUri", url.as_str()), ("AbsolutePath", url.path()), ("Scheme", url.scheme()), ("Host", url.host_str().unwrap_or_default()), ("Query", url.query().unwrap_or_default())] {
            vars.set(&format!(".DownloadUri.{k}"), v);
        }
        vars.set(".DownloadUri.PathAndQuery", url.query().map_or(url.path().to_string(), |q| format!("{}?{q}", url.path())));
        for (k, v) in url.query_pairs() {
            vars.set(&format!(".DownloadUri.Query.{k}"), v);
        }
        let headers = self.headers(&[&d["headers"], &self.def["search"]["headers"]], &vars);
        let get = |url: Url, method: &Value| {
            let mut r = self.request(method, url, vec![], headers.clone(), "&");
            r.follow = true;
            r
        };
        let mut before = None;
        if d["before"].is_object() {
            let b = &d["before"];
            let path = if b["pathselector"].is_object() {
                let page = self.fetch(state, get(url.clone(), &Value::Null)).await?;
                parse::pick(&self.def, &b["pathselector"], &self.text(&page), &vars).context("No download link was found on the tracker page")?
            } else {
                vars.render(b["path"].as_str().unwrap_or_default())
            };
            let inputs = pairs(&b["inputs"]).map(|(k, v)| (k.clone(), vars.render(&text(v).unwrap_or_default()))).collect();
            let mut req = self.request(&b["method"], self.join(&self.base, &path)?, inputs, headers.clone(), b["queryseparator"].as_str().unwrap_or("&"));
            req.follow = true;
            before = Some(self.fetch(state, req).await?);
        }
        let (hash, selectors) = (&d["infohash"], list(&d["selectors"]));
        if hash.is_object() || !selectors.is_empty() {
            let need = |v: &Value| v["usebeforeresponse"] != true || before.is_none();
            let page = if (hash.is_object() && need(hash)) || (!hash.is_object() && selectors.iter().any(need)) { Some(self.fetch(state, get(url.clone(), &Value::Null)).await?) } else { None };
            let body = |v: &Value| if need(v) { page.as_ref() } else { before.as_ref() };
            if hash.is_object() {
                let Some(page) = body(hash) else { return Ok(None) };
                let html = self.text(page);
                let found = parse::pick(&self.def, &hash["hash"], &html, &vars).filter(|h| [32, 40].contains(&h.len()) && h.bytes().all(|b| b.is_ascii_alphanumeric()));
                let title = parse::pick(&self.def, &hash["title"], &html, &vars).unwrap_or_default();
                return Ok(found.map(|h| Torrent::Magnet(parse::magnet(&h, &title))));
            }
            for s in selectors {
                let Some(page) = body(s) else { continue };
                if let Some(Torrent::File(f)) = self.finish(page) {
                    return Ok(Some(Torrent::File(f)));
                }
                let Some(to) = parse::pick(&self.def, s, &self.text(page), &vars) else { continue };
                if to.starts_with("magnet:") {
                    return Ok(Some(Torrent::Magnet(to)));
                }
                let Ok(to) = self.join(&page.url, &to) else { continue };
                let page = self.fetch(state, get(to, &d["method"])).await?;
                if let Some(t) = self.finish(&page) {
                    return Ok(Some(t));
                }
            }
            return Ok(None);
        }
        let page = self.fetch(state, get(url, &d["method"])).await?;
        ensure!(page.status < 500 && page.status != 404 && page.status != 429, "The torrent could not be downloaded (status {})", page.status);
        Ok(self.finish(&page))
    }

    fn finish(&self, page: &Page) -> Option<Torrent> {
        if let Some(m) = page.location.as_ref().filter(|l| l.starts_with("magnet:")) {
            return Some(Torrent::Magnet(m.clone()));
        }
        let t = Torrent::File(page.body.clone());
        (page.body.first() == Some(&b'd') && crate::qbit::info_hash(&t).is_some()).then_some(t)
    }

    /// Signs in and reads the latest releases. Returns how many.
    pub async fn test(&self) -> Result<usize> {
        {
            let mut state = self.state.lock().await;
            state.refused = None;
            // A valid sign-in with an image is not thrown away, it would have to be typed out again otherwise.
            state.logged &= self.def["login"]["captcha"].is_object();
            state.answer = None;
        }
        self.look().await
    }

    /// Finishes a test that waited for an image to be typed out.
    pub async fn answer(&self, text: &str) -> Result<usize> {
        {
            let mut state = self.state.lock().await;
            ensure!(state.waiting.is_some(), "The image has expired, try again");
            state.refused = None;
            state.answer = Some(text.trim().into());
        }
        self.look().await
    }

    /// A sign-in with an image cannot repeat itself, so it is stored.
    pub fn session(&self) -> Option<String> {
        if !self.def["login"]["captcha"].is_object() {
            return None;
        }
        reqwest::cookie::CookieStore::cookies(&*self.jar, &self.base).and_then(|c| c.to_str().ok().map(String::from))
    }

    pub async fn resume(&self, session: &str) {
        for c in session.split("; ").filter(|c| c.contains('=')) {
            self.cookie(c);
        }
        self.state.lock().await.logged = true;
    }

    async fn look(&self) -> Result<usize> {
        let kind = if self.categories(Kind::Movie).is_some() { Kind::Movie } else { Kind::Series };
        ensure!(self.categories(kind).is_some(), "This tracker has no movies or series");
        let n = self.search("", kind).await?.len();
        ensure!(n > 0, "The sign-in worked, but the tracker showed no releases");
        Ok(n)
    }
}

/// The tracker wants an image typed out. It is included as a `data:` address.
#[derive(Debug)]
pub struct Captcha(pub String);
impl std::fmt::Display for Captcha {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("The tracker wants an image typed out to sign in. Click Test.")
    }
}
impl std::error::Error for Captcha {}

/// An outage on the tracker side, the sign-in is tried again next time.
#[derive(Debug)]
struct Down(u16);
impl std::fmt::Display for Down {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "The tracker is down (status {})", self.0)
    }
}
impl std::error::Error for Down {}

#[cfg(test)]
pub(super) mod tests;
