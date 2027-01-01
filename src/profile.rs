//! Quality profiles and scoring rules.

use crate::{decide::resolution, parser::Release, store::Store};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::HashSet;

/// Quality tiers from the best: key, name, base points.
pub const TIERS: [(&str, &str, i64); 13] = [
    ("2160-remux", "2160p Remux", 492), ("2160-bluray", "2160p Blu-ray", 482), ("2160-web", "2160p WEB", 472), ("2160-tv", "2160p TV", 452),
    ("1080-remux", "1080p Remux", 276), ("1080-bluray", "1080p Blu-ray", 266), ("1080-web", "1080p WEB", 256), ("1080-tv", "1080p TV", 236),
    ("720-bluray", "720p Blu-ray", 194), ("720-web", "720p WEB", 184), ("720-tv", "720p TV", 164), ("sd", "DVD a SD", 120), ("unknown", "Not stated", 10),
];

pub fn tier(res: i64, source: Option<&str>) -> &'static str {
    let at = |a, b, c, d| match source { Some("Remux") => a, Some("BluRay") => b, Some("HDTV") => d, _ => c };
    match (res, source) {
        (2160, _) => at("2160-remux", "2160-bluray", "2160-web", "2160-tv"),
        (1080, _) => at("1080-remux", "1080-bluray", "1080-web", "1080-tv"),
        (720, _) => at("720-bluray", "720-bluray", "720-web", "720-tv"),
        (576 | 480, _) | (0, Some("DVD")) => "sd",
        _ => "unknown",
    }
}

/// The tier from a recorded quality, for example "Bluray-1080p".
pub fn tier_of(quality: &str) -> &'static str {
    let q = quality.to_lowercase();
    let has = |w: &[&str]| w.iter().any(|w| q.contains(w));
    let source = if has(&["remux"]) { Some("Remux") } else if has(&["bluray", "blu-ray"]) { Some("BluRay") } else if has(&["tv"]) { Some("HDTV") } else if has(&["dvd"]) { Some("DVD") } else { None };
    tier(resolution(quality), source)
}

pub fn label(tier: &str) -> &'static str {
    TIERS.iter().find(|t| t.0 == tier).map_or("Not stated", |t| t.1)
}

/// The base points of a tier, also the comparison without a profile.
pub fn worth(tier: &str) -> i64 {
    TIERS.iter().find(|t| t.0 == tier).map_or(0, |t| t.2)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// Allowed tiers, the first one is the most wanted.
    pub allowed: Vec<String>,
    /// At this tier and better nothing is upgraded or waited for any more.
    pub cutoff: String,
    /// The least points from the rules.
    #[serde(default)]
    pub min_score: i64,
    /// Largest movie in GB for this profile. `None` uses the global setting, `Some(0.0)` removes the limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_movie_gb: Option<f64>,
    /// Largest episode in GB for this profile. `None` uses the global setting, `Some(0.0)` removes the limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_episode_gb: Option<f64>,
}

impl Profile {
    pub fn rank(&self, tier: &str) -> Option<usize> {
        self.allowed.iter().position(|a| a == tier)
    }

    /// Points by the order in the profile. With an unchanged order they come out the same as without a profile.
    pub fn points(&self, tier: &str) -> i64 {
        let mut all: Vec<i64> = self.allowed.iter().map(|a| worth(a)).collect();
        all.sort_by_key(|p| -p);
        self.rank(tier).and_then(|i| all.get(i).copied()).unwrap_or_else(|| worth(tier))
    }

    pub fn enough(&self, tier: &str) -> bool {
        self.rank(tier).zip(self.rank(&self.cutoff)).is_some_and(|(a, b)| a <= b)
    }

    /// Whether the new tier is better than the one we already have.
    pub fn better(&self, new: &str, have: &str) -> bool {
        match (self.rank(new), self.rank(have)) {
            (Some(n), Some(h)) => n < h,
            // A file outside the profile: it must not be swapped for a worse one.
            _ => worth(new) > worth(have),
        }
    }

    pub fn resolutions(&self) -> HashSet<i64> {
        self.allowed.iter().map(|a| resolution(a)).collect()
    }
}

pub fn builtin() -> Vec<Profile> {
    let make = |id: &str, name: &str, cutoff: &str| Profile {
        id: id.into(), name: name.into(), cutoff: cutoff.into(), min_score: 0, max_movie_gb: None, max_episode_gb: None,
        allowed: TIERS.iter().map(|t| t.0.to_string()).filter(|t| id == "any" || t.starts_with(&id[..4])).collect(),
    };
    vec![make("any", "Any", "2160-web"), make("1080p", "1080p", "1080-web"), make("2160p", "4K", "2160-web")]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    /// `word`, `language`, `codec`, `hdr` or `group`.
    pub what: String,
    pub value: String,
    pub points: i64,
}

impl Rule {
    pub fn check(&self) -> Result<()> {
        ensure!(["word", "language", "codec", "hdr", "group"].contains(&self.what.as_str()), "Unknown rule {}", self.what);
        ensure!(!self.value.trim().is_empty() && self.value.len() <= 100, "The rule needs a value");
        ensure!((-1000..=1000).contains(&self.points), "Points must be -1000 to 1000");
        Ok(())
    }

