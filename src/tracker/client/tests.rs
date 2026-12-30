use super::*;
use axum::{Router, body::Bytes, extract::RawQuery, http::HeaderMap, response::IntoResponse, routing::get};
use serde_json::json;
use std::sync::Mutex;

const TORRENT: &[u8] = b"d4:infod4:name1:xee";

pub fn def() -> Value {
    json!({
        "id": "x", "name": "Skúška", "type": "semi-private", "encoding": "windows-1250", "links": ["https://x/"],
        "caps": {"categorymappings": [{"id": 1, "cat": "Movies", "desc": "Filmy CZ/SK dabing"}, {"id": 5, "cat": "Movies", "desc": "x"}, {"id": 16, "cat": "TV", "desc": "TV"}]},
        "login": {"path": "login.php", "form": "form", "inputs": {"uid": "{{ .Config.username }}", "pwd": "{{ .Config.password }}"}, "error": [{"selector": "font:contains(\"Incorrect\")"}],
            "test": {"path": "index.php", "selector": "a[href^=\"usercp\"]"}},
        "search": {"paths": [{"path": "torrents.php"}], "inputs": {"search": "{{ .Keywords }}", "category": "{{ range .Categories }}{{.}};{{end}}", "active": 0, "zaner": "{{ .Query.Genre }}"},
            "rows": {"selector": "tr:has(a[href^=\"download\"])"},
            "fields": {"category": {"text": 1}, "title": {"selector": "b"}, "details": {"selector": "a.d", "attribute": "href"}, "download": {"selector": "a[href^=\"download\"]", "attribute": "href"}, "size": {"text": "1 GB"}, "seeders": {"text": 3}}}
    })
}

