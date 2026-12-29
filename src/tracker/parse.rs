//! Reading a tracker response: rows and fields from HTML, XML and JSON.

use super::{filters, list, pairs, regex, template::Vars, text, time};
use crate::tmdb::Kind;
use anyhow::{Context, Result};
use dom_query::{Document, Matcher, NodeRef};
use reqwest::Url;
use serde_json::Value;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Release {
    pub title: String,
    pub details: Option<String>,
    pub download: Option<String>,
    pub magnet: Option<String>,
    /// Categories the way the tracker numbers them.
    pub site: Vec<String>,
    pub size: i64,
    pub seeders: i64,
    pub leechers: i64,
    pub date: Option<i64>,
    /// Categories by Newznab, for example `Movies/HD`.
    pub categories: Vec<String>,
    pub dubbed: bool,
    pub cam: bool,
}

/// Public trackers, added only to magnets that we build from a torrent number.
const PUBLIC: [&str; 3] = ["udp://tracker.opentrackr.org:1337/announce", "udp://open.stealth.si:80/announce", "udp://tracker.torrent.eu.org:451/announce"];

pub fn magnet(hash: &str, title: &str) -> String {
    let e = |s: &str| filters::encode(s, encoding_rs::UTF_8);
    let trackers: String = PUBLIC.iter().map(|t| format!("&tr={}", e(t))).collect();
    format!("magnet:?xt=urn:btih:{hash}&dn={}{trackers}", e(title))
}

/// A selector in the extended form the definitions use: `:contains(word)` without quotes,
/// `[a!="b"]` and nested `:has()`.
pub fn matcher(selector: &str) -> Option<std::rc::Rc<Matcher>> {
    thread_local!(static DONE: super::Memo<Matcher> = super::Memo::new());
    DONE.with(|d| d.get(selector, || compile(selector)))
}

fn compile(selector: &str) -> Option<Matcher> {
    let mut s = selector.replace(r"\00a0", "\u{a0}");
    s = filters::replace_all(&*regex(r#"\[([\w-]+)!=("[^"]*"|'[^']*')\]"#)?, &s, ":not([$1=$2])");
    s = filters::replace_all(&*regex(r"\[([\w-]+)([*^$~|]?=)(\d[\w%.-]*)\]")?, &s, "[$1$2\"$3\"]");
    // In `:has(td:has(a))` it is enough to look for `a` anywhere inside `td`.
    let nested = regex(r#"(:has\((?:[^()"]|"[^"]*"|\([^()]*\))*?[\w\])])(?<!not\():has\(((?:[^()"]|"[^"]*"|\([^()]*\))*)\)(?=\))"#)?;
    s = filters::replace_all(&nested, &s, "$1 $2");
    let quoted = regex(r#":contains\(\s*([^"'()\s][^()]*?)\s*\)"#)?;
    Matcher::new(&filters::replace_all(&quoted, &s, ":contains(\"$1\")")).ok()
}

/// The same parser reads XML and HTML, so the differences between them have to be adjusted.
fn xml(body: &str) -> String {
    let mut s = String::new();
    let mut rest = body;
    while let Some((a, b)) = rest.split_once("<![CDATA[") {
        let (inside, after) = b.split_once("]]>").unwrap_or((b, ""));
        s.push_str(a);
        s.push_str(&inside.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"));
        rest = after;
    }
    s.push_str(rest);
    for (from, to) in [(r"<\?xml[^>]*\?>", ""), (r"<([\w:.-]+)((?:\s[^<>]*?)?)\s*/>", "<$1$2></$1>"), (r"<(/?)link\b", "<$1xlink"), (r"<(/?)image\b", "<$1ximage")] {
        if let Some(r) = regex(from) {
            s = filters::replace_all(&r, &s, to);
        }
    }
    s
}

fn xml_selector(s: &str) -> String {
    regex(r"(^|[\s>])link\b").map_or(s.into(), |r| filters::replace_all(&r, s, "$1xlink"))
}

fn element<'a>(node: &NodeRef<'a>, m: &Matcher) -> Option<NodeRef<'a>> {
    if node.is_match(m) {
        return Some(*node);
    }
    dom_query::Selection::from(*node).select_matcher(m).nodes().first().cloned()
}

struct Html<'a> {
    doc: &'a Document,
    xml: bool,
}

impl Html<'_> {
    fn matcher(&self, s: &str) -> Option<std::rc::Rc<Matcher>> {
        matcher(&if self.xml { xml_selector(s) } else { s.into() })
    }

    /// The value by a definition block. `None` means that nothing was found.
    fn value(&self, block: &Value, node: &NodeRef, vars: &Vars) -> Option<String> {
        if let Some(t) = text(&block["text"]) {
            return Some(vars.render(&t));
        }
        let at = match block["selector"].as_str().map(|s| vars.render(s)) {
            None => *node,
            Some(s) => match s.strip_prefix(":root") {
                Some(rest) => element(&self.doc.root(), &*self.matcher(rest.trim_start_matches([' ', '>']))?)?,
                None => element(node, &*self.matcher(&s)?)?,
            },
        };
        if block["case"].is_object() {
            let hit = pairs(&block["case"]).find(|(s, _)| *s == "*" || self.matcher(s).is_some_and(|m| element(&at, &m).is_some()));
            return hit.and_then(|(_, v)| text(v)).map(|t| vars.render(&t));
        }
        if let Some(m) = block["remove"].as_str().and_then(|s| self.matcher(s)) {
            dom_query::Selection::from(at).select_matcher(&m).remove();
        }
        match block["attribute"].as_str() {
            Some(a) => at.attr(a).map(|v| v.trim().to_string()),
            None => Some(at.text().trim().to_string()),
        }
    }
}

/// A path in JSON: `$.a.b[0].c`. An empty path is the whole value.
pub fn path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut at = v;
    for part in path.trim().trim_start_matches('$').split('.').filter(|p| !p.is_empty()) {
        let (name, mut index) = part.split_once('[').map_or((part, ""), |(n, i)| (n, i));
        if !name.is_empty() {
            at = at.get(name)?;
        }
        while !index.is_empty() {
            let (n, rest) = index.split_once(']')?;
            at = match n.trim_matches(['\'', '"']).parse::<usize>() {
                Ok(n) => at.get(n)?,
                Err(_) => at.get(n.trim_matches(['\'', '"']))?,
            };
            index = rest.trim_start_matches('[');
        }
    }
    (!at.is_null()).then_some(at)
}

