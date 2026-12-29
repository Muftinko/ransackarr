//! Matching a release to a movie or a series from the library.

use crate::parser::Release;
use serde::Serialize;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

#[derive(Debug, Clone)]
pub struct Known {
    pub id: i64,
    pub titles: Vec<String>,
    pub year: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    /// Both the title and the year match (for a series the title).
    Certain,
    /// The title matches, but the release has no year. It should not be downloaded automatically.
    Likely,
}

/// A key for comparing: without diacritics, spaces, punctuation and a leading "The".
pub fn key(title: &str) -> String {
    let plain: String = title
        .replace('&', " and ")
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let mut words: Vec<_> = plain.split_whitespace().collect();
    if words.len() > 1 && words[0] == "the" {
        words.remove(0);
    }
    words.concat()
}

/// Returns a match only when it is the only one. When unclear, rather nothing.
pub fn find(release: &Release, library: &[Known]) -> Option<(i64, Confidence)> {
    let keys: Vec<String> = release.titles.iter().map(|t| key(t)).filter(|k| !k.is_empty()).collect();
    let same_title = |k: &Known, keys: &[String]| k.titles.iter().any(|t| keys.contains(&key(t)));
    let hits: Vec<&Known> = library.iter().filter(|k| same_title(k, &keys)).collect();

    if release.is_series() {
        return match hits[..] {
            [one] => Some((one.id, Confidence::Certain)),
            // Only the year tells series of the same name apart.
            _ => only(hits.into_iter().filter(|k| release.year.is_some() && k.year == release.year)),
        };
    }
    let Some(year) = release.year else {
        return only(hits.into_iter()).map(|(id, _)| (id, Confidence::Likely));
    };
    // The year commonly differs by one between databases, the exact one takes precedence.
    only(hits.iter().copied().filter(|k| k.year == Some(year)))
        .or_else(|| only(hits.iter().copied().filter(|k| k.year.is_some_and(|y| y.abs_diff(year) <= 1))))
        .or_else(|| {
            // "Wonder Woman 1984 1080p": the supposed year is part of the title.
            let with_year = [key(&format!("{} {year}", release.title))];
            only(library.iter().filter(|k| same_title(k, &with_year))).map(|(id, _)| (id, Confidence::Likely))
        })
}

fn only<'a>(mut it: impl Iterator<Item = &'a Known>) -> Option<(i64, Confidence)> {
    let first = it.next()?;
    it.next().is_none().then_some((first.id, Confidence::Certain))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse;

    fn lib() -> Vec<Known> {
        [
            (1, "WALL·E", 2008),
            (2, "Dune", 1984),
            (3, "Dune", 2021),
            (4, "Wonder Woman 1984", 2020),
            (5, "The Angry Birds Movie", 2016),
            (6, "Pelíšky", 1999),
        ]
        .map(|(id, t, y)| Known { id, titles: vec![t.into()], year: Some(y) })
        .to_vec()
    }

    fn hit(s: &str) -> Option<(i64, Confidence)> {
        find(&parse(s), &lib())
    }

    #[test]
    fn matches() {
        assert_eq!(hit("WALL-E (2008)(CZ/SK/EN)[1080p]"), Some((1, Confidence::Certain)));
        assert_eq!(hit("Dune (2021)(CZ/EN)[2160p]"), Some((3, Confidence::Certain)));
        assert_eq!(hit("Angry Birds Movie (2016)"), Some((5, Confidence::Certain)));
        assert_eq!(hit("Pelisky.1999.1080p.CZ"), Some((6, Confidence::Certain)));
        assert_eq!(hit("Wonder.Woman.1984.1080p.CZ"), Some((4, Confidence::Likely)));
    }

    #[test]
    fn unclear_means_nothing() {
        assert_eq!(hit("Dune 1080p CZ"), None);
        assert_eq!(hit("Dune (2000)"), None);
        assert_eq!(hit("Pelíšky 1080p"), Some((6, Confidence::Likely)));
        assert_eq!(hit("(2020)"), None);
    }
}
