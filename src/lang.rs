//! Interface languages. The source texts are English, every other language has one dictionary in `static/lang/*.txt`.
//! The page is translated as a whole from its source, server messages only when they are sent, so old records follow the language too.

use serde_json::Value;
use std::{collections::HashMap, sync::{LazyLock, OnceLock}};

const APP: &str = concat!(
    include_str!("../static/js/core.js"),
    include_str!("../static/js/dialogs.js"),
    include_str!("../static/js/views.js"),
    include_str!("../static/js/settings.js"),
    include_str!("../static/js/events.js"),
);
const INDEX: &str = include_str!("../static/index.html");

type Pair = (&'static str, &'static str);

#[derive(Default)]
struct Dict {
    /// Exact pieces of the page source.
    raw: Vec<Pair>,
    /// Whole texts of the page, the longest first.
    page: Vec<Pair>,
    exact: HashMap<&'static str, &'static str>,
    /// Messages with a variable part, the most specific first.
    patterns: Vec<(Vec<&'static str>, &'static str)>,
}

/// English is the source and has no dictionary.
const SOURCES: [(&str, &str); 4] = [
    ("sk", include_str!("../static/lang/sk.txt")), ("de", include_str!("../static/lang/de.txt")), ("it", include_str!("../static/lang/it.txt")), ("es", include_str!("../static/lang/es.txt")),
];

struct Lang {
    dict: Dict,
    app: OnceLock<String>,
    index: OnceLock<String>,
}

fn load(source: &'static str) -> Dict {
    let (mut d, mut part) = (Dict::default(), "");
    for line in source.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if line.starts_with('[') && line.ends_with(']') {
            part = line;
            continue;
        }
        let Some((en, to)) = line.split_once(" ⇒ ") else { continue };
        match (part, en.strip_prefix('!')) {
            ("[page]", Some(en)) => d.raw.push((en, to)),
            ("[page]", None) => d.page.push((en, to)),
            _ if en.contains("{}") => d.patterns.push((en.split("{}").collect(), to)),
            _ => { d.exact.insert(en, to); }
        }
    }
    d.page.sort_by_key(|p| std::cmp::Reverse(p.0.len()));
    d.patterns.sort_by_key(|p| std::cmp::Reverse(p.0.iter().map(|x| x.len()).sum::<usize>()));
    d
}

/// A language is prepared when somebody first uses it.
fn get(code: &str) -> Option<&'static Lang> {
    static ALL: [LazyLock<Lang>; 4] = [LazyLock::new(|| make(0)), LazyLock::new(|| make(1)), LazyLock::new(|| make(2)), LazyLock::new(|| make(3))];
    ALL.get(SOURCES.iter().position(|s| s.0 == code)?).map(|l| &**l)
}

fn make(i: usize) -> Lang {
    Lang { dict: load(SOURCES[i].1), app: OnceLock::new(), index: OnceLock::new() }
}

pub fn known(code: &str) -> bool {
    code == "en" || SOURCES.iter().any(|s| s.0 == code)
}

/// The language for TMDB.
pub fn tag(code: &str) -> &'static str {
    match code { "sk" => "sk-SK", "de" => "de-DE", "it" => "it-IT", "es" => "es-ES", _ => "en-US" }
}

/// Translates the page source. A text is replaced only when it is whole: between tags, quotes or inserted values.
fn page(l: &Lang, source: &str) -> String {
    let mut s = source.to_string();
    for (en, to) in &l.dict.raw {
        s = s.replace(en, to);
    }
    // Everything is found first and replaced at once, so that a translation is never translated again.
    let (mut taken, mut found) = (vec![false; s.len()], vec![]);
    for (en, to) in &l.dict.page {
        for (at, _) in s.match_indices(en) {
            let end = at + en.len();
            let before = s[..at].trim_end_matches(' ').chars().next_back();
            let after = s[end..].trim_start_matches(' ').chars().next();
            if !taken[at] && !taken[end - 1] && before.is_some_and(|c| ">'\"`}".contains(c)) && after.is_some_and(|c| "<'\"`$".contains(c)) {
                taken[at..end].fill(true);
                found.push((at, end, to));
            }
        }
    }
    found.sort_unstable();
    let (mut out, mut from) = (String::with_capacity(s.len() + s.len() / 8), 0);
    for (at, end, to) in found {
        out.push_str(&s[from..at]);
        out.push_str(to);
        from = end;
    }
    out + &s[from..]
}