/// Splits `data:has(a:contains(b)):not(c)` into the path and the conditions.
fn conditions(s: &str) -> (&str, Vec<(&str, &str)>) {
    let first = s.find(":has(").into_iter().chain(s.find(":not(")).chain(s.find(":contains(")).min().unwrap_or(s.len());
    let (base, mut rest) = s.split_at(first);
    let mut out = vec![];
    while let Some((name, inner)) = rest.strip_prefix(':').and_then(|r| r.split_once('(')) {
        let mut depth = 1;
        let Some(end) = inner.char_indices().find(|(_, c)| {
            depth += i32::from(*c == '(') - i32::from(*c == ')');
            depth == 0
        }) else { break };
        out.push((name, &inner[..end.0]));
        rest = &inner[end.0 + 1..];
    }
    (base, out)
}

fn json_matches(v: &Value, list: &[(&str, &str)]) -> bool {
    list.iter().all(|(name, inner)| {
        let there = || {
            let (p, more) = conditions(inner);
            path(v, p).is_some_and(|x| json_matches(x, &more))
        };
        match *name {
            "contains" => text(v).is_some_and(|t| t.contains(inner.trim_matches(['"', '\'']))),
            "has" => there(),
            "not" => !there(),
            _ => true,
        }
    })
}

fn json_value(block: &Value, row: &Value, parent: &Value, vars: &Vars) -> Option<String> {
    if let Some(t) = text(&block["text"]) {
        return Some(vars.render(&t));
    }
    let found = match block["selector"].as_str().map(|s| vars.render(s)) {
        None => row.clone(),
        Some(s) => {
            let (base, p) = s.strip_prefix("..").map_or((row, s.as_str()), |p| (parent, p));
            let (p, more) = conditions(p);
            path(base, p).filter(|v| json_matches(v, &more))?.clone()
        }
    };
    let found = block["attribute"].as_str().map_or(Some(&found), |a| found.get(a))?;
    let value = text(found)?;
    if block["case"].is_object() {
        let hit = pairs(&block["case"]).find(|(k, _)| k.eq_ignore_ascii_case(&value)).or_else(|| pairs(&block["case"]).find(|(k, _)| *k == "*"));
        return hit.and_then(|(_, v)| text(v)).map(|t| vars.render(&t));
    }
    Some(value)
}

