//! Dates from trackers: .NET formats, relative times and common forms. Everything in seconds since 1970.

use crate::tmdb::days;
use std::time::{SystemTime, UNIX_EPOCH};

const DAY: i64 = 86400;
const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub fn iso(t: i64) -> String {
    let date = crate::tmdb::from_days(t.div_euclid(DAY));
    let s = t.rem_euclid(DAY);
    format!("{}T{:02}:{:02}:{:02}Z", &date[..10], s / 3600, s / 60 % 60, s % 60)
}

#[derive(Default)]
struct Parts {
    y: Option<i64>,
    mo: Option<i64>,
    d: Option<i64>,
    h: i64,
    mi: i64,
    s: i64,
    pm: Option<bool>,
    zone: i64,
}

impl Parts {
    fn build(self, now: i64) -> Option<i64> {
        let today = iso(now);
        let part = |a: usize, b: usize| today[a..b].parse::<i64>().ok();
        let y = self.y.or(part(0, 4))?;
        let (mo, d) = match (self.mo, self.d) {
            (None, None) => (part(5, 7)?, part(8, 10)?),
            (m, d) => (m.or(part(5, 7))?, d.unwrap_or(1)),
        };
        let h = match self.pm {
            Some(true) if self.h < 12 => self.h + 12,
            Some(false) if self.h == 12 => 0,
            _ => self.h,
        };
        if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 24 || self.mi > 59 || self.s > 60 {
            return None;
        }
        let t = days(&format!("{y:04}-{mo:02}-{d:02}"))? * DAY + h * 3600 + self.mi * 60 + self.s - self.zone;
        // A date without a year belongs to the past, nothing on a tracker comes out tomorrow.
        if self.y.is_none() && self.mo.is_some() && t > now + DAY {
            return Some(days(&format!("{:04}-{mo:02}-{d:02}", y - 1))? * DAY + h * 3600 + self.mi * 60 + self.s - self.zone);
        }
        Some(t)
    }
}

fn digits(s: &mut &str, max: usize) -> Option<i64> {
    let n = s.bytes().take(max).take_while(u8::is_ascii_digit).count();
    let (a, b) = s.split_at(n);
    *s = b;
    a.parse().ok()
}

fn letters<'a>(s: &mut &'a str) -> &'a str {
    let n = s.find(|c: char| !c.is_alphabetic()).unwrap_or(s.len());
    let (a, b) = s.split_at(n);
    *s = b;
    a
}

fn zone(s: &mut &str) -> Option<i64> {
    if let Some(rest) = s.strip_prefix(['Z', 'z']) {
        *s = rest;
        return Some(0);
    }
    if s.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return ["GMT", "UTC"].contains(&letters(s)).then_some(0);
    }
    let sign = if s.starts_with('-') { -1 } else { 1 };
    *s = s.strip_prefix(['+', '-'])?;
    let h = digits(s, 2)?;
    *s = s.strip_prefix(':').unwrap_or(s);
    Some(sign * (h * 3600 + digits(s, 2).unwrap_or(0) * 60))
}

/// A .NET format, for example `dd/MM/yyyy HH:mm zzz`. Extra spaces do not matter.
pub fn parse(value: &str, format: &str, now: i64) -> Option<i64> {
    let (mut s, mut p) = (value.trim(), Parts::default());
    let mut f = format.trim();
    while let Some(c) = f.chars().next() {
        let n = f.chars().take_while(|x| *x == c).count();
        let run = &f[..n * c.len_utf8()];
        f = &f[run.len()..];
        s = s.trim_start();
        match (c, n) {
            ('y', _) => p.y = Some(digits(&mut s, if n > 2 { 4 } else { 2 }).map(|y| if y < 100 { y + 2000 } else { y })?),
            ('M', 1 | 2) => p.mo = Some(digits(&mut s, 2)?),
            ('M', _) => {
                let w = letters(&mut s).to_lowercase();
                p.mo = Some(MONTHS.iter().position(|m| w.starts_with(m))? as i64 + 1);
            }
            ('d', 1 | 2) => p.d = Some(digits(&mut s, 2)?),
            ('d', _) => {
                letters(&mut s);
            }
            ('H' | 'h', _) => p.h = digits(&mut s, 2)?,
            ('m', _) => p.mi = digits(&mut s, 2)?,
            ('s', _) => p.s = digits(&mut s, 2)?,
            ('f' | 'F', _) => {
                digits(&mut s, 9);
            }
            ('t', _) => p.pm = Some(letters(&mut s).to_lowercase().starts_with('p')),
            ('z' | 'K', _) => p.zone = zone(&mut s)?,
            (c, _) if c.is_whitespace() => {}
            (c, n) => {
                for _ in 0..n {
                    s = s.trim_start().strip_prefix(c)?;
                }
            }
        }
    }
    s.trim().is_empty().then(|| p.build(now)).flatten()
}