pub fn app(code: &str) -> &'static str {
    get(code).map_or(APP, |l| l.app.get_or_init(|| page(l, APP)).as_str())
}

pub fn index(code: &str) -> &'static str {
    get(code).map_or(INDEX, |l| l.index.get_or_init(|| page(l, INDEX)).as_str())
}

/// The variable parts of a text, if it matches the pattern.
fn captures<'a>(parts: &[&str], text: &'a str) -> Option<Vec<&'a str>> {
    let (first, rest) = parts.split_first()?;
    let (last, middle) = rest.split_last()?;
    let mut s = text.strip_prefix(first)?;
    let mut out = vec![];
    for m in middle {
        let (a, b) = s.split_once(m)?;
        out.push(a);
        s = b;
    }
    out.push(s.strip_suffix(last)?);
    out.iter().all(|c| !c.is_empty()).then_some(out)
}

fn fill(en: &str, values: &[String]) -> String {
    let (mut out, mut rest, mut next) = (String::new(), en, 0);
    while let Some((a, b)) = rest.split_once('{') {
        let Some((n, b)) = b.split_once('}') else { break };
        out.push_str(a);
        let i = n.parse::<usize>().map_or(next, |n| n.saturating_sub(1));
        next += 1;
        out.push_str(values.get(i).map_or("", String::as_str));
        rest = b;
    }
    out + rest
}

fn find(l: &Lang, text: &str, depth: u8) -> Option<String> {
    if let Some(en) = l.dict.exact.get(text) {
        return Some(en.to_string());
    }
    if depth == 0 && let Some((_, en)) = l.dict.page.iter().find(|p| p.0 == text) {
        return Some(en.to_string());
    }
    if depth > 4 {
        return None;
    }
    static NUMBER: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^\d+(\.\d+)?$").expect("valid regex"));
    let number = &*NUMBER;
    for (parts, en) in &l.dict.patterns {
        let Some(values) = captures(parts, text) else { continue };
        let values: Vec<String> = values.into_iter().map(|v| {
            if number.is_match(v) { v.replace('.', ",") } else { find(l, v, depth + 1).unwrap_or_else(|| v.into()) }
        }).collect();
        return Some(fill(en, &values));
    }
    // A chain of causes: "what failed: why".
    let (a, b) = text.split_once(": ")?;
    match (find(l, a, depth + 1), find(l, b, depth + 1)) {
        (None, None) => None,
        (x, y) => Some(format!("{}: {}", x.as_deref().unwrap_or(a), y.as_deref().unwrap_or(b))),
    }
}

/// A text the dictionary does not know stays as it is.
pub fn tr(code: &str, text: &str) -> String {
    get(code).and_then(|l| find(l, text, 0)).unwrap_or_else(|| text.into())
}

/// Response fields that hold a server text and not the name of a title or a file.
const FIELDS: [&str; 15] = ["categories", "description", "error", "message", "text", "problem", "area", "reason", "reasons", "rejections", "notes", "label", "tier", "tiers", "summary"];

fn all(code: &str, v: &mut Value) {
    match v {
        Value::String(s) => *s = tr(code, s),
        Value::Array(a) => a.iter_mut().for_each(|x| all(code, x)),
        Value::Object(_) => json(code, v, false),
        _ => {}
    }
}

/// Translates a response in place. `names` is for responses where the server also decides the item names.
pub fn json(code: &str, v: &mut Value, names: bool) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(|x| json(code, x, names)),
        Value::Object(o) => {
            for (k, x) in o {
                match (k.as_str(), &mut *x) {
                    // The database keeps the list of genres as text.
                    ("genres", Value::String(s)) => {
                        if let Ok(mut l) = serde_json::from_str::<Value>(s) {
                            all(code, &mut l);
                            *s = l.to_string();
                        }
                    }
                    ("genres", x) => all(code, x),
                    // One person can have several jobs in the crew.
                    ("role", Value::String(s)) => *s = s.split(", ").map(|r| tr(code, r)).collect::<Vec<_>>().join(", "),
                    ("summary", Value::String(s)) => *s = s.split(", ").map(|p| p.split(" + ").map(|l| tr(code, l)).collect::<Vec<_>>().join(" + ")).collect::<Vec<_>>().join(", "),
                    ("name", x) if names => all(code, x),
                    (k, x) if FIELDS.contains(&k) => all(code, x),
                    (_, x) => json(code, x, names),
                }
            }
        }
        _ => {}
    }
}