pub fn size(s: &str) -> i64 {
    let s = s.trim().to_lowercase();
    let from = s.find(|c: char| c.is_ascii_digit()).unwrap_or(s.len());
    let end = s[from..].find(|c: char| !(c.is_ascii_digit() || ",.\u{a0} ".contains(c))).map_or(s.len(), |i| from + i);
    let mut n: String = s[from..end].chars().filter(|c| c.is_ascii_digit() || ",.".contains(*c)).collect();
    // The last separator is the decimal one unless it is clearly a thousands one.
    if let Some(i) = n.rfind([',', '.']) {
        let sep = n.as_bytes()[i];
        let many = n.bytes().filter(|b| *b == sep).count() > 1;
        let thousands = many || (sep == b',' && n.len() - i == 4);
        let head: String = n[..i].chars().filter(char::is_ascii_digit).collect();
        let tail = n[i + 1..].to_string();
        n = if thousands { head + &tail } else { format!("{head}.{tail}") };
    }
    let unit = s[end..].trim_start();
    let scale = match unit.chars().next() {
        Some('k') => 1u64 << 10,
        Some('m') => 1 << 20,
        Some('g') => 1 << 30,
        Some('t') => 1 << 40,
        _ => 1,
    };
    (n.parse::<f64>().unwrap_or(0.0) * scale as f64) as i64
}

fn number(s: &str) -> i64 {
    s.chars().filter(|c| !",. \u{a0}".contains(*c)).skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)
}

pub fn root(kind: Kind) -> &'static str {
    if kind == Kind::Movie { "Movies" } else { "TV" }
}

/// The tracker categories as (number, Newznab name, description, default).
pub fn categories(def: &Value) -> Vec<(String, String, String, bool)> {
    let long = list(&def["caps"]["categorymappings"]).iter().map(|c| (text(&c["id"]).unwrap_or_default(), text(&c["cat"]).unwrap_or_default(), text(&c["desc"]).unwrap_or_default(), c["default"] == true));
    let short = pairs(&def["caps"]["categories"]).map(|(id, cat)| (id.clone(), text(cat).unwrap_or_default(), String::new(), false));
    long.chain(short).collect()
}

fn build(def: &Value, base: &Url, vars: &Vars, eval: &dyn Fn(&Value, &Vars) -> Option<String>) -> Option<Release> {
    let (mut vars, mut out, enc) = (vars.clone(), Release::default(), filters::encoding(def));
    let (mut link, mut magnet_url, mut hash, now) = (None, None, None, time::now());
    let map = categories(def);
    for (key, block) in pairs(&def["search"]["fields"]) {
        let (name, append) = key.split_once('|').map_or((key.as_str(), false), |(n, m)| (n, m == "append"));
        let found = eval(block, &vars).filter(|v| !v.is_empty() || block["default"].is_null());
        let value = match found {
            Some(v) => filters::apply(&block["filters"], v, &vars, enc),
            None => match text(&block["default"]) {
                Some(d) => vars.render(&d),
                None => {
                    vars.set(&format!(".Result.{name}"), "");
                    continue;
                }
            },
        };
        let full = || base.join(&value).ok().filter(|u| ["http", "https"].contains(&u.scheme())).map(String::from);
        let mut stored = value.clone();
        match name {
            "title" => {
                let clean = value.split_whitespace().collect::<Vec<_>>().join(" ");
                out.title = if append { format!("{}{}", out.title, if value.starts_with(' ') { format!(" {clean}") } else { clean }) } else { clean };
                stored = out.title.clone();
            }
            "details" | "comments" if !value.is_empty() => {
                if let Some(u) = full() {
                    out.details = out.details.filter(|_| name == "comments").or(Some(u.clone()));
                    stored = u;
                }
            }
            "download" if value.starts_with("magnet:") => magnet_url = Some(value.clone()),
            "download" if !value.is_empty() => {
                link = full();
                stored = link.clone().unwrap_or(value.clone());
            }
            "magnet" if value.starts_with("magnet:") => magnet_url = Some(value.clone()),
            "infohash" => hash = Some(value.trim().to_string()).filter(|h| [32, 40].contains(&h.len()) && h.bytes().all(|b| b.is_ascii_alphanumeric())),
            "size" => {
                out.size = size(&value);
                stored = out.size.to_string();
            }
            "seeders" => out.seeders = Some(number(&value)).filter(|n| *n < 5_000_000).unwrap_or(0),
            "leechers" => out.leechers = Some(number(&value)).filter(|n| *n < 5_000_000).unwrap_or(0),
            "date" => {
                out.date = time::guess(&value, now);
                stored = out.date.map(time::iso).unwrap_or(value.clone());
            }
            "category" | "categorydesc" => {
                for id in value.split(',').map(str::trim) {
                    for (site, cat, desc, _) in map.iter().filter(|c| if name == "category" { c.0 == id } else { c.2.eq_ignore_ascii_case(id) }) {
                        out.site.push(site.clone());
                        let d = desc.to_lowercase();
                        // The tracker category guarantees more than the name: dubbing or a cinema recording.
                        out.dubbed |= d.contains("cz/sk dabing") || d.contains("cz dabing") || d.contains("sk dabing");
                        out.cam |= d.contains("kamera") || d.split(|c: char| !c.is_alphanumeric()).any(|w| w == "cam" || w == "camrip");
                        if !out.categories.contains(cat) {
                            out.categories.push(cat.clone());
                        }
                    }
                }
            }
            _ => {}
        }
        vars.set(&format!(".Result.{name}"), stored);
    }
    let private = def["type"] == "private";
    out.magnet = magnet_url.clone();
    out.download = link.or(magnet_url).or_else(|| hash.filter(|_| !private).map(|h| magnet(&h, &out.title)));
    (!out.title.is_empty() && out.download.is_some()).then_some(out)
}

