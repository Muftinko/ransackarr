//! A calendar to subscribe to on the phone (iCalendar, RFC 5545).

use crate::{store::Store, tracker::time};
use anyhow::Result;

#[derive(Debug, sqlx::FromRow)]
struct Entry {
    kind: String,
    id: i64,
    title: String,
    season: Option<i64>,
    number: Option<i64>,
    name: Option<String>,
    date: String,
    minutes: Option<i64>,
}

fn escape(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() || *c == '\n').collect::<String>().replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace('\n', "\\n")
}

/// A line may have at most 75 bytes, a continuation starts with a space.
fn line(out: &mut String, text: &str) {
    let mut used = 0;
    for c in text.chars() {
        if used + c.len_utf8() > 74 {
            out.push_str("\r\n ");
            used = 1;
        }
        out.push(c);
        used += c.len_utf8();
    }
    out.push_str("\r\n");
}

/// "2026-12-28T17:51:00Z" to "20261228T175100Z".
fn compact(date: &str) -> String {
    date.replace(['-', ':'], "")
}

fn render(list: &[Entry], now: i64) -> String {
    let mut out = String::new();
    for l in ["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//MJMProject//Ransackarr//SK", "CALSCALE:GREGORIAN", "METHOD:PUBLISH", "X-WR-CALNAME:Ransackarr", "REFRESH-INTERVAL;VALUE=DURATION:PT6H", "X-PUBLISHED-TTL:PT6H"] {
        line(&mut out, l);
    }
    for e in list {
        let Some(at) = time::guess(&e.date, now) else { continue };
        line(&mut out, "BEGIN:VEVENT");
        let part = e.season.zip(e.number).map(|(s, n)| format!("-{s}-{n}")).unwrap_or_default();
        line(&mut out, &format!("UID:{}-{}{part}@ransackarr", e.kind, e.id));
        line(&mut out, &format!("DTSTAMP:{}", compact(&time::iso(now))));
        // Midnight means that only the day is known.
        if at % 86400 == 0 {
            line(&mut out, &format!("DTSTART;VALUE=DATE:{}", &compact(&time::iso(at))[..8]));
            line(&mut out, &format!("DTEND;VALUE=DATE:{}", &compact(&time::iso(at + 86400))[..8]));
        } else {
            line(&mut out, &format!("DTSTART:{}", compact(&time::iso(at))));
            line(&mut out, &format!("DTEND:{}", compact(&time::iso(at + e.minutes.filter(|m| (1..600).contains(m)).unwrap_or(45) * 60))));
        }
        let summary = match e.season.zip(e.number) {
            Some((s, n)) => format!("{} {s}x{n:02}{}", e.title, e.name.as_ref().map(|t| format!(" {t}")).unwrap_or_default()),
            None => format!("{} (film)", e.title),
        };
        line(&mut out, &format!("SUMMARY:{}", escape(&summary)));
        line(&mut out, "TRANSP:TRANSPARENT");
        line(&mut out, "END:VEVENT");
    }
    line(&mut out, "END:VCALENDAR");
    out
}

impl Store {
    /// Monitored episodes and movies from a month ago to a year ahead.
    pub async fn ical(&self, kind: Option<&str>) -> Result<String> {
        let list: Vec<Entry> = sqlx::query_as(
            "SELECT * FROM (
               SELECT 'series' kind, s.id, s.title, e.season, e.number, e.title name, e.air_date date, json_extract(meta.body, '$.runtime') minutes
               FROM episode e JOIN series s ON s.id = e.series_id LEFT JOIN meta ON meta.kind = 'series' AND meta.tmdb_id = s.tmdb_id WHERE s.monitored AND e.monitored AND e.season > 0
               UNION ALL
               SELECT 'movie', id, title, NULL, NULL, NULL, release_date, NULL FROM movie WHERE monitored)
             WHERE date BETWEEN strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-31 days') AND strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '+366 days') AND (?1 IS NULL OR kind = ?1)
             ORDER BY date, title, season, number LIMIT 3000",
        ).bind(kind).fetch_all(&self.db).await?;
        Ok(render(&list, time::now()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar() {
        let e = |date: &str, name: &str| Entry { kind: "series".into(), id: 7, title: "Silo; dva, tri".into(), season: Some(2), number: Some(3), name: Some(name.into()), date: date.into(), minutes: Some(50) };
        let film = Entry { kind: "movie".into(), id: 1, season: None, number: None, name: None, ..e("2026-12-31T00:00:00Z", "") };
        let text = render(&[e("2027-01-02T20:30:00Z", &"Žltý kôň ".repeat(20)), film], 1_798_000_000);
        assert!(text.lines().all(|l| l.len() <= 75) && text.ends_with("END:VCALENDAR\r\n"));
        let flat = text.replace("\r\n ", "");
        assert!(flat.contains("DTSTART:20270102T203000Z\r\nDTEND:20270102T212000Z"));
        assert!(flat.contains("SUMMARY:Silo\\; dva\\, tri 2x03 Žltý kôň"));
        assert!(flat.contains("DTSTART;VALUE=DATE:20261231\r\nDTEND;VALUE=DATE:20270101"));
        assert!(flat.contains("UID:series-7-2-3@ransackarr") && flat.contains("UID:movie-1@ransackarr"));
    }
}