/// "2 hours and 1 day", "9hr,12m,39s", "a week ago".
pub fn ago(value: &str, now: i64) -> Option<i64> {
    let v = value.to_lowercase();
    if v.contains("now") || v.contains("moment") {
        return Some(now);
    }
    let (mut s, mut total, mut found, mut n) = (v.as_str(), 0.0, false, None);
    while let Some(c) = s.chars().next() {
        if c.is_ascii_digit() {
            let end = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
            n = s[..end].trim_end_matches('.').parse::<f64>().ok();
            s = &s[end..];
        } else if c.is_alphabetic() {
            let w = letters(&mut s);
            let unit = match w {
                "a" | "an" => {
                    n = Some(1.0);
                    continue;
                }
                _ if w.starts_with("mo") => 30.44 * DAY as f64,
                _ if w.starts_with("sec") || w == "s" => 1.0,
                _ if w.starts_with("min") || w == "m" => 60.0,
                _ if w.starts_with('h') => 3600.0,
                _ if w.starts_with('d') => DAY as f64,
                _ if w.starts_with('w') => 7.0 * DAY as f64,
                _ if w.starts_with('y') => 365.25 * DAY as f64,
                _ => continue,
            };
            if let Some(x) = n.take() {
                total += x * unit;
                found = true;
            }
        } else {
            s = &s[c.len_utf8()..];
        }
    }
    (found && total < 1e10).then(|| now - total as i64)
}

/// Without a given format it tries everything common.
pub fn guess(value: &str, now: i64) -> Option<i64> {
    let v = value.trim();
    if v.is_empty() {
        return None;
    }
    if v.bytes().all(|b| b.is_ascii_digit()) && v.len() >= 9 {
        let n: i64 = v.parse().ok()?;
        return Some(if v.len() > 11 { n / 1000 } else { n });
    }
    let low = v.to_lowercase();
    for (word, shift) in [("today", 0), ("yesterday", 1), ("tomorrow", -1)] {
        if let Some(i) = low.find(word) {
            let rest = low[i + word.len()..].trim_start_matches(|c: char| !c.is_ascii_digit()).to_string();
            let day = now.div_euclid(DAY) * DAY - shift * DAY;
            let time = ["HH:mm:ss", "hh:mm tt", "HH:mm"].iter().find_map(|f| parse(&rest, f, now)).map_or(0, |t| t.rem_euclid(DAY));
            return Some(day + time);
        }
    }
    let flat = v.replacen('T', " ", usize::from(v.as_bytes().get(10) == Some(&b'T')));
    for f in ["yyyy-MM-dd HH:mm:ss.fff zzz", "yyyy-MM-dd HH:mm:ss.fff", "yyyy-MM-dd HH:mm:ss zzz", "yyyy-MM-dd HH:mm:ss", "yyyy-MM-dd HH:mm zzz", "yyyy-MM-dd HH:mm", "yyyy-MM-dd", "ddd, dd MMM yyyy HH:mm:ss zzz",
        "ddd, dd MMM yyyy HH:mm:ss", "dd MMM yyyy HH:mm:ss", "dd MMM yyyy HH:mm", "dd MMM yyyy", "MMM dd yyyy HH:mm", "MMM dd, yyyy", "MMM dd yyyy", "MM/dd/yyyy HH:mm:ss zzz", "MM/dd/yyyy HH:mm:ss", "MM/dd/yyyy HH:mm", "MM/dd/yyyy", "yyyy/MM/dd HH:mm:ss", "yyyy/MM/dd",
        "MM-dd HH:mm", "MM-dd yyyy", "MM-dd", "dd MMM", "MMM dd", "HH:mm"] {
        if let Some(t) = parse(&flat, f, now) {
            return Some(t);
        }
    }
    ago(v, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        let now = guess("2026-12-28 12:00:00", 0).unwrap();
        assert_eq!(iso(now), "2026-12-28T12:00:00Z");
        for (v, f, want) in [
            ("25/12/2026 18:30 +01:00", "dd/MM/yyyy HH:mm zzz", "2026-12-25T17:30:00Z"),
            ("Wed, 02 Oct 2024 13:00:00 +0200", "ddd, dd MMM yyyy HH:mm:ss zzz", "2024-10-02T11:00:00Z"),
            ("Jan 5 2025, 09:07", "MMM d yyyy, HH:mm", "2025-01-05T09:07:00Z"),
            ("12:05 AM 3-Feb-24", "hh:mm tt d-MMM-yy", "2024-02-03T00:05:00Z"),
            ("2026-01-0218:00:01 -05:00", "yyyy-MM-ddHH:mm:ss zzz", "2026-01-02T23:00:01Z"),
            ("12.30", "MM.dd", "2025-12-30T00:00:00Z"),
        ] {
            assert_eq!(parse(v, f, now).map(iso).as_deref(), Some(want), "{v}");
        }
        for (v, want) in [("2 hours and 1 day", "2026-12-27T10:00:00Z"), ("9hr,12m,39s", "2026-12-28T02:47:21Z"), ("a week ago", "2026-12-21T12:00:00Z"), ("Yesterday at 15:30", "2026-12-27T15:30:00Z"),
            ("1700000000", "2023-11-14T22:13:20Z"), ("2025-03-04T05:06:07.000000Z", "2025-03-04T05:06:07Z"), ("just now", "2026-12-28T12:00:00Z")] {
            assert_eq!(guess(v, now).map(iso).as_deref(), Some(want), "{v}");
        }
        for bad in ["", "nic", "99/99/9999", "áéí 5", "2026-13-40"] {
            let _ = (guess(bad, now), parse(bad, "dd/MM/yyyy", now));
        }
        assert_eq!(parse("áno", "dd/MM", now), None);
    }
}
