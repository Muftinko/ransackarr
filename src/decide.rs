//! Decisions: which release fits, why, and which one is the best.

use crate::{
    profile::{self, Profile},
    matcher::Confidence,
    parser::{self, Release},
    prowlarr::Found,
    settings::Settings,
    tmdb::Kind,
};
use serde::Serialize;

/// What is being searched for. For a series always one season.
#[derive(Debug, Clone, Default)]
pub struct Target {
    pub kind: Option<Kind>,
    pub id: i64,
    pub title: String,
    /// Names to search by, the most important first.
    pub names: Vec<String>,
    pub profile: Option<Profile>,
    pub dub: bool,
    pub runtime: Option<i64>,
    pub season: Option<i64>,
    /// Missing episodes we are interested in.
    pub wanted: Vec<i64>,
    pub season_total: i64,
    /// Per-season episode counts `(season, wanted, total)` for multi-season packs.
    pub seasons: Vec<(i64, i64, i64)>,
    /// The quality of the file we already have.
    pub have: Option<String>,
    /// Browsing other versions: already having the title is no reason to reject.
    pub browse: bool,
    /// The quality of the episodes we already have.
    pub owned: Vec<(i64, String)>,
}

/// Compares the resolution with what is already in the library.
fn compare(r: &Release, t: &Target) -> Option<String> {
    let mine = if t.kind == Some(Kind::Series) {
        let same = |n: i64| r.is_full_season() || r.episodes.iter().any(|e| i64::from(*e) == n);
        t.owned.iter().filter(|(n, _)| same(*n)).map(|(_, q)| q).max_by_key(|q| resolution(q))
    } else {
        t.have.as_ref()
    }?;
    let (new, old) = (r.resolution.map_or(0, i64::from), resolution(mine));
    let mine = if mine.is_empty() { "unknown quality" } else { mine };
    Some(match new.cmp(&old) {
        _ if new == 0 || old == 0 => format!("The resolution cannot be compared, you have {mine}"),
        std::cmp::Ordering::Greater => format!("Higher resolution, you have {mine}"),
        std::cmp::Ordering::Equal => format!("Same resolution, you have {mine}"),
        std::cmp::Ordering::Less => format!("Lower resolution, you have {mine}"),
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct Decision {
    pub accepted: bool,
    pub score: i64,
    /// How much of it came from the user's own rules.
    pub bonus: i64,
    /// Why not. Empty for an accepted one.
    pub rejections: Vec<String>,
    pub summary: String,
    /// Filled in when the release would replace something in the library.
    pub compare: Option<String>,
}

pub fn resolution(quality: &str) -> i64 {
    [2160, 1080, 720, 576, 480].into_iter().find(|r| quality.contains(&r.to_string())).unwrap_or(0)
}

/// Whole words only, "cam" must not match Camera.
fn contains_word(title: &str, word: &str) -> bool {
    let (title, word) = (title.to_lowercase(), word.trim().to_lowercase());
    let letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    // An edge that is not a letter or a digit, as in "+cz", ends the word by itself.
    let (first, last) = (letter(word.chars().next()), letter(word.chars().next_back()));
    !word.is_empty() && title.match_indices(&word).any(|(at, _)| {
        !(first && letter(title[..at].chars().next_back())) && !(last && letter(title[at + word.len()..].chars().next()))
    })
}

pub fn decide(found: &Found, r: &Release, hit: Option<(i64, Confidence)>, t: &Target, s: &Settings, blocked: bool) -> Decision {
    let mut no: Vec<String> = vec![];
    let series = t.kind == Some(Kind::Series);
    let wants = |l: &str| s.audio.iter().any(|a| a == l);
    // A name without any language usually means the original English one.
    let untagged = r.audio.is_empty() && !found.dubbed && r.subtitles.is_empty();
    let dub = r.audio.iter().any(|l| wants(l)) || (found.dubbed && r.subtitles.is_empty() && (wants("cs") || wants("sk"))) || (untagged && wants("en"));
    let cam = r.source == Some("CAM") || found.cam;
    let res = r.resolution.map_or(0, i64::from);
    let size_gb = found.size as f64 / 1e9;

    match hit {
        Some((id, _)) if id != t.id => no.push("Another title from the library".into()),
        None => no.push("Name does not match".into()),
        Some((_, Confidence::Likely)) => no.push("Name matches, but the year is missing".into()),
        _ => {}
    }
    let tier = profile::tier(res, r.source);
    let better = |have: &str| t.profile.as_ref().map_or(profile::worth(tier) > profile::worth(profile::tier_of(have)), |p| p.better(tier, profile::tier_of(have)));
    // An episode we already have counts only when it would get better.
    let wanted: Vec<i64> = t.wanted.iter().copied().filter(|n| t.browse || t.owned.iter().find(|o| o.0 == *n).is_none_or(|o| better(&o.1))).collect();
    // How many parts the release contains, the size is judged by that.
    let mut parts = 1;
    if series {
        let pack_counts = |seasons: &[u16]| {
            seasons.iter().fold((0i64, 0i64), |(w, tot), &s| {
                t.seasons.iter().find(|x| x.0 == i64::from(s)).map_or((w, tot), |x| (w + x.1, tot + x.2))
            })
        };
        if let Some(season) = t.season {
            if r.seasons.len() > 1 {
                let (want, total) = pack_counts(&r.seasons);
                if r.is_full_season() && total > 0 {
                    parts = total;
                }
                if !r.is_full_season() || !r.seasons.iter().any(|s| i64::from(*s) == season) || total == 0 || (!t.browse && want * 2 < total) {
                    no.push("Several seasons at once".into());
                }
            } else if r.seasons.first().map(|n| i64::from(*n)) != Some(season) {
                no.push("Another season".into());
            } else if r.is_full_season() {
                parts = t.season_total.max(1);
                if (wanted.len() as i64) * 2 < t.season_total {
                    no.push("Whole season, you already have most of it".into());
                }
            } else {
                parts = r.episodes.len().max(1) as i64;
                if !r.episodes.iter().any(|e| wanted.contains(&i64::from(*e))) {
                    no.push("Does not contain the wanted episode".into());
                }
            }
        } else {
            let (want, total) = pack_counts(&r.seasons);
            if r.seasons.is_empty() || total == 0 {
                no.push("Another season".into());
            } else if r.is_full_season() {
                parts = total.max(1);
                if !t.browse && want * 2 < total {
                    no.push("Whole season, you already have most of it".into());
                }
            } else {
                parts = r.episodes.len().max(1) as i64;
                if !t.browse && want == 0 {
                    no.push("Does not contain the wanted episode".into());
                }
            }
        }
    } else if r.is_series() {
        no.push("It is a series".into());
    }

    if cam {
        no.push("Cinema recording".into());
    }
    if r.three_d {
        no.push("3D version".into());
    }
    if t.dub && !dub {
        no.push(if r.audio.is_empty() { "Audio language not stated" } else { "Not in your audio languages" }.into());
    }
    if let Some(p) = t.profile.as_ref().filter(|p| p.rank(tier).is_none()) {
        let only = p.resolutions();
        no.push(match only.iter().next() {
            _ if res == 0 => "Resolution not stated".into(),
            Some(want) if only.len() == 1 && *want > 0 && *want != res => format!("{res}p instead of {want}p"),
            _ => format!("{} is not in the profile {}", profile::label(tier), p.name),
        });
    }
    let bonus = profile::score(&s.rules, &found.title, r);
    if let Some(p) = t.profile.as_ref().filter(|p| bonus < p.min_score) {
        no.push(format!("Too few points: {bonus} of {}", p.min_score));
    }
    if let Some(have) = t.have.as_ref().filter(|_| !t.browse) {
        if !s.upgrades {
            no.push("Already in the library".into());
        } else if t.profile.as_ref().is_some_and(|p| p.enough(profile::tier_of(have))) {
            no.push(format!("{have} is already good enough"));
        } else if !better(have) {
            no.push(format!("Not better than {have}"));
        }
    }
    if found.seeders < found.min_seeders.unwrap_or(s.min_seeders) {
        no.push(if found.seeders == 0 { "No seeders".into() } else { format!("Only {} seeders", found.seeders) });
    }
    let limit = if series {
        t.profile.as_ref().and_then(|p| p.max_episode_gb).unwrap_or(s.max_episode_gb)
    } else {
        t.profile.as_ref().and_then(|p| p.max_movie_gb).unwrap_or(s.max_movie_gb)
    };
    if limit > 0.0 && size_gb > limit * parts as f64 {
        no.push(format!("Larger than {} GB", limit * parts as f64));
    }
    let minutes = t.runtime.unwrap_or(if series { 20 } else { 80 }) * parts;
    if found.size > 0 && found.size < minutes * 2_500_000 {
        no.push("Suspiciously small file".into());
    }
    if let Some(w) = s.banned.iter().find(|w| contains_word(&found.title, w)) {
        no.push(format!("Forbidden word “{}”", w.trim()));
    }
    if blocked {
        no.push("Release blocked".into());
    }

    // The profile sets the order, within a tier a web rip and an unstated source are worse.
    let base = t.profile.as_ref().map_or(profile::worth(tier), |p| p.points(tier))
        - match r.source { Some("WEBRip") => 10, None if res > 0 => 30, _ => 0 };
    let audio: i64 = s.audio.iter().enumerate().filter(|(_, a)| r.audio.iter().any(|l| l == a) || (untagged && *a == "en")).map(|(i, _)| 30 - 5 * i as i64).sum();
    let preferred = s.preferred.iter().filter(|w| contains_word(&found.title, w)).count() as i64 * 50;
    let pack = if series && r.is_full_season() && (t.wanted.len() > 1 || (t.season.is_none() && r.seasons.len() > 1)) { 200 } else { 0 };
    let score = base + bonus + audio + preferred + pack + found.seeders.min(50) / 2;

    let languages: Vec<_> = r.audio.iter().map(|l| parser::language_name(l)).collect();
    let summary = [
        r.resolution.map(|r| format!("{r}p")),
        r.source.map(String::from),
        r.dolby_vision.then(|| "Dolby Vision".into()).or(r.hdr.then(|| "HDR".into())),
        (!languages.is_empty()).then(|| languages.join(" + ")).or(found.dubbed.then(|| "dubbing by category".into())),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ");
    Decision { accepted: no.is_empty(), score, rejections: no, bonus, summary, compare: compare(r, t) }
}

/// A shortcut for parsing and deciding at once.
pub fn parse(found: &Found) -> Release {
    parser::parse(&found.title)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(title: &str, gb: f64, seeders: i64) -> Found {
        Found { title: title.into(), size: (gb * 1e9) as i64, seeders, ..Default::default() }
    }
    fn movie() -> Target {
        Target { kind: Some(Kind::Movie), id: 1, profile: Some(profile::builtin().remove(1)), dub: true, runtime: Some(95), ..Default::default() }
    }
    fn ours() -> Settings {
        Settings { audio: vec!["sk".into(), "cs".into()], ..Settings::default() }
    }
    fn run(f: &Found, t: &Target, s: &Settings) -> Decision {
        decide(f, &parse(f), Some((t.id, Confidence::Certain)), t, s, false)
    }

    #[test]
    fn profile_size_limits() {
        let s = Settings { max_movie_gb: 60.0, max_episode_gb: 15.0, ..ours() };
        let mut t = movie();
        t.profile.as_mut().unwrap().max_movie_gb = Some(10.0);
        assert!(run(&found("Inside Out (2015)(CZ)[1080p]", 9.5, 10), &t, &s).accepted);
        assert_eq!(run(&found("Inside Out (2015)(CZ)[1080p]", 12.0, 10), &t, &s).rejections, ["Larger than 10 GB"]);
        // Zero on a profile lifts the global limit for that profile.
        t.profile.as_mut().unwrap().max_movie_gb = Some(0.0);
        assert!(run(&found("Inside Out (2015)(CZ)[1080p]", 75.0, 10), &t, &s).accepted);
    }

    #[test]
    fn audio_languages() {
        let english = Settings::default();
        let try_it = |t: &str, s: &Settings| run(&found(t, 4.0, 20), &movie(), s);
        // English is the default and a name without a language counts as English.
        assert!(try_it("Inside.Out.2015.1080p.WEB-DL.H264-GRP", &english).accepted);
        assert!(try_it("Inside.Out.2015.ITA.ENG.1080p.BluRay.x264-GRP", &english).accepted);
        assert_eq!(try_it("Inside Out (2015)(CZ)[1080p]", &english).rejections, ["Not in your audio languages"]);
        let dubbed = Found { dubbed: true, ..found("Inside Out (2015)[1080p]", 4.0, 20) };
        assert!(run(&dubbed, &movie(), &ours()).accepted && !run(&dubbed, &movie(), &english).accepted);
        assert_eq!(try_it("Inside.Out.2015.1080p.WEB-DL.H264-GRP", &ours()).rejections, ["Audio language not stated"]);
        // The first language is worth more than the second.
        let points = |t: &str| try_it(t, &ours()).score;
        assert_eq!(points("Inside Out (2015)(SK)[1080p]") - points("Inside Out (2015)(CZ)[1080p]"), 5);
    }

    #[test]
    fn real_movie_results() {
        let s = ours();
        let ok = |t: &str, gb, n| run(&found(t, gb, n), &movie(), &s);
        assert!(ok("Inside Out (2015)(CZ/SK)[1080p]", 2.4, 61).accepted);
        assert!(ok("V hlavě - Inside Out (2015)(CZ-ENG)[1080pHD]", 13.1, 11).accepted);
        for (title, why) in [
            ("Inside Out 2 (2024)[1080p.TELESYNC]", "Cinema recording"),
            ("Inside Out (2015)(CZ/EN)[3D Half-SBS][1080p]", "3D version"),
            ("Inside Out (2015)(CZ/EN)[720p]", "720p instead of 1080p"),
            ("Inside Out (2015)(SK)", "Resolution not stated"),
            ("Inside Out (2015)(EN)[1080p]", "Not in your audio languages"),
            ("Inside Out (2015)[1080p]", "Audio language not stated"),
        ] {
            assert!(ok(title, 5.0, 9).rejections.iter().any(|r| r == why), "{title}: {:?}", ok(title, 5.0, 9).rejections);
        }
        assert_eq!(ok("Inside Out (2015)(CZ)[1080p]", 5.0, 0).rejections, ["No seeders"]);
        assert_eq!(ok("Inside Out (2015)(CZ)[1080p]", 0.05, 5).rejections, ["Suspiciously small file"]);
    }

    #[test]
    fn multi_season_packs() {
        let s = ours();
        // Whole-series search: seasons 1-3 each have 10 missing episodes.
        let mut t = Target { kind: Some(Kind::Series), id: 1, seasons: vec![(1, 10, 10), (2, 10, 10), (3, 10, 10)], runtime: Some(45), ..Default::default() };
        assert!(run(&found("Show S01-S03 (CZ)[1080p]", 45.0, 10), &t, &s).accepted);
        // Size limit scales by all 30 episodes (30 * 15 = 450 GB), so 45 GB is fine; 500 GB is too big.
        assert_eq!(run(&found("Show S01-S03 (CZ)[1080p]", 500.0, 10), &t, &s).rejections, ["Larger than 450 GB"]);
        // When searching season 1 while all 3 seasons are missing, S01-S03 is accepted too.
        t.season = Some(1);
        t.wanted = (1..=10).collect();
        t.season_total = 10;
        assert!(run(&found("Show S01-S03 (CZ)[1080p]", 45.0, 10), &t, &s).accepted);
        // If most of S01-S03 is already owned (only S01 missing), S01-S03 is rejected.
        t.seasons = vec![(1, 10, 10), (2, 0, 10), (3, 0, 10)];
        assert_eq!(run(&found("Show S01-S03 (CZ)[1080p]", 45.0, 10), &t, &s).rejections, ["Several seasons at once"]);
    }

    #[test]
    fn seasons_and_episodes() {
        let s = ours();
        let mut t = Target { kind: Some(Kind::Series), id: 1, season: Some(2), wanted: vec![3, 4], season_total: 10, runtime: Some(45), ..Default::default() };
        let ok = |title: &str, t: &Target| run(&found(title, 4.0, 5), t, &s).rejections;
        assert!(ok("Show S02E03 (CZ)[1080p]", &t).is_empty());
        assert_eq!(ok("Show S02E05 (CZ)[1080p]", &t), ["Does not contain the wanted episode"]);
        assert_eq!(ok("Show S01E03 (CZ)[1080p]", &t), ["Another season"]);
        assert_eq!(ok("Show S02 (CZ)[1080p]", &t), ["Whole season, you already have most of it"]);
        t.wanted = (1..=10).collect();
        assert!(ok("Show S02 (CZ)[1080p]", &t).is_empty());
        let pack = run(&found("Show S02 (CZ)[1080p]", 20.0, 5), &t, &s).score;
        assert!(pack > run(&found("Show S02E01 (CZ)[1080p]", 2.0, 50), &t, &s).score);
    }

    #[test]
    fn other_versions() {
        let s = ours();
        let mut t = Target { profile: None, dub: false, have: Some("WEBDL-1080p".into()), browse: true, ..movie() };
        let get = |title: &str, t: &Target| run(&found(title, 9.0, 9), t, &s);
        let d = get("Film (2015)(CZ)[2160p]", &t);
        assert_eq!((d.accepted, d.compare.as_deref()), (true, Some("Higher resolution, you have WEBDL-1080p")));
        assert!(get("Film (2015)(CZ)[1080p]", &t).compare.unwrap().starts_with("Same"));
        assert!(get("Film (2015)(CZ)[720p]", &t).compare.unwrap().starts_with("Lower"));
        assert!(get("Film (2015)(CZ)", &t).compare.unwrap().contains("cannot be compared"));
        t = Target { kind: Some(Kind::Series), id: 1, season: Some(1), wanted: vec![1, 2, 3], season_total: 3, browse: true, owned: vec![(1, "HDTV-720p".into())], ..Default::default() };
        assert!(get("Show S01E01 (CZ)[1080p]", &t).compare.unwrap().starts_with("Higher"));
        assert_eq!(get("Show S01E02 (CZ)[1080p]", &t).compare, None);
        assert!(get("Show S01 (CZ)[1080p]", &t).compare.is_some());
    }

    #[test]
    fn upgrade_only_when_allowed() {
        let mut s = ours();
        let mut t = movie();
        (t.profile, t.have) = (None, Some("WEBDL-1080p".into()));
        let f = found("Film (2015)(CZ)[2160p]", 20.0, 9);
        assert_eq!(run(&f, &t, &s).rejections, ["Already in the library"]);
        s.upgrades = true;
        assert!(run(&f, &t, &s).accepted);
        t.have = Some("WEBDL-2160p".into());
        assert!(!run(&f, &t, &s).accepted);
        // The profile cutoff: WEB is enough and is not replaced by Blu-ray any more. Below the cutoff it is.
        t.profile = Some(profile::builtin().remove(1));
        t.have = Some("WEBDL-1080p".into());
        let blu = found("Film (2015)(CZ)[1080p][BluRay]", 9.0, 9);
        assert_eq!(run(&blu, &t, &s).rejections, ["WEBDL-1080p is already good enough"]);
        t.profile.as_mut().unwrap().cutoff = "1080-bluray".into();
        assert!(run(&blu, &t, &s).accepted);
        // An episode below the cutoff is taken only in a better quality.
        let show = Target { kind: Some(Kind::Series), id: 1, season: Some(1), wanted: vec![1], season_total: 5, owned: vec![(1, "HDTV-720p".into())], profile: Some(profile::builtin().remove(0)), ..Default::default() };
        assert!(run(&found("Show S01E01 (CZ)[1080p]", 3.0, 9), &show, &s).accepted);
        assert!(!run(&found("Show S01E01 (CZ)[720p][HDTV]", 3.0, 9), &show, &s).accepted);
    }

    #[test]
    fn points_and_profile() {
        let rules = vec![profile::Rule { what: "codec".into(), value: "HEVC".into(), points: 100 }, profile::Rule { what: "word".into(), value: "sample".into(), points: -500 }];
        let s = Settings { rules, ..ours() };
        let mut t = movie();
        let d = run(&found("Film (2015)(CZ)[1080p][HEVC]", 5.0, 9), &t, &s);
        assert_eq!((d.accepted, d.bonus, d.score - run(&found("Film (2015)(CZ)[1080p]", 5.0, 9), &t, &s).score), (true, 100, 100));
        t.profile.as_mut().unwrap().min_score = 50;
        assert_eq!(run(&found("Film (2015)(CZ)[1080p]", 5.0, 9), &t, &s).rejections, ["Too few points: 0 of 50"]);
        t.profile.as_mut().unwrap().allowed.retain(|a| a == "1080-bluray");
        assert!(run(&found("Film (2015)(CZ)[1080p][WEB-DL][HEVC]", 5.0, 9), &t, &s).rejections[0].contains("is not in the profile"));
    }

    #[test]
    fn words() {
        for (title, word, yes) in [("Film.2024.CAM.x264", "cam", true), ("Camera Obscura 2024", "cam", false), ("Cats 2019 1080p", "ts", false), ("Film 2024 TS", " ts ", true), ("Draw.raw.mkv", "raw", true),
            ("Film.WEB-DL.1080p", "web-dl", true), ("Film [HEVC]", "hevc", true), ("Žaba", "aba", false), ("Film+CZ", "+cz", true), ("Film HDR10", "hdr", false), ("x", "", false)] {
            assert_eq!(contains_word(title, word), yes, "{title}: {word}");
        }
        let s = Settings { banned: vec!["hevc".into(), " ".into()], preferred: vec!["remux".into()], ..ours() };
        assert!(!run(&found("Film (2015)(CZ)[1080p][HEVC]", 5.0, 9), &movie(), &s).accepted);
        let plain = run(&found("Film (2015)(CZ)[1080p]", 5.0, 9), &movie(), &ours()).score;
        assert!(run(&found("Film (2015)(CZ)[1080p][Remux]", 5.0, 9), &movie(), &s).score >= plain + 100);
    }
}
