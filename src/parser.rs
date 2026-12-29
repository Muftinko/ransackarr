//! Parsing a release name: picks the title, year, episodes, quality and languages from free text.

use regex::{Captures, Regex};
use serde::Serialize;
use std::sync::LazyLock;

macro_rules! re {
    ($name:ident, $src:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($src).expect("valid regex"));
    };
}

re!(EXT, r"(?i)\.(mkv|mp4|avi|m4v|ts|mov|wmv|mpg|torrent)$");
re!(EPISODE, r"(?i)\bS(\d{1,2})[ .-]?E(\d{1,3})\b(?:-E?(\d{1,3})\b)?");
re!(EPISODE_CHAIN, r"(?i)\bS(\d{1,2})((?:E\d{1,3}){2,})\b");
re!(EPISODE_X, r"\b(\d{1,2})x(\d{2,3})\b");
re!(SEASON, r"(?i)\bS(\d{1,2})(?:-S?(\d{1,2}))?\b");
re!(SEASON_WORD, r"(?i)\b(?:season|s[eé]ri[ae]|[řr]ada)\s(\d{1,2})(?:-(\d{1,2}))?\b");
re!(SEASON_ORD, r"(?i)\b(\d{1,2})(?:-(\d{1,2}))?\.\s?(?:s[eé]ri[ae]|[řr]ada|sez[oó]na)\b");
re!(YEAR_PAREN, r"\(((?:19|20)\d{2})\)");
re!(YEAR, r"\b((?:19|20)\d{2})\b");
re!(TECH, r"(?i)\b(?:\d{3,4}[pi](?:hd)?|4k|3d|uhd\w*|full ?hd|web-?dl|web-?rip|blu-?ray|b[dr]-?rip|bdremux|remux|hdtv|dvd-?rip|dvd|tv-?rip|hdr\w*|hevc|hvec|[xh][ .]?26[45]|xvid|divx|telesync|telecine)\b");
re!(TECH_CASED, r"\b(?:WEB|CAM|HDCAM|CAMRip|TS|HDTS|TC|CZ|SK|EN)\b");
re!(LANG_GROUP, r"(?i)[(\[]\s*(?:cz|sk|en|eng)\b");

re!(RES, r"(?i)\b(2160|1080|720|576|480)[pi](?:hd)?\b");
re!(UHD, r"(?i)\b(?:4k|uhd\w*)");
re!(THREE_D, r"(?i)\b3d\b");
re!(FULLHD, r"(?i)\bfull ?hd\b");
re!(CAM, r"\b(?:CAM|HDCAM|CAMRip|TS|HDTS|TC|(?i:telesync|telecine))\b");
re!(REMUX, r"(?i)remux\b");
re!(WEBRIP, r"(?i)\bweb-?rip\b");
re!(WEBDL, r"(?i)\bweb-?dl\b|\bweb\b");
re!(BLURAY, r"(?i)\b(?:blu-?ray|b[dr]-?rip)\b");
re!(HDTV, r"(?i)\b(?:hdtv|tv-?rip)\b");
re!(DVD, r"(?i)\bdvd(?:-?rip)?\b");
re!(HEVC, r"(?i)\b(?:hevc|hvec|[xh][ .]?265)\b");
re!(AVC, r"(?i)\b[xh][ .]?264\b");
re!(HDR, r"(?i)hdr");
re!(DV, r"(?i)\bdv\b|hdrdv|dolby ?vision");
re!(LANG_JOINED, r"(?i)\b(?:cz|sk|en){2,3}\b");
re!(LANG, r"(?:(?i)\b(?:cz|cze|cs|czech|česky|cesky|sk|svk|slovak|slovensky|en|eng|english|german|polish|hungarian|french|truefrench|italian|spanish|castellano))\b|\b(?:DE|GER|PL|HU|FR|ITA|ESP|SPA)\b");
re!(SUBS_AFTER, r"(?i)^[ .]*(?:tit\b|titulk\w*|subs?\b|subtitles)");
re!(SUBS_BEFORE, r"(?i)(?:\btit\.?|titulk\w*|\bsubs?)[ .:(\[]*$");
re!(GROUP, r"-([A-Za-z0-9]{2,})$");
re!(SPACES, r"\s+");

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Release {
    pub title: String,
    /// Variants of the title, for example "Czech / English".
    pub titles: Vec<String>,
    pub year: Option<u16>,
    pub seasons: Vec<u16>,
    /// Empty for a whole season.
    pub episodes: Vec<u16>,
    pub resolution: Option<u16>,
    pub source: Option<&'static str>,
    pub codec: Option<&'static str>,
    pub hdr: bool,
    pub dolby_vision: bool,
    pub three_d: bool,
    pub audio: Vec<&'static str>,
    pub subtitles: Vec<&'static str>,
    pub group: Option<String>,
}