/// Words of which at least two must be in the name. Some trackers return unrelated results too.
fn and_match(title: &str, query: &str) -> bool {
    let words = |s: &str| s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() > 1 && !["and", "the", "an", "of"].contains(w)).map(String::from).collect::<Vec<_>>();
    let (have, want) = (words(title), words(query));
    want.iter().filter(|w| have.contains(w)).count() >= want.len().min(2)
}

/// Reads the response of one search path.
pub fn releases(def: &Value, response: &Value, body: &str, vars: &Vars, base: &Url) -> Result<Vec<Release>> {
    let search = &def["search"];
    let rows = &search["rows"];
    let selector = vars.render(rows["selector"].as_str().context("The definition has no rows")?);
    let mut out = vec![];
    if response["type"] == "json" {
        if response["noResultsMessage"].as_str().is_some_and(|m| if m.is_empty() { body.trim().is_empty() } else { body.contains(m) }) {
            return Ok(out);
        }
        let v: Value = serde_json::from_str(body).context("The tracker did not return valid JSON")?;
        if rows["count"].is_object() && json_value(&rows["count"], &v, &v, vars).is_none_or(|n| number(&n) < 1) {
            return Ok(out);
        }
        let (at, more) = conditions(&selector);
        for row in list(path(&v, at).unwrap_or(&Value::Null)).iter().filter(|r| json_matches(r, &more)) {
            let inner = match rows["attribute"].as_str() {
                Some(a) => match path(row, a) {
                    Some(x) => x,
                    None => continue,
                },
                None => row,
            };
            let items = if rows["multiple"] == true { list(inner).iter().collect() } else { vec![inner] };
            out.extend(items.into_iter().filter_map(|item| build(def, base, vars, &|b, vars| json_value(b, item, row, vars))));
        }
    } else {
        let is_xml = response["type"] == "xml";
        let body = filters::apply(&search["preprocessingfilters"], body.into(), vars, filters::encoding(def));
        let doc = Document::from(if is_xml { xml(&body) } else { body });
        if is_xml && let Some(e) = matcher("error[description]").and_then(|m| element(&doc.root(), &m)) {
            anyhow::bail!("The source reports: {}", e.attr("description").unwrap_or_default().chars().take(200).collect::<String>());
        }
        let html = Html { doc: &doc, xml: is_xml };
        let m = html.matcher(&selector).context("The row selector is not supported")?;
        let nodes: Vec<NodeRef> = doc.select_matcher(&m).nodes().to_vec();
        let after = rows["after"].as_u64().unwrap_or(0) as usize;
        for chunk in nodes.chunks(after + 1) {
            let row = &chunk[0];
            for more in &chunk[1..] {
                for child in more.children() {
                    row.append_child(&child);
                }
            }
            let Some(mut r) = build(def, base, vars, &|b, vars| html.value(b, row, vars)) else { continue };
            if r.date.is_none() && rows["dateheaders"].is_object() {
                let mut at = row.prev_element_sibling();
                while let Some(node) = at {
                    if let Some(v) = html.value(&rows["dateheaders"], &node, vars) {
                        let v = filters::apply(&rows["dateheaders"]["filters"], v, vars, filters::encoding(def));
                        r.date = time::guess(&v, time::now());
                        break;
                    }
                    at = node.prev_element_sibling();
                }
            }
            out.push(r);
        }
    }
    let query = vars.get(".Query.Q");
    if !query.is_empty() && list(&rows["filters"]).iter().any(|f| f["name"] == "andmatch") {
        out.retain(|r| and_match(&r.title, &query));
    }
    Ok(out)
}