/// The first browser language we know.
pub fn preferred(accept: &str) -> &'static str {
    let mut codes = accept.split(',').map(|l| l.trim().split(['-', ';']).next().unwrap_or_default().to_lowercase());
    codes.find_map(|c| if c == "en" { Some("en") } else if c == "cs" { Some("sk") } else { SOURCES.iter().find(|s| s.0 == c).map(|s| s.0) }).unwrap_or("en")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn code(s: &str) -> String {
        s.lines().map(|l| if l.trim_start().starts_with("//") { "" } else { l.split(" // ").next().unwrap() }).collect::<Vec<_>>().join("\n")
    }

    /// Texts that are the same in every language: names, addresses and texts only for the log.
    const SAME: &str = include_str!("../static/lang/same.txt");

    fn sentence(t: &str) -> bool {
        let words = t.split_whitespace().filter(|w| w.len() > 1 && w.chars().all(|c| c.is_ascii_lowercase() || ",.:".contains(c))).count();
        t.contains(' ') && words > 0 && t.trim_start_matches(['{', '}', ':', ' ']).starts_with(|c: char| c.is_ascii_uppercase())
    }

    #[test]
    fn page_is_fully_covered() {
        let both = code(&format!("{APP}\n{INDEX}"));
        let l = get("sk").unwrap();
        for (en, _) in l.dict.raw.iter().chain(&l.dict.page) {
            assert!(both.contains(en), "unused in the dictionary: {en}");
        }
        // An exact piece must not reach into a text that has a translation of its own.
        for (raw, _) in &l.dict.raw {
            for (en, _) in &l.dict.page {
                for (a, b) in [('>', '<'), ('}', '<'), ('\'', '\''), ('>', '$'), ('}', '$'), ('`', '`'), ('}', '`')] {
                    let whole = format!("{a}{en}{b}");
                    assert!(!whole.contains(raw) || !both.contains(&whole), "{raw} would change {whole}");
                }
            }
        }
        let text = regex::Regex::new(r#">([^<>$`{}"]*[A-Za-z]{2}[^<>$`{}"]*)<|'([^'\n]*)'"#).unwrap();
        let known: BTreeSet<&str> = l.dict.page.iter().map(|p| p.0.trim()).chain(SAME.lines()).collect();
        let open: BTreeSet<&str> = text.captures_iter(&both).filter_map(|c| {
            let t = c.get(1).map(|m| m.as_str().trim()).or_else(|| c.get(2).map(|m| m.as_str().trim()).filter(|t| sentence(t)))?;
            (!known.contains(t) && !t.contains(['=', '(', ';', '&']) && !l.dict.raw.iter().any(|r| r.0.contains(t))).then_some(t)
        }).collect();
        assert!(open.is_empty(), "without a translation ({}):\n{}", open.len(), open.into_iter().collect::<Vec<_>>().join("\n"));
    }

    /// The names of settings, addresses and the like must stay the same in every language.
    #[test]
    fn code_values_are_not_translated() {
        let code = regex::Regex::new(r#"\b(?:sw|field|on|api)\('[^']*'|\b(?:name|id|data-[a-z]+|value)="[^"$]*"|send\('[A-Z]+', '[^']*'"#).unwrap();
        let all = |s: &str| code.find_iter(s).map(|m| m.as_str().to_string()).collect::<Vec<_>>();
        for (l, _) in SOURCES {
            assert_eq!(all(app(l)), all(APP), "{l}");
        }
    }

    #[test]
    fn server_messages_are_covered() {
        let (text, hole) = (regex::Regex::new(r#""((?:[^"\\]|\\.)*)""#).unwrap(), regex::Regex::new(r"\{[^{}]*\}").unwrap());
        let same: BTreeSet<&str> = SAME.lines().collect();
        let mut open = BTreeSet::new();
        let mut dirs = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                    continue;
                }
                let file = p.file_name().unwrap().to_string_lossy().into_owned();
                if file == "tests.rs" || file == "lang.rs" || !file.ends_with(".rs") {
                    continue;
                }
                let s = std::fs::read_to_string(&p).unwrap();
                for l in code(s.split("#[cfg(test)]").next().unwrap()).lines().filter(|l| !["println!", ".expect(", "sqlx::", "query"].iter().any(|w| l.contains(w))) {
                    for c in text.captures_iter(l) {
                        let t = c[1].replace("\\\"", "\"");
                        let sample = hole.replace_all(&t.replace("{{", "").replace("}}", ""), "7").into_owned();
                        if sentence(&t) && !["SELECT ", "DELETE ", "INSERT ", "UPDATE "].iter().any(|w| t.starts_with(w)) && find(get("sk").unwrap(), &sample, 0).is_none() && !same.contains(t.as_str()) {
                            open.insert(format!("{file}: {t}"));
                        }
                    }
                }
            }
        }
        assert!(open.is_empty(), "without a translation ({}):\n{}", open.len(), open.into_iter().collect::<Vec<_>>().join("\n"));
    }

    /// Every language must have exactly the same texts and the same number of values in them.
    #[test]
    fn languages_are_complete() {
        let hole = regex::Regex::new(r"\{[^{}]*\}").unwrap();
        let first = &get("sk").unwrap().dict;
        for (code, _) in &SOURCES {
            let d = &get(code).unwrap().dict;
            let same = |what: &str, a: Vec<String>, b: Vec<String>| {
                let set = |v: &[String]| v.iter().cloned().collect::<BTreeSet<_>>();
                let (x, y) = (set(&a), set(&b));
                assert!(x == y, "{code} {what}: missing {:?}, extra {:?}", x.difference(&y).take(10).collect::<Vec<_>>(), y.difference(&x).take(10).collect::<Vec<_>>());
            };
            let keys = |p: &[Pair]| p.iter().map(|x| x.0.to_string()).collect::<Vec<_>>();
            same("page", keys(&first.page), keys(&d.page));
            same("raw", keys(&first.raw), keys(&d.raw));
            same("exact", first.exact.keys().map(|k| k.to_string()).collect(), d.exact.keys().map(|k| k.to_string()).collect());
            same("patterns", first.patterns.iter().map(|p| p.0.join("{}")).collect(), d.patterns.iter().map(|p| p.0.join("{}")).collect());
            for (en, to) in &d.page {
                assert!(!to.contains(['\'', '"', '`', '<', '\\']) && !to.contains("${"), "{code}: the translation would break the source: {to}");
                assert!(!to.trim().is_empty(), "{code}: empty {en}");
            }
            for (parts, to) in &d.patterns {
                assert_eq!(parts.len() - 1, hole.find_iter(to).count(), "{code}: {to}");
            }
            assert!(app(code).contains("addEventListener") && index(code).contains(&format!("lang=\"{code}\"")));
        }
    }

    #[test]
    fn messages_are_translated() {
        assert_eq!(tr("sk", "The category was not changed: qBittorrent does not answer"), "Kategória sa nezmenila: qBittorrent neodpovedá");
        assert_eq!(tr("sk", "Searching for Severance, season 2"), "Hľadám Severance, 2. séria");
        assert_eq!(tr("sk", "8.3 TB free"), "voľné 8,3 TB");
        assert_eq!(tr("sk", "40 files are missing from /tv at once, nothing was changed. Check that the disk is mounted."), "V /tv chýba naraz 40 súborov, nič som nezmenil. Skontroluj, či je disk pripojený.");
        assert_eq!(tr("sk", "House: nothing new"), "House: nič nové");
        assert_eq!(tr("sk", "Something else entirely"), "Something else entirely");
        assert_eq!(tr("en", "Director"), "Director");
        let mut v = serde_json::json!({"title": "Sound", "name": "Status", "genres": "[\"Action\"]", "role": "Director, Screenplay", "items": [{"text": "Answers", "name": "Sound"}]});
        json("sk", &mut v, false);
        assert_eq!(v, serde_json::json!({"title": "Sound", "name": "Status", "genres": "[\"Akčný\"]", "role": "Réžia, Scenár", "items": [{"text": "Odpovedá", "name": "Sound"}]}));
        let mut v = serde_json::json!({"summary": "1080p, WEB-DL, Czech + Slovak"});
        json("sk", &mut v, false);
        assert_eq!(v["summary"], "1080p, WEB-DL, čeština + slovenčina");
        assert_eq!((preferred("sk-SK,sk;q=0.9,en"), preferred("cs"), preferred("de-DE,en;q=0.5"), preferred("fr,en;q=0.5,es"), preferred("")), ("sk", "sk", "de", "en", "en"));
    }
}