impl Release {
    pub fn is_series(&self) -> bool {
        !self.seasons.is_empty()
    }
    pub fn is_full_season(&self) -> bool {
        self.is_series() && self.episodes.is_empty()
    }
}

fn num(c: &Captures, i: usize) -> Option<u16> {
    c.get(i).and_then(|m| m.as_str().parse().ok())
}

/// A range "from–to". A nonsensical or too large range is cut to its first number.
fn range(from: u16, to: Option<u16>) -> Vec<u16> {
    match to {
        Some(to) if to > from && to - from < 100 => (from..=to).collect(),
        _ => vec![from],
    }
}

fn language(token: &str) -> Option<&'static str> {
    Some(match token.to_lowercase().as_str() {
        "cz" | "cze" | "cs" | "czech" | "česky" | "cesky" => "cs",
        "sk" | "svk" | "slovak" | "slovensky" => "sk",
        "en" | "eng" | "english" => "en",
        "de" | "ger" | "german" => "de",
        "pl" | "polish" => "pl",
        "hu" | "hungarian" => "hu",
        "fr" | "french" | "truefrench" => "fr",
        "ita" | "italian" => "it",
        "esp" | "spa" | "spanish" | "castellano" => "es",
        _ => return None,
    })
}

/// The languages of the audio we know, by code and name.
pub const LANGUAGES: [(&str, &str); 9] = [("en", "English"), ("cs", "Czech"), ("sk", "Slovak"), ("de", "German"), ("es", "Spanish"), ("fr", "French"), ("it", "Italian"), ("pl", "Polish"), ("hu", "Hungarian")];

pub fn language_name(code: &str) -> &str {
    LANGUAGES.iter().find(|l| l.0 == code).map_or(code, |l| l.1)
}

fn push(list: &mut Vec<&'static str>, lang: &'static str) {
    if !list.contains(&lang) {
        list.push(lang);
    }
}

fn languages(tail: &str) -> (Vec<&'static str>, Vec<&'static str>) {
    let (mut audio, mut subs) = (vec![], vec![]);
    if let Some(m) = LANG_JOINED.find(tail) {
        for pair in m.as_str().as_bytes().chunks(2) {
            if let Some(l) = std::str::from_utf8(pair).ok().and_then(language) {
                push(&mut audio, l);
            }
        }
    }
    // Languages joined by a slash or a comma belong together: "CZ/SK titulky".
    let found: Vec<_> = LANG.find_iter(tail).collect();
    let mut i = 0;
    while i < found.len() {
        let mut j = i;
        while j + 1 < found.len() && matches!(&tail[found[j].end()..found[j + 1].start()], "/" | "," | "+") {
            j += 1;
        }
        let is_subs = SUBS_AFTER.is_match(&tail[found[j].end()..]) || SUBS_BEFORE.is_match(&tail[..found[i].start()]);
        for m in &found[i..=j] {
            if let Some(l) = language(m.as_str()) {
                push(if is_subs { &mut subs } else { &mut audio }, l);
            }
        }
        i = j + 1;
    }
    (audio, subs)
}

fn trim_title(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || "-([{.,:/|".contains(c))
}