/// A tracker that forgets the sign-in after the third search. It records what it got.
pub async fn site() -> (String, Arc<Mutex<Vec<String>>>) {
    let log: Arc<Mutex<Vec<String>>> = Default::default();
    let (l1, l2, l3) = (log.clone(), log.clone(), log.clone());
    let inside = |h: &HeaderMap| h.get("cookie").is_some_and(|c| c.to_str().unwrap().contains("sid=ok"));
    let form = "<form action='login.php?go=1'><input name=uid><input name=pwd type=password><input type=hidden name=csrf value=t1></form>";
    let app = Router::new()
        .route("/login.php", get(move || async move { axum::response::Html(form) }).post(move |body: Bytes| async move {
            let body = String::from_utf8(body.to_vec()).unwrap();
            l1.lock().unwrap().push(format!("login {body}"));
            if body.contains("pwd=dobre") { ([("set-cookie", "sid=ok; Path=/"), ("location", "index.php")], axum::http::StatusCode::FOUND).into_response2() } else { axum::response::Html("<font>Incorrect password</font>").into_response() }
        }))
        .route("/index.php", get(move |h: HeaderMap| async move { axum::response::Html(if inside(&h) { "<a href=usercp.php>x</a>" } else { "nic" }) }))
        .route("/torrents.php", get(move |h: HeaderMap, RawQuery(q): RawQuery| async move {
            let n = { let mut l = l2.lock().unwrap(); l.push(format!("search {}", q.unwrap_or_default())); l.iter().filter(|x| x.starts_with("search")).count() };
            if !inside(&h) || n == 3 { return axum::response::Html("<p>prihlas sa".to_string()).into_response(); }
            let (html, ..) = encoding_rs::WINDOWS_1250.encode("<a href=usercp.php>x</a><table><tr><td><b>Pelíšky 1999</b><a class=d href='details.php?id=1'>d</a><a href='download.php?id=1&f=x.torrent'>s</a></table>");
            html.into_owned().into_response()
        }))
        .route("/download.php", get(move |h: HeaderMap| async move { l3.lock().unwrap().push("download".into()); if inside(&h) { TORRENT.into_response() } else { "<html>".into_response() } }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, log)
}

trait Redirect { fn into_response2(self) -> axum::response::Response; }
impl<const N: usize> Redirect for ([(&'static str, &'static str); N], axum::http::StatusCode) {
    fn into_response2(self) -> axum::response::Response { (self.1, self.0).into_response() }
}

#[tokio::test]
async fn signing_in_searching_and_downloading() {
    let (url, log) = site().await;
    let t = Tracker::new(7, "Skúška", def(), &url, &json!({"username": "ja", "password": "dobre"}), Options::default(), Net::default()).unwrap();
    let found = t.search("Pelíšky", Kind::Movie).await.unwrap();
    let f = &found[0];
    assert_eq!((found.len(), f.title.as_str(), f.dubbed, f.seeders, f.tracker), (1, "Pelíšky 1999", true, 3, Some(7)));
    assert_eq!(f.guid, format!("{url}download.php?id=1&f=x.torrent"));
    assert_eq!(f.info_url.as_deref(), Some(format!("{url}details.php?id=1").as_str()));
    // The tracker encoding applies to the query too, empty fields are not sent.
    assert_eq!(log.lock().unwrap().clone(), ["login csrf=t1&uid=ja&pwd=dobre", "search search=Pel%ED%9Aky&category=1%3B5%3B&active=0"]);
    assert!(matches!(t.torrent(f).await.unwrap(), Torrent::File(b) if b == TORRENT));
    assert_eq!(t.search("", Kind::Movie).await.unwrap().len(), 1);
    // An expired sign-in is renewed by itself.
    assert_eq!(t.search("x", Kind::Movie).await.unwrap().len(), 1);
    assert_eq!(log.lock().unwrap().iter().filter(|l| l.starts_with("login")).count(), 2);
    // The category of the result does not belong to series.
    assert_eq!(t.search("x", Kind::Series).await.unwrap().len(), 0);
}

#[tokio::test]
async fn a_wrong_password_is_not_repeated() {
    let (url, log) = site().await;
    let t = Tracker::new(1, "Skúška", def(), &url, &json!({"username": "ja", "password": "zle"}), Options::default(), Net::default()).unwrap();
    for _ in 0..3 {
        assert_eq!(t.search("x", Kind::Movie).await.unwrap_err().to_string(), "Skúška refused the sign-in: Incorrect password");
    }
    assert_eq!(log.lock().unwrap().len(), 1);
    assert!(t.test().await.is_err());
    assert_eq!(log.lock().unwrap().len(), 2);
    let empty = Tracker::new(1, "Skúška", def(), &url, &json!({}), Options::default(), Net::default()).unwrap();
    assert_eq!(empty.test().await.unwrap_err().to_string(), "Sign-in details are missing");
    assert_eq!(log.lock().unwrap().len(), 2);
}

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

#[tokio::test]
async fn image_when_signing_in() {
    let png = [0x89, b'P', b'N', b'G', 1, 2];
    let inside = |h: &HeaderMap| h.get("cookie").is_some_and(|c| c.to_str().unwrap().contains("sid=ok"));
    let app = Router::new()
        .route("/login.php", get(|| async { ([("set-cookie", "relacia=1; Path=/")], axum::response::Html("<form action=login.php><input name=uid><input name=pwd><img id=cap src='/img.php'><input name=kod></form>")) })
            .post(|h: HeaderMap, body: String| async move {
                // The answer has to come with the same session.
                if body.contains("kod=ab12") && h.get("cookie").is_some_and(|c| c.to_str().unwrap().contains("relacia=1")) { ([("set-cookie", "sid=ok; Path=/")], "ok").into_response() } else { axum::response::Html("<font>Incorrect code</font>").into_response() }
            }))
        .route("/img.php", get(move || async move { png.to_vec() }))
        .route("/index.php", get(move |h: HeaderMap| async move { axum::response::Html(if inside(&h) { "<a href=usercp.php>x</a>" } else { "" }) }))
        .route("/torrents.php", get(move |h: HeaderMap| async move { axum::response::Html(if inside(&h) { "<a href=usercp.php>x</a><table><tr><td><b>Film</b><a href='download.php?id=1'>s</a></table>" } else { "" }) }));
    let url = serve(app).await;
    let mut d = def();
    d["login"]["captcha"] = json!({"type": "image", "selector": "img#cap", "input": "kod"});
    let settings = json!({"username": "ja", "password": "dobre"});
    let t = Tracker::new(1, "X", d.clone(), &url, &settings, Options::default(), Net::default()).unwrap();
    let e = t.test().await.unwrap_err();
    assert!(e.downcast_ref::<Captcha>().unwrap().0.starts_with("data:image/png;base64,iVBOR"));
    assert!(t.search("x", Kind::Movie).await.unwrap_err().to_string().contains("typed out"), "does not repeat by itself");
    assert!(t.answer("zle").await.unwrap_err().to_string().contains("Incorrect code"));
    assert!(t.answer("ab12").await.is_err(), "a wrong answer uses the image up");
    assert!(t.test().await.is_err());
    assert_eq!(t.answer(" ab12 ").await.unwrap(), 1);
    // After a restart the stored session is enough, a test does not throw it away.
    let again = Tracker::new(1, "X", d, &url, &settings, Options::default(), Net::default()).unwrap();
    again.resume(&t.session().unwrap()).await;
    assert_eq!(again.test().await.unwrap(), 1);
}

#[tokio::test]
async fn cloudflare_and_torznab() {
    let feed = "<rss><channel><item><title>Film (2020)(CZ)[1080p]</title><comments>https://t/1</comments><enclosure url=\"/dl/1.torrent\" length=\"3000\" type=\"x\"/><torznab:attr name=\"category\" value=\"2040\"/><torznab:attr name=\"seeders\" value=\"7\"/></item></channel></rss>";
    let app = Router::new()
        .route("/x/api", get(move |h: HeaderMap, RawQuery(q): RawQuery| async move {
            let agent = h.get("user-agent").is_some_and(|a| a == "Skutocny");
            if !agent || !h.get("cookie").is_some_and(|c| c.to_str().unwrap().contains("cf_clearance=1")) {
                return (axum::http::StatusCode::FORBIDDEN, [("cf-mitigated", "challenge")], "").into_response();
            }
            let q = q.unwrap();
            if !q.contains("apikey=k1") { return "<?xml version='1.0'?><error code='100' description='Invalid API Key'/>".into_response(); }
            assert!(q.contains("t=search") && q.contains("cat=2000%2C2010"), "{q}");
            feed.into_response()
        }))
        .route("/dl/1.torrent", get(|| async { TORRENT }))
        .route("/v1", axum::routing::post(|body: String| async move {
            assert!(!body.contains("k1"), "the key must not go to FlareSolverr");
            axum::Json(json!({"status": "ok", "solution": {"userAgent": "Skutocny", "cookies": [{"name": "cf_clearance", "value": "1"}]}}))
        }));
    let url = serve(app).await;
    let d = super::super::load(include_str!("../torznab.yml")).unwrap();
    let make = |key: &str, flare: &str| Tracker::new(3, "Jackett", d.clone(), &format!("{url}x/"), &json!({"apikey": key}), Options::default(), Net { flaresolverr: flare.into(), ..Net::default() }).unwrap();
    assert!(make("k1", "").search("Film", Kind::Movie).await.unwrap_err().to_string().contains("FlareSolverr"));
    assert_eq!(make("zly", &url).search("Film", Kind::Movie).await.unwrap_err().to_string(), "The source reports: Invalid API Key");
    let t = make("k1", &url);
    let f = &t.search("Film", Kind::Movie).await.unwrap()[0];
    assert_eq!((f.title.as_str(), f.size, f.seeders, f.info_url.as_deref()), ("Film (2020)(CZ)[1080p]", 3000, 7, Some("https://t/1")));
    assert_eq!(f.guid, "https://t/1");
    assert!(matches!(t.torrent(f).await.unwrap(), Torrent::File(b) if b == TORRENT));
    let proxied = Options { proxy: true, ..Options::default() };
    assert!(Tracker::new(1, "X", d.clone(), &url, &json!({}), proxied, Net::default()).is_err());
}

#[test]
fn foreign_addresses() {
    let t = Tracker::new(1, "X", def(), "https://x.eu/torrent", &json!({}), Options::default(), Net::default()).unwrap();
    for bad in ["http://10.0.0.10/x", "http://localhost/x", "http://[::1]/", "file:///etc/passwd", "http://nas.local/", "http://nas.local./", "http://localhost./", "http://10.0.0.10./"] {
        assert!(t.join(&t.base, bad).is_err(), "{bad}");
    }
    assert_eq!(t.join(&t.base, "a?b=1").unwrap().as_str(), "https://x.eu/torrent/a?b=1");
    assert!(t.join(&t.base, "https://cdn.x.eu/a").is_ok());
    assert!(Tracker::new(1, "X", def(), "ftp://x.eu/", &json!({}), Options::default(), Net::default()).is_err());
}

/// Goes through all definitions in the package: `RANSACKARR_DEFS=<folder with yml> cargo test -- --ignored`.
#[test]
#[ignore]
fn all_definitions() {
    let files: Vec<_> = std::fs::read_dir(std::env::var("RANSACKARR_DEFS").unwrap()).unwrap().map(|e| e.unwrap().path()).collect();
    let mut bad: Vec<String> = std::thread::scope(|s| {
        let parts: Vec<_> = files.chunks(files.len().div_ceil(8)).map(|c| s.spawn(move || c.iter().flat_map(|p| check(p)).collect::<Vec<_>>())).collect();
        parts.into_iter().flat_map(|p| p.join().unwrap()).collect()
    });
    bad.dedup();
    println!("definitions: {}, problems: {}\n{}", files.len(), bad.len(), bad.join("\n"));
    assert!(bad.len() <= files.len() / 50);
}

fn check(p: &std::path::Path) -> Vec<String> {
    let name = p.file_stem().unwrap().to_string_lossy().into_owned();
    let def = match super::super::load(&std::fs::read_to_string(p).unwrap()) {
        Ok(d) => d,
        Err(e) => return vec![format!("{name}: {e:#}")],
    };
    let mut bad = vec![];
    let t = Tracker::new(1, &name, def.clone(), def["links"][0].as_str().unwrap(), &json!({}), Options::default(), Net::default()).unwrap();
    for (q, kind) in [("Silo S01E02", Kind::Series), ("", Kind::Movie)] {
        let list = match t.requests(q, kind) {
            Ok(l) => l,
            Err(e) => { bad.push(format!("{name}: {e:#}")); continue }
        };
        for (r, vars) in list {
            if r.url.as_str().contains("%7B%7B") || r.body.as_ref().is_some_and(|b| b.contains("%7B%7B")) { bad.push(format!("{name}: {}", r.url)); }
            for body in ["", "<table><tr><td>", "{}", "[]", "{\"data\":[{\"id\":1,\"attributes\":{\"name\":\"x\"}}]}"] {
                // It must not crash, an error is fine.
                if let Err(e) = parse::releases(&def, &r.response, body, &vars, &r.url) && e.to_string().contains("Selektor") { bad.push(format!("{name}: {e:#}")); }
            }
        }
    }
    bad
}

#[test]
fn sign_in_stays_encrypted() {
    use reqwest::cookie::CookieStore;
    let make = |url: &str| Tracker::new(1, "X", def(), url, &json!({}), Options::default(), Net::default()).unwrap();
    let (safe, plain) = (make("https://t.example/"), make("http://t.example/"));
    let sent = |t: &Tracker, url: &str| t.jar.cookies(&Url::parse(url).unwrap()).is_some();
    safe.cookie("sid=ok");
    plain.cookie("sid=ok");
    assert!(sent(&safe, "https://t.example/a") && !sent(&safe, "http://t.example/a") && sent(&plain, "http://t.example/a"));
    let join = |t: &Tracker, to: &str| t.join(&t.base, to).unwrap().to_string();
    assert_eq!(join(&safe, "http://t.example/a?b=1"), "https://t.example/a?b=1");
    assert_eq!(join(&safe, "http://other.example/a"), "http://other.example/a");
    assert_eq!(join(&plain, "http://t.example/a"), "http://t.example/a");
}

#[test]
fn home_addresses() {
    use super::super::guard::inside;
    for bad in ["127.0.0.1", "10.0.0.1", "192.168.0.1", "172.20.0.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "::1", "::", "fd00::1", "fe80::1", "::ffff:10.0.0.1", "64:ff9b::a00:1", "2002:a00:1::1"] {
        assert!(inside(bad.parse().unwrap()), "{bad}");
    }
    for good in ["1.1.1.1", "100.128.0.1", "172.32.0.1", "2606:4700::1111", "::ffff:1.1.1.1", "64:ff9b::101:101"] {
        assert!(!inside(good.parse().unwrap()), "{good}");
    }
}

/// `localhost` stands for a public looking name that leads home.
#[tokio::test]
async fn names_leading_home() {
    use reqwest::dns::Resolve;
    let guard = super::super::guard::Guard { entered: vec!["127.0.0.1".into()] };
    assert!(guard.resolve("localhost".parse().unwrap()).await.is_err());
    let port = Url::parse(&serve(Router::new().route("/torrent/", get(|| async { "ok" }))).await).unwrap().port().unwrap();
    let make = |url: &str| Tracker::new(1, "X", def(), url, &json!({}), Options::default(), Net::default()).unwrap();
    let go = async |t: &Tracker| t.raw(&mut State::default(), &t.request(&Value::Null, Url::parse(&format!("http://localhost:{port}/torrent/")).unwrap(), vec![], vec![], "&")).await.map(|p| p.status);
    // The address the user entered works even at home, the same name from somebody else does not.
    assert_eq!(go(&make(&format!("http://localhost:{port}/torrent"))).await.unwrap(), 200);
    assert_eq!(go(&make("https://x.eu/")).await.unwrap_err().to_string(), "The tracker points to a forbidden address");
}
