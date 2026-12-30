//! Trackers described by definitions in the Cardigann format. Written from the public description of the format.
//! Both the definitions and the tracker responses are foreign input: an error in them must not bring the server down.

pub mod catalog;
pub mod client;
mod filters;
mod guard;
pub mod parse;
mod template;
pub mod time;

use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};

/// How a tracker should be used. The sign-in data is separate.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Options {
    pub rss: bool,
    pub auto: bool,
    pub manual: bool,
    /// 1 is the highest. It decides between equally good releases.
    pub priority: i64,
    /// The tracker categories, empty means all movie and series ones.
    pub categories: Vec<String>,
    /// Without a value the common setting applies.
    pub min_seeders: Option<i64>,
    pub searches_per_day: Option<i64>,
    pub grabs_per_day: Option<i64>,
    pub timeout: i64,
    pub magnet: bool,
    /// Go through the proxy from the settings.
    pub proxy: bool,
    pub seed_ratio: Option<f64>,
    pub seed_hours: Option<f64>,
}

impl Default for Options {
    fn default() -> Self {
        Self { rss: true, auto: true, manual: true, priority: 25, categories: vec![], min_seeders: None, searches_per_day: None, grabs_per_day: None, timeout: 45, magnet: false, proxy: false, seed_ratio: None, seed_hours: None }
    }
}

impl Options {
    pub fn check(&self) -> Result<()> {
        ensure!((1..=50).contains(&self.priority), "The priority must be 1 to 50");
        ensure!((5..=180).contains(&self.timeout), "The time limit must be 5 to 180 seconds");
        ensure!([self.min_seeders, self.searches_per_day, self.grabs_per_day].into_iter().flatten().all(|n| n >= 0), "The value must not be negative");
        ensure!([self.seed_ratio, self.seed_hours].into_iter().flatten().all(|n| n.is_finite() && n >= 0.0), "The value must not be negative");
        Ok(())
    }

    pub(crate) fn allows(&self, u: Use) -> bool {
        match u {
            Use::Rss => self.rss,
            Use::Auto => self.auto,
            Use::Manual => self.manual,
        }
    }
}

/// Common network settings.
#[derive(Debug, Clone, Default)]
pub struct Net {
    pub proxy: String,
    pub flaresolverr: String,
}

/// Why the search runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Use {
    Rss,
    Auto,
    Manual,
}

impl Use {
    pub fn name(self) -> &'static str {
        match self {
            Use::Rss => "rss",
            Use::Auto => "auto",
            Use::Manual => "manual",
        }
    }
}

/// Converts YAML to JSON keeping the order. The order of the fields matters.
pub fn load(text: &str) -> Result<Value> {
    let yaml: serde_yaml_ng::Value = serde_yaml_ng::from_str(text).context("The definition cannot be read")?;
    let v = json(yaml);
    for key in ["id", "name"] {
        ensure!(v[key].is_string(), "The definition is missing {key}");
    }
    ensure!(v["links"][0].is_string() && v["search"]["fields"].is_object() && v["search"]["rows"].is_object(), "The definition is incomplete");
    Ok(v)
}

fn json(v: serde_yaml_ng::Value) -> Value {
    use serde_yaml_ng::Value as Y;
    match v {
        Y::Null => Value::Null,
        Y::Bool(b) => b.into(),
        Y::Number(n) => n.as_i64().map(Value::from).or_else(|| n.as_f64().map(Value::from)).unwrap_or(Value::Null),
        Y::String(s) => s.into(),
        Y::Sequence(s) => s.into_iter().map(json).collect(),
        Y::Mapping(m) => Value::Object(m.into_iter().filter_map(|(k, v)| Some((text(&json(k))?, json(v)))).collect::<Map<_, _>>()),
        Y::Tagged(t) => json(t.value),
    }
}

/// A simple value as text. True and false have the form the definitions expect.
fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "True" } else { "False" }.into()),
        Value::Array(a) => Some(a.iter().filter_map(text).collect::<Vec<_>>().join(",")),
        _ => None,
    }
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn pairs(v: &Value) -> impl Iterator<Item = (&String, &Value)> {
    v.as_object().into_iter().flatten()
}

/// Expressions and selectors repeat for every row, so they are compiled only once.
struct Memo<T>(std::cell::RefCell<std::collections::HashMap<String, Option<std::rc::Rc<T>>>>);

impl<T> Memo<T> {
    fn new() -> Self {
        Self(Default::default())
    }

    fn get(&self, key: &str, make: impl FnOnce() -> Option<T>) -> Option<std::rc::Rc<T>> {
        if let Some(v) = self.0.borrow().get(key) {
            return v.clone();
        }
        let v = make().map(std::rc::Rc::new);
        let mut all = self.0.borrow_mut();
        // Templates can keep producing new texts, the memory must not grow forever.
        if all.len() > 2000 {
            all.clear();
        }
        all.insert(key.into(), v.clone());
        v
    }
}

fn regex(pattern: &str) -> Option<std::rc::Rc<fancy_regex::Regex>> {
    thread_local!(static DONE: Memo<fancy_regex::Regex> = Memo::new());
    DONE.with(|d| d.get(pattern, || {
        // A way of writing classes that only .NET knows.
        let fixed = pattern.replace(r"\p{IsCJKUnifiedIdeographs}", r"\p{Han}").replace(r"[\s-_]", r"[\s\-_]").replace(r"?@[\]", r"?@\[\]");
        fancy_regex::RegexBuilder::new(&fixed).backtrack_limit(200_000).build().ok()
    }))
}