    fn fits(&self, title: &str, r: &Release) -> bool {
        let v = self.value.trim().to_lowercase();
        match self.what.as_str() {
            "word" => title.to_lowercase().contains(&v),
            "language" => r.audio.iter().any(|a| *a == v),
            "codec" => r.codec.is_some_and(|c| c.to_lowercase() == v && !v.is_empty()),
            "hdr" => if v == "dv" { r.dolby_vision } else if v == "sdr" { !r.hdr && !r.dolby_vision } else { r.hdr },
            "group" => r.group.as_ref().is_some_and(|g| g.to_lowercase() == v),
            _ => false,
        }
    }
}

pub fn score(rules: &[Rule], title: &str, r: &Release) -> i64 {
    rules.iter().filter(|x| x.fits(title, r)).map(|x| x.points).sum()
}

impl Store {
    pub async fn json<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let raw: Option<String> = sqlx::query_scalar("SELECT value FROM setting WHERE key = ?").bind(key).fetch_optional(&self.db).await?;
        Ok(raw.map(|r| serde_json::from_str(&r)).transpose()?)
    }

    pub async fn set_json(&self, key: &str, value: &impl Serialize) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO setting (key, value) VALUES (?, ?)").bind(key).bind(serde_json::to_string(value)?).execute(&self.db).await?;
        Ok(())
    }

    pub async fn profiles(&self) -> Result<Vec<Profile>> {
        Ok(self.json("profiles").await?.unwrap_or_else(builtin))
    }

    pub async fn check_profile(&self, id: &str) -> Result<()> {
        ensure!(self.profiles().await?.iter().any(|p| p.id == id), "There is no such quality profile");
        Ok(())
    }

    pub async fn save_profiles(&self, list: &[Profile]) -> Result<()> {
        ensure!(!list.is_empty() && list.len() <= 30, "There can be 1 to 30 profiles");
        let mut ids = HashSet::new();
        for p in list {
            ensure!(!p.id.is_empty() && p.id.len() <= 30 && p.id.bytes().all(|b| b.is_ascii_alphanumeric()) && ids.insert(&p.id), "Invalid profile identifier");
            ensure!(!p.name.trim().is_empty() && p.name.len() <= 80, "The profile needs a name");
            ensure!(!p.allowed.is_empty(), "{}: pick at least one quality", p.name);
            let known = p.allowed.iter().all(|a| TIERS.iter().any(|t| t.0 == a)) && p.allowed.iter().collect::<HashSet<_>>().len() == p.allowed.len();
            ensure!(known && p.allowed.contains(&p.cutoff), "{}: the cutoff must be one of the allowed qualities", p.name);
            for limit in [p.max_movie_gb, p.max_episode_gb].into_iter().flatten() {
                ensure!(limit.is_finite() && (0.0..=100_000.0).contains(&limit), "The value must not be negative or too large");
            }
        }
        let used: Vec<String> = sqlx::query_scalar("SELECT DISTINCT want_quality FROM (SELECT want_quality FROM movie UNION ALL SELECT want_quality FROM series) WHERE want_quality IS NOT NULL").fetch_all(&self.db).await?;
        let lists = self.lists().await?;
        for old in self.profiles().await?.iter().filter(|o| !list.iter().any(|p| p.id == o.id)) {
            ensure!(old.id != "any", "This profile is used for titles without a choice, it cannot be removed");
            ensure!(!used.contains(&old.id) && !lists.iter().any(|l| l.quality == old.id), "Profile {} is still in use", old.name);
        }
        list.iter().find(|p| p.id == "any").context("The basic profile is missing")?;
        self.set_json("profiles", &list).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_and_order() {
        assert_eq!([tier_of("Bluray-1080p"), tier_of("WEBDL-2160p"), tier_of("Remux-2160p"), tier_of("HDTV-720p"), tier_of("DVD"), tier_of("")], ["1080-bluray", "2160-web", "2160-remux", "720-tv", "sd", "unknown"]);
        let all = builtin();
        assert_eq!((all[1].allowed.len(), all[2].allowed.len(), all[0].allowed.len()), (4, 4, 13));
        let mut p = all[0].clone();
        assert_eq!(p.points("1080-web"), worth("1080-web"));
        // Whoever puts 1080p before 4K gets 1080p as the winner.
        p.allowed = vec!["1080-web".into(), "2160-web".into()];
        p.cutoff = "1080-web".into();
        assert!(p.points("1080-web") > p.points("2160-web") && p.better("1080-web", "2160-web"));
        assert!(p.enough("1080-web") && !p.enough("2160-web") && p.better("2160-web", "1080-remux"));
    }

    #[test]
    fn rules() {
        let t = "Film (2020)(CZ/EN)[2160p][HDR/DV][HEVC]-ABC";
        let r = crate::parser::parse(t);
        let rule = |what: &str, value: &str, points| Rule { what: what.into(), value: value.into(), points };
        assert_eq!(score(&[rule("language", "cs", 10), rule("codec", "hevc", 5), rule("hdr", "dv", 7), rule("word", "2160P", 1), rule("language", "de", 100), rule("hdr", "sdr", 50)], t, &r), 23);
        assert!(rule("word", " ", 1).check().is_err() && rule("x", "a", 1).check().is_err());
    }
}