/// Whether the page has an element, for example a link that only a signed-in user sees.
pub fn has(body: &str, selector: &str) -> bool {
    matcher(selector).is_some_and(|m| !Document::from(body).select_matcher(&m).nodes().is_empty())
}

/// The text of the error the tracker showed after signing in.
pub fn login_error(def: &Value, body: &str, vars: &Vars) -> Option<String> {
    let doc = Document::from(body);
    let html = Html { doc: &doc, xml: false };
    list(&def["login"]["error"]).iter().find_map(|e| {
        let block = if e["message"].is_object() { &e["message"] } else { e };
        element(&doc.root(), &*html.matcher(&vars.render(e["selector"].as_str()?))?)?;
        let v = html.value(block, &doc.root(), vars).unwrap_or_default();
        let v = filters::apply(&block["filters"], v, vars, filters::encoding(def));
        Some(v.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect())
    })
}

#[derive(Debug, Default)]
pub struct Form {
    /// The field for the typed out text.
    pub answer: Option<String>,
    pub action: Option<String>,
    pub fields: Vec<(String, String)>,
    /// Values for the address, not for the body.
    pub query: Vec<(String, String)>,
    /// The address of the image that has to be typed out.
    pub captcha: Option<String>,
}

pub fn login_form(def: &Value, body: &str, vars: &Vars) -> Result<Form> {
    let login = &def["login"];
    let doc = Document::from(body);
    let html = Html { doc: &doc, xml: false };
    let find = |s: &str| html.matcher(&vars.render(s)).and_then(|m| element(&doc.root(), &m));
    let form = find(login["form"].as_str().unwrap_or("form")).context("No sign-in form was found on the tracker page")?;
    let mut out = Form { action: form.attr("action").map(|a| a.to_string()), ..Form::default() };
    let nodes = matcher("input[name], select[name], textarea[name]").map(|m| dom_query::Selection::from(form).select_matcher(&m).nodes().to_vec()).unwrap_or_default();
    for n in nodes {
        let name = n.attr("name").unwrap_or_default().to_string();
        let kind = n.attr("type").unwrap_or_default().to_lowercase();
        if (["checkbox", "radio"].contains(&kind.as_str()) && n.attr("checked").is_none()) || ["button", "image", "reset", "file"].contains(&kind.as_str()) {
            continue;
        }
        let value = if n.is("select") {
            matcher("option[selected]").and_then(|m| element(&n, &m)).or_else(|| matcher("option").and_then(|m| element(&n, &m))).and_then(|o| o.attr("value"))
        } else if n.is("textarea") {
            Some(n.text())
        } else {
            n.attr("value")
        };
        out.fields.push((name, value.unwrap_or_default().to_string()));
    }
    let mut put = |name: String, value: String| {
        out.fields.retain(|f| f.0 != name);
        out.fields.push((name, value));
    };
    for (k, v) in pairs(&login["inputs"]) {
        let name = if login["selectors"] == true { find(k).and_then(|n| n.attr("name")).context("The sign-in field was not found")?.to_string() } else { k.clone() };
        put(name, vars.render(&text(v).unwrap_or_default()));
    }
    let pick = |v: &Value| html.value(v, &doc.root(), vars).map(|x| filters::apply(&v["filters"], x, vars, filters::encoding(def)));
    for (k, v) in pairs(&login["selectorinputs"]) {
        match pick(v) {
            Some(x) => put(k.clone(), x),
            None => anyhow::ensure!(v["optional"] == true, "The sign-in page is missing {k}"),
        }
    }
    out.query = pairs(&login["getselectorinputs"]).filter_map(|(k, v)| Some((k.clone(), pick(v)?))).collect();
    out.captcha = login["captcha"]["selector"].as_str().and_then(find).and_then(|n| n.attr("src")).map(|s| s.to_string());
    if login["selectors"] == true && let Some(n) = login["captcha"]["input"].as_str().and_then(find).and_then(|n| n.attr("name")) {
        out.answer = Some(n.to_string());
    } else {
        out.answer = login["captcha"]["input"].as_str().map(String::from);
    }
    Ok(out)
}