pub fn parse(raw: &str) -> Release {
    // A slash is common in names too, "(CZ/EN)", only a text starting with a slash is a path.
    let name = if raw.starts_with('/') { raw.rsplit('/').next().unwrap_or(raw) } else { raw };
    let name = EXT.replace(name.trim(), "");
    let dotted = name.matches('.').count() > 2 * name.matches(' ').count();
    let mut text = name.replace('_', " ");
    if dotted {
        text = text.replace('.', " ");
    }
    let text = SPACES.replace_all(text.trim(), " ").into_owned();

    let mut r = Release::default();
    let mut end = text.len();
    let mut cut = |pos: usize| end = end.min(pos);

    if let Some(c) = EPISODE_CHAIN.captures(&text) {
        r.seasons = num(&c, 1).into_iter().collect();
        r.episodes = c[2].split(['E', 'e']).filter_map(|n| n.parse().ok()).collect();
        cut(c.get(0).unwrap().start());
    } else if let Some(c) = EPISODE.captures(&text) {
        r.seasons = num(&c, 1).into_iter().collect();
        r.episodes = range(num(&c, 2).unwrap_or(0), num(&c, 3));
        cut(c.get(0).unwrap().start());
    } else if let Some(c) = EPISODE_X.captures(&text) {
        r.seasons = num(&c, 1).into_iter().collect();
        r.episodes = num(&c, 2).into_iter().collect();
        cut(c.get(0).unwrap().start());
    } else if let Some(c) = [&SEASON, &SEASON_WORD, &SEASON_ORD].iter().find_map(|re| re.captures(&text)) {
        r.seasons = range(num(&c, 1).unwrap_or(0), num(&c, 2));
        cut(c.get(0).unwrap().start());
    }

    let year = YEAR_PAREN
        .captures(&text)
        .or_else(|| YEAR.captures_iter(&text).filter(|c| c.get(0).unwrap().start() > 0).last());
    if let Some(c) = year {
        r.year = num(&c, 1);
        cut(c.get(0).unwrap().start());
    }
    for re in [&TECH, &TECH_CASED, &LANG_GROUP] {
        if let Some(m) = re.find_iter(&text).find(|m| m.start() > 0) {
            cut(m.start());
        }
    }
    if let Some(p) = text.find('[').filter(|p| *p > 0) {
        cut(p);
    }

    let (head, tail) = text.split_at(end);
    r.title = trim_title(head).to_string();
    r.titles = vec![r.title.clone()];
    for part in head.split('/').flat_map(|p| p.split(" - ")) {
        let part = trim_title(part).to_string();
        if !part.is_empty() && !r.titles.contains(&part) {
            r.titles.push(part);
        }
    }

    r.resolution = RES.captures(tail).and_then(|c| num(&c, 1)).or_else(|| {
        if UHD.is_match(tail) {
            Some(2160)
        } else if FULLHD.is_match(tail) {
            Some(1080)
        } else {
            None
        }
    });
    r.source = [
        (&*CAM, "CAM"),
        (&*REMUX, "Remux"),
        (&*WEBRIP, "WEBRip"),
        (&*WEBDL, "WEB-DL"),
        (&*BLURAY, "BluRay"),
        (&*HDTV, "HDTV"),
        (&*DVD, "DVD"),
    ]
    .iter()
    .find(|(re, _)| re.is_match(tail))
    .map(|(_, s)| *s);
    r.codec = if HEVC.is_match(tail) {
        Some("HEVC")
    } else if AVC.is_match(tail) {
        Some("H.264")
    } else {
        None
    };
    r.hdr = HDR.is_match(tail);
    r.three_d = THREE_D.is_match(tail);
    r.dolby_vision = DV.is_match(tail);
    (r.audio, r.subtitles) = languages(tail);
    r.group = GROUP
        .captures(tail)
        .map(|c| c[1].to_string())
        .filter(|g| !["DL", "Rip"].iter().any(|x| g.eq_ignore_ascii_case(x)));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movie_in_the_usual_tracker_form() {
        let r = parse("Lethal Weapon 2 (1989)(CZ/SK/EN)[2160p][HDR10][HEVC]");
        assert_eq!((r.title.as_str(), r.year, r.resolution), ("Lethal Weapon 2", Some(1989), Some(2160)));
        assert_eq!(r.audio, ["cs", "sk", "en"]);
        assert_eq!(r.codec, Some("HEVC"));
        assert!(r.hdr && !r.dolby_vision && !r.is_series());
    }

    #[test]
    fn a_year_in_the_title_is_not_the_release_year() {
        let r = parse("2001: A Space Odyssey (1968)(CZ/EN)[2160p][HDR10/DV][HEVC]");
        assert_eq!((r.title.as_str(), r.year), ("2001: A Space Odyssey", Some(1968)));
        let r = parse("Blade.Runner.2049.2017.1080p.BluRay.x264.CZ");
        assert_eq!((r.title.as_str(), r.year), ("Blade Runner 2049", Some(2017)));
        let r = parse("1917.2019.1080p.BluRay");
        assert_eq!((r.title.as_str(), r.year), ("1917", Some(2019)));
    }

    #[test]
    fn year_after_the_languages() {
        let r = parse("A.Paw.Patrol.Christmas.WEB-DL.CZ.EN.2025.1080p");
        assert_eq!((r.title.as_str(), r.year, r.source), ("A Paw Patrol Christmas", Some(2025), Some("WEB-DL")));
        assert_eq!(r.audio, ["cs", "en"]);
    }

    #[test]
    fn joined_abbreviations() {
        let r = parse("Smrtonosná zbraň 2 (1989) UHDRDV sk cz en");
        assert_eq!((r.title.as_str(), r.resolution), ("Smrtonosná zbraň 2", Some(2160)));
        assert!(r.hdr && r.dolby_vision);
        assert_eq!(parse("Ratatouille.2007.1080p.SkCzEn").audio, ["sk", "cs", "en"]);
    }

    #[test]
    fn bilingual_title() {
        let r = parse("Angry Birds ve filmu/Angry Birds in movie (2016)(CZ/SK/ENG) [1080p]");
        assert!(r.titles.contains(&"Angry Birds in movie".to_string()));
        assert_eq!(r.audio, ["cs", "sk", "en"]);
        let r = parse("Posledni prazdniny - Last Holiday 2006 1080p BluRay x264 DD5.1 CZ SK EN");
        assert!(r.titles.contains(&"Last Holiday".to_string()));
    }

    #[test]
    fn episodes() {
        let r = parse("VisionQuest S01E01-02 (CZ/SK/EN)[2160p][HDR/DV][HEVC][WEB-DL]");
        assert_eq!((r.title.as_str(), &r.seasons[..], &r.episodes[..]), ("VisionQuest", &[1][..], &[1, 2][..]));
        let r = parse("Loki S02E04 (2023)(CZ/SK/EN)[1080p][WEB-DL]");
        assert_eq!((r.title.as_str(), r.year), ("Loki", Some(2023)));
        let r = parse("/tv/Two and a Half Men/Season 1/Dva a pol chlapa 01x10. Šťastné vďakyvzdanie.avi");
        assert_eq!((r.title.as_str(), &r.seasons[..], &r.episodes[..]), ("Dva a pol chlapa", &[1][..], &[10][..]));
        assert_eq!(parse("Show.S01E01E02.1080p").episodes, [1, 2]);
        assert_eq!(parse("Show.S01E05-1080p").episodes, [5]);
    }

    #[test]
    fn whole_season() {
        let r = parse("Emily in Paris S06 (CZ/EN)[WEB-DL][1080p]");
        assert!(r.is_full_season());
        assert_eq!(r.seasons, [6]);
        assert_eq!(parse("Simpsonovci 3. séria CZ 720p").seasons, [3]);
        assert_eq!(parse("Futurama S01-S03 CZ").seasons, [1, 2, 3]);
    }

    #[test]
    fn other_languages() {
        assert_eq!(parse("The.French.Dispatch.2021.ITA.ENG.1080p.BluRay.x264").audio, ["it", "en"]);
        assert_eq!(parse("Dune.2021.GERMAN.1080p.WEB-DL").audio, ["de"]);
        assert_eq!(parse("It.2017.SPANISH.1080p.BluRay").audio, ["es"]);
        assert!(parse("It.2017.1080p.BluRay").audio.is_empty());
    }

    #[test]
    fn subtitles_are_not_dubbing() {
        let r = parse("Nejaky film (2020) 1080p WEB-DL EN CZ titulky");
        assert_eq!((r.audio, r.subtitles), (vec!["en"], vec!["cs"]));
        let r = parse("Nejaky film (2020) 1080p EN, tit. CZ/SK");
        assert_eq!((r.audio, r.subtitles), (vec!["en"], vec!["cs", "sk"]));
    }

    #[test]
    fn quality_cam_and_remux() {
        assert_eq!(parse("Film 2026 CAM CZ").source, Some("CAM"));
        assert_eq!(parse("Inside Out 2 (2024)[1080p.TELESYNC]").source, Some("CAM"));
        assert_eq!(parse("V hlavě - Inside Out (2015)(CZ-ENG)[1080pHD]").resolution, Some(1080));
        assert!(parse("Inside Out (2015)(CZ/EN)[3D Half-SBS][1080p]").three_d);
        assert_eq!(parse("Pelíšky (1999)(CZ)[1080p][Remux]").source, Some("Remux"));
    }

    #[test]
    fn strange_input_does_not_crash_the_parser() {
        for s in ["", "/", "...", "[", "S01E01", "(2020)", "🎬🎬 (2020)", "S99-S01", "Č", "1080p"] {
            parse(s);
        }
    }
}
