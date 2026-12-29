//! File names by a pattern the user sets.

use crate::{decide::resolution, parser, probe::Media};
use anyhow::{Result, ensure};
use std::sync::LazyLock;

pub const MOVIE: &str = "{title} ({year}) [{resolution}]";
pub const EPISODE: &str = "{title} - S{season}E{episode}";
const KNOWN: [&str; 12] = ["title", "year", "season", "episode", "name", "quality", "resolution", "source", "codec", "hdr", "languages", "group"];

static TOKEN: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\{([^{}]*)\}").expect("valid regex"));
static EMPTY: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\[[\s,-]*\]|\([\s,-]*\)").expect("valid regex"));
static EDGES: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"([\[(])[\s,-]+|[\s,-]+([\])])").expect("valid regex"));
static SPACES: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s{2,}").expect("valid regex"));

/// What we know about a file. An empty value disappears from the pattern together with its brackets.
#[derive(Debug, Default, Clone)]
pub struct Fields {
    pub title: String,
    pub year: Option<i64>,
    pub season: i64,
    pub episodes: Vec<i64>,
    pub name: Option<String>,
    /// The way the database writes it, for example "WEB-DL-1080p".
    pub quality: String,
    /// A JSON list from the database.
    pub languages: String,
    pub codec: Option<String>,
    pub hdr: Vec<String>,
    pub group: Option<String>,
}

impl Fields {
    pub fn with(mut self, media: Option<&Media>, old: &str) -> Self {
        let r = parser::parse(old);
        self.codec = media.and_then(|m| m.video.clone()).or(r.codec.map(String::from));
        self.hdr = media.map(|m| m.hdr.clone()).unwrap_or_default();
        self.group = r.group;
        self
    }

    fn value(&self, token: &str) -> String {
        let res = resolution(&self.quality);
        match token {
            "title" => self.title.clone(),
            "year" => self.year.map(|y| y.to_string()).unwrap_or_default(),
            "season" => format!("{:02}", self.season),
            "episode" => self.episodes.iter().map(|e| format!("{e:02}")).collect::<Vec<_>>().join("E"),
            "name" => self.name.clone().unwrap_or_default(),
            "quality" => self.quality.replace("Unknown", ""),
            "resolution" => if res > 0 { format!("{res}p") } else { String::new() },
            "source" => self.quality.replace("Unknown", "").replace(&format!("{res}p"), "").trim_matches('-').to_string(),
            "codec" => self.codec.clone().unwrap_or_default(),
            "hdr" => self.hdr.join(" "),
            "languages" => serde_json::from_str::<Vec<String>>(&self.languages).unwrap_or_default().iter()
                .map(|l| match l.as_str() { "Czech" => "CZ".into(), "Slovak" => "SK".into(), "English" => "EN".into(), x => x.chars().take(2).collect::<String>().to_uppercase() })
                .collect::<Vec<_>>().join("-"),
            "group" => self.group.clone().unwrap_or_default(),
            _ => String::new(),
        }
    }
}

/// The name without the extension.
pub fn render(pattern: &str, f: &Fields) -> String {
    let text = TOKEN.replace_all(pattern, |c: &regex::Captures| f.value(&c[1]));
    let text: String = text.replace(": ", " - ").chars().filter(|c| !c.is_control() && !"/\\:*?\"<>|".contains(*c)).collect();
    let text = EMPTY.replace_all(&text, "");
    let text = EDGES.replace_all(&text, "$1$2");
    SPACES.replace_all(&text, " ").trim_matches([' ', '-', '.', '_']).to_string()
}

pub fn check(pattern: &str, movie: bool) -> Result<()> {
    ensure!(pattern.len() <= 200 && !pattern.contains(['/', '\\']), "The name pattern must not contain a slash or be longer than 200 characters");
    for c in TOKEN.captures_iter(pattern) {
        ensure!(KNOWN.contains(&&c[1]), "The name pattern does not know {{{}}}", &c[1]);
    }
    ensure!(!TOKEN.replace_all(pattern, "").contains(['{', '}']), "A bracket is missing in the name pattern");
    ensure!(pattern.contains("{title}"), "The name pattern must contain {{title}}");
    if !movie {
        // It must be possible to tell from the name which episode it is.
        let sample = Fields { title: "Test".into(), season: 3, episodes: vec![4, 5], quality: "WEB-DL-1080p".into(), ..Default::default() };
        ensure!(crate::library::episode_of(&format!("x/{}.mkv", render(pattern, &sample))) == Some((3, vec![4, 5])), "The episode pattern must contain S{{season}}E{{episode}}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_a_pattern() {
        let f = Fields { title: "Dune: Part Two".into(), year: Some(2024), season: 1, episodes: vec![2, 3], quality: "WEB-DL-2160p".into(), languages: r#"["Czech","English"]"#.into(), codec: Some("HEVC".into()), ..Default::default() };
        assert_eq!(render(MOVIE, &f), "Dune - Part Two (2024) [2160p]");
        assert_eq!(render(EPISODE, &f), "Dune - Part Two - S01E02E03");
        assert_eq!(render("{title} [{source}] [{hdr}] [{codec} {languages}] - {name}", &f), "Dune - Part Two [WEB-DL] [HEVC CZ-EN]");
        // An unknown value does not leave a space by the bracket.
        assert_eq!(render("{title} [{resolution} {hdr}] [{hdr} - {codec}]", &f), "Dune - Part Two [2160p] [HEVC]");
        assert_eq!(render(MOVIE, &Fields { title: "A/B?".into(), ..Default::default() }), "AB");
        for (p, movie) in [(MOVIE, true), (EPISODE, false), ("{title} S{season}E{episode} {name} [{quality}]", false)] {
            check(p, movie).unwrap();
        }
        for (p, movie) in [("{title}/{year}", true), ("{nieco} {title}", true), ("{year}", true), ("{title} {year", true), ("{title} {episode}", false), ("{title}", false)] {
            assert!(check(p, movie).is_err(), "{p}");
        }
    }
}
