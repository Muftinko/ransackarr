//! Value filters from the definitions.

use super::{list, regex, template::Vars, text, time};
use serde_json::Value;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

pub fn replace_all(r: &fancy_regex::Regex, s: &str, with: &str) -> String {
    // `$1abc` is group 1 and a text in .NET, here it would be the group "1abc".
    let mut fixed = String::new();
    let mut c = with.chars().peekable();
    while let Some(x) = c.next() {
        fixed.push(x);
        if x == '$' && c.peek().is_some_and(char::is_ascii_digit) {
            fixed.push('{');
            while let Some(d) = c.next_if(char::is_ascii_digit) {
                fixed.push(d);
            }
            fixed.push('}');
        }
    }
    r.try_replacen(s, 0, fixed.as_str()).map_or_else(|_| s.to_string(), |x| x.into_owned())
}

pub fn encode(s: &str, encoding: &'static encoding_rs::Encoding) -> String {
    let (bytes, ..) = encoding.encode(s);
    bytes.iter().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => char::from(*b).to_string(),
        b' ' => "+".into(),
        b => format!("%{b:02X}"),
    }).collect()
}

pub fn decode(s: &str, encoding: &'static encoding_rs::Encoding) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (b[i], hex) {
            (b'%', Some(x)) => {
                out.push(x);
                i += 2;
            }
            (b'+', _) => out.push(b' '),
            (x, _) => out.push(x),
        }
        i += 1;
    }
    encoding.decode_without_bom_handling(&out).0.into_owned()
}

pub fn html_decode(s: &str) -> String {
    dom_query::Document::fragment(s.replace('<', "&lt;")).text().to_string()
}

pub fn encoding(def: &Value) -> &'static encoding_rs::Encoding {
    def["encoding"].as_str().and_then(|e| encoding_rs::Encoding::for_label(e.as_bytes())).unwrap_or(encoding_rs::UTF_8)
}

fn validate(s: &str, allowed: &str) -> String {
    let words = |s: &str| s.split([',', ' ', '/', ')', '(', '.', ';', '[', ']', '"', '|', ':']).map(str::trim).filter(|w| !w.is_empty()).map(String::from).collect::<Vec<_>>();
    let have: Vec<String> = words(s).iter().map(|w| w.to_lowercase()).collect();
    let whole = s.to_lowercase();
    words(allowed).into_iter().filter(|w| have.contains(&w.to_lowercase()) || (w.contains('_') && whole.contains(&w.to_lowercase().replace('_', " ")))).map(|w| w.replace('_', " ")).collect::<Vec<_>>().join(", ")
}

pub fn apply(filters: &Value, mut s: String, vars: &Vars, enc: &'static encoding_rs::Encoding) -> String {
    for f in list(filters) {
        let args: Vec<String> = match &f["args"] {
            Value::Array(a) => a.iter().map(|x| text(x).unwrap_or_default()).collect(),
            Value::Null => vec![],
            x => vec![text(x).unwrap_or_default()],
        };
        let arg = |i: usize| args.get(i).map_or("", String::as_str);
        let now = time::now();
        s = match f["name"].as_str().unwrap_or_default() {
            "querystring" => {
                let query = s.split_once('?').map_or(s.as_str(), |x| x.1).split('#').next().unwrap_or_default();
                query.split(['&', ';']).filter_map(|p| p.split_once('=')).find(|p| p.0 == arg(0)).map(|p| decode(p.1, enc)).unwrap_or_default()
            }
            "prepend" => vars.render(arg(0)) + &s,
            "append" => s + &vars.render(arg(0)),
            "tolower" => s.to_lowercase(),
            "toupper" => s.to_uppercase(),
            "replace" if !arg(0).is_empty() => s.replace(arg(0), &vars.render(arg(1))),
            "split" => {
                let parts: Vec<&str> = arg(0).chars().next().map_or(vec![s.as_str()], |c| s.split(c).collect());
                let n: i64 = arg(1).parse().unwrap_or(0);
                let i = if n < 0 { n + parts.len() as i64 } else { n };
                usize::try_from(i).ok().and_then(|i| parts.get(i)).copied().unwrap_or_default().to_string()
            }
            "trim" => arg(0).chars().next().map_or(s.trim(), |c| s.trim_matches(c)).to_string(),
            "regexp" => regex(arg(0)).and_then(|r| r.captures(&s).ok().flatten().and_then(|c| c.get(1)).map(|m| m.as_str().to_string())).unwrap_or_default(),
            "re_replace" => regex(arg(0)).map(|r| replace_all(&r, &s, &vars.render(arg(1)))).unwrap_or(s),
            "validate" => validate(&s, arg(0)),
            "dateparse" | "timeparse" => time::parse(&s, arg(0), now).map(time::iso).unwrap_or(s),
            "timeago" | "reltime" => time::ago(&s, now).map(time::iso).unwrap_or(s),
            "fuzzytime" => time::guess(&s, now).map(time::iso).unwrap_or(s),
            "htmldecode" => html_decode(&s),
            "htmlencode" => s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;"),
            "urldecode" => decode(&s, enc),
            "urlencode" => encode(&s, enc),
            "validfilename" => s.replace(['/', '\0'], "_"),
            "diacritics" => s.nfd().filter(|c| !is_combining_mark(*c)).nfc().collect(),
            "jsonjoinarray" => serde_json::from_str::<Value>(&s).ok().and_then(|v| super::parse::path(&v, arg(0)).map(|x| list(x).iter().filter_map(text).collect::<Vec<_>>().join(arg(1)))).unwrap_or_default(),
            _ => s,
        };
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn filters() {
        let utf = encoding_rs::UTF_8;
        for (f, s, want) in [
            (json!([{"name": "querystring", "args": "category"}]), "torrents.php?category=16&x=1", "16"),
            (json!([{"name": "re_replace", "args": ["(\\d{2})x(\\d{2})", "S$1E$2"]}]), "12x45", "S12E45"),
            (json!([{"name": "regexp", "args": "Velkost (.+?) \\|"}]), "Velkost 1.4 GB | Pridany", "1.4 GB"),
            (json!([{"name": "split", "args": ["/", -2]}, {"name": "append", "args": "!"}]), "sub/45/0", "45!"),
            (json!([{"name": "diacritics", "args": "replace"}, {"name": "toupper"}]), "Pelíšky", "PELISKY"),
            (json!([{"name": "validate", "args": "Drama, Science_Fiction, Horor"}]), "Science Fiction / Drama", "Drama, Science Fiction"),
            (json!([{"name": "htmldecode"}, {"name": "replace", "args": ["", "x"]}]), "a &amp; b <i>", "a & b <i>"),
            (json!([{"name": "urlencode"}]), "a b&č", "a+b%26%C4%8D"),
            (json!([{"name": "neznamy"}, {"name": "re_replace", "args": ["(", "x"]}]), "ok", "ok"),
        ] {
            assert_eq!(apply(&f, s.into(), &Vars::default(), utf), want, "{f}");
        }
        assert_eq!(decode("%8E+%zz%", encoding_rs::WINDOWS_1250), "Ž %zz%");
    }
}