/// The value of a block from the whole page.
pub fn pick(def: &Value, block: &Value, body: &str, vars: &Vars) -> Option<String> {
    let doc = Document::from(body);
    let html = Html { doc: &doc, xml: false };
    let v = html.value(block, &doc.root(), vars)?;
    Some(filters::apply(&block["filters"], v, vars, filters::encoding(def))).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn def(extra: Value) -> Value {
        let mut d = json!({"id": "x", "type": "public", "caps": {"categorymappings": [{"id": 1, "cat": "Movies", "desc": "Filmy CZ/SK dabing"}, {"id": 14, "cat": "Movies/Other", "desc": "Filmy Kamera"}, {"id": 16, "cat": "TV", "desc": "TV"}]}});
        d["search"] = extra;
        d
    }

    #[test]
    fn html_rows() {
        let d = def(json!({"rows": {"selector": "table.lista > tbody > tr:has(a[href^=\"download.php?id=\"])", "after": 0, "dateheaders": {"selector": ":has(td.day)"}}, "fields": {
            "category": {"selector": "a[href^=\"t.php?category=\"]", "attribute": "href", "filters": [{"name": "querystring", "args": "category"}]},
            "title": {"selector": "a[href^=\"details\"]", "attribute": "title"},
            "title|append": {"selector": "b.missing", "optional": true},
            "details": {"selector": "a[href^=\"details\"]", "attribute": "href"},
            "download": {"selector": "a[href^=\"download\"]", "attribute": "href"},
            "size": {"selector": "td:nth-child(3)", "filters": [{"name": "regexp", "args": "Velkost (.+?) \\|"}]},
            "seeders": {"selector": "td:nth-child(4)"}, "leechers": {"text": "{{ if .Result.seeders }}7{{ else }}0{{ end }}"},
            "volume": {"case": {"img.free": 0, "*": 1}}}}));
        let body = "<table class=lista><tr><td class=day>25 Dec 2026</td></tr><tr><td><a href='t.php?category=1'>F</a><td><a href='details.php?id=5' title='Pelíšky &amp; spol  (1999)'>x</a> <a href='download.php?id=5&f=a.torrent'>d</a><td>Velkost 1,4 GB | Pridany<td>1.234</tr><tr><td><td><a href='details.php?id=6' title='Bez odkazu'>x</a></table>";
        let got = releases(&d, &Value::Null, body, &Vars::default(), &Url::parse("https://t.eu/torrent/torrents.php").unwrap()).unwrap();
        assert_eq!(got.len(), 1);
        let r = &got[0];
        assert_eq!((r.title.as_str(), r.size, r.seeders, r.leechers), ("Pelíšky & spol (1999)", 1_503_238_553, 1234, 7));
        assert_eq!((r.details.as_deref(), r.download.as_deref()), (Some("https://t.eu/torrent/details.php?id=5"), Some("https://t.eu/torrent/download.php?id=5&f=a.torrent")));
        assert_eq!((r.dubbed, r.cam, r.categories.clone(), r.date.map(time::iso)), (true, false, vec!["Movies".to_string()], Some("2026-12-25T00:00:00Z".into())));
    }

    #[test]
    fn json_and_xml() {
        let base = Url::parse("https://api.x/").unwrap();
        let d = def(json!({"rows": {"selector": "data.movies:has(torrents):not(hidden)", "attribute": "torrents", "multiple": true, "count": {"selector": "data.count"}}, "fields": {
            "title": {"selector": "..name"}, "infohash": {"selector": "hash"}, "size": {"selector": "bytes"}, "seeders": {"selector": "seeds"}, "category": {"text": 14}, "x": {"selector": "free", "case": {"True": 0, "False": 1}}}}));
        let hash = "a".repeat(40);
        let body = json!({"data": {"count": 1, "movies": [{"name": "Film", "torrents": [{"hash": hash, "bytes": 5, "seeds": 2, "free": true}, {"hash": "zle"}]}, {"name": "Skrytý", "hidden": 1, "torrents": [{"hash": hash}]}, {"name": "Prázdny"}]}}).to_string();
        let got = releases(&d, &json!({"type": "json"}), &body, &Vars::default(), &base).unwrap();
        assert_eq!((got.len(), got[0].size, got[0].cam), (1, 5, true));
        assert!(got[0].download.as_ref().unwrap().starts_with(&format!("magnet:?xt=urn:btih:{hash}&dn=Film&tr=")));
        let d = def(json!({"rows": {"selector": "rss > channel > item"}, "fields": {"title": {"selector": "title"}, "download": {"selector": "enclosure", "attribute": "url"}, "details": {"selector": "link"},
            "date": {"selector": "pubDate"}, "size": {"selector": "size"}, "seeders": {"selector": "[name=seeders]", "attribute": "value"}}}));
        let body = "<?xml version=\"1.0\"?><rss xmlns:torznab=\"x\"><channel><title>K</title><link>https://k/</link><item><title><![CDATA[A & B <2>]]></title><link>https://k/1</link><enclosure url=\"https://k/1.torrent\" length=\"5\" type=\"t\"/><pubDate>Sun, 27 Dec 2026 10:00:00 +0000</pubDate><size>2048</size><torznab:attr name=\"seeders\" value=\"9\"/></item><item><title>C</title><enclosure url=\"/2.torrent\"/></item></channel></rss>";
        let got = releases(&d, &json!({"type": "xml"}), body, &Vars::default(), &base).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].title.as_str(), got[0].details.as_deref(), got[0].size, got[0].seeders), ("A & B <2>", Some("https://k/1"), 2048, 9));
        assert_eq!((got[0].date.map(time::iso).as_deref(), got[1].download.as_deref()), (Some("2026-12-27T10:00:00Z"), Some("https://api.x/2.torrent")));
    }

    #[test]
    fn selectors() {
        let doc = Document::from("<table><tr id=a><td><a href='magnet:?xt=1'>m</a></td></tr><tr id=b><td><a href='x'>m</a> 5\u{a0}GB</td></tr></table>");
        let ids = |s: &str| matcher(s).map(|m| doc.select_matcher(&m).nodes().iter().filter_map(|n| n.attr("id")).map(|i| i.to_string()).collect::<String>());
        for (s, want) in [(r#"tr:has(td:has(a[href^="magnet:?xt="]))"#, "a"), (r#"tr[id!="a"]"#, "b"), ("tr:not([border=1])", "ab"), ("tr:has(td:contains(5\\00a0GB))", "b"), ("tr:contains(m)", "ab"), ("tr:has(a):has(td)", "ab")] {
            assert_eq!(ids(s).as_deref(), Some(want), "{s}");
        }
    }

    #[test]
    fn sizes() {
        for (s, want) in [("1.5 GB", 1_610_612_736), ("1,5 GiB", 1_610_612_736), ("1,234.5 MB", 1_294_467_072), ("1.234,5 MB", 1_294_467_072), ("1,234 KB", 1_263_616), ("700", 700), ("", 0), ("nič", 0), ("2 048 kB", 2_097_152)] {
            assert_eq!(size(s), want, "{s}");
        }
    }

    #[test]
    fn form() {
        let d = json!({"login": {"form": "form[action^=\"login\"]", "inputs": {"uid": "{{ .Config.username }}"}, "selectorinputs": {"token": {"selector": "script:contains(\"key: \")", "filters": [{"name": "regexp", "args": "key: '(\\w+)'"}]}}, "error": [{"selector": "font:contains(\"Incorrect\")"}]}});
        let mut v = Vars::default();
        v.set(".Config.username", "ja");
        let f = login_form(&d, "<script>key: 'abc'</script><form action=search></form><form action='login.php?x=1'><input name=uid><input name=keep type=checkbox checked value=1><input name=no type=checkbox><input type=hidden name=csrf value=z></form>", &v).unwrap();
        assert_eq!(f.action.as_deref(), Some("login.php?x=1"));
        assert_eq!(f.fields, [("keep", "1"), ("csrf", "z"), ("uid", "ja"), ("token", "abc")].map(|(a, b)| (a.to_string(), b.to_string())));
        assert_eq!(login_error(&d, "<font>Incorrect  username</font>", &v).as_deref(), Some("Incorrect username"));
        assert_eq!(login_error(&d, "<font>Vitaj</font>", &v), None);
    }
}
