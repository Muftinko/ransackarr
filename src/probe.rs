//! What the video really contains. ffprobe reads the details, without it at least the resolution and languages come from the header (MKV, MP4, AVI).
//! The file is foreign input: every length is checked and a damaged header only means "unknown".

use crate::parser::Release;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

/// Data from ffprobe. An empty field means the file does not state it.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Media {
    pub width: u64,
    pub height: u64,
    pub seconds: i64,
    pub video: Option<String>,
    pub bits: Option<u8>,
    pub hdr: Vec<String>,
    pub audio: Vec<Track>,
    pub subtitles: Vec<String>,
    /// True when the file contains bitmap subtitles (PGS, VOBSUB, DVB) that often require transcoding.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub image_subtitles: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    /// The language code from the file, empty when unknown.
    pub language: String,
    pub codec: String,
    pub channels: String,
}

impl Media {
    pub fn resolution(&self) -> Option<u16> {
        class(self.width, self.height)
    }
}

/// A longer text from the file would only break the page.
fn short(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(24).collect()
}

fn tag(s: &Value) -> String {
    let l = s["tags"]["language"].as_str().unwrap_or_default().to_lowercase();
    if ["und", "unk", "mis", "zxx"].contains(&l.as_str()) { String::new() } else { language(&l).map_or_else(|| short(&l), String::from) }
}

fn media_from(v: &Value) -> Option<Media> {
    let mut m = Media { seconds: v["format"]["duration"].as_str().and_then(|d| d.parse::<f64>().ok()).filter(|d| (0.0..1e7).contains(d)).unwrap_or(0.0) as i64, ..Default::default() };
    for s in v["streams"].as_array()? {
        let codec = s["codec_name"].as_str().unwrap_or("unknown");
        let profile = s["profile"].as_str().unwrap_or_default();
        match s["codec_type"].as_str().unwrap_or_default() {
            // A movie cover pretends to be a video track.
            "video" if m.video.is_none() && s["disposition"]["attached_pic"] != 1 => {
                (m.width, m.height) = (s["width"].as_u64().unwrap_or(0), s["height"].as_u64().unwrap_or(0));
                m.video = Some(match codec { "hevc" => "HEVC".into(), "h264" => "H.264".into(), "av1" => "AV1".into(), "vp9" => "VP9".into(), "mpeg4" => "MPEG-4".into(), "mpeg2video" => "MPEG-2".into(), "vc1" => "VC-1".into(), x => short(x) });
                m.bits = s["pix_fmt"].as_str().map(|p| if p.contains("p12") { 12 } else if p.contains("p10") { 10 } else { 8 });
                if s["side_data_list"].as_array().is_some_and(|l| l.iter().any(|d| d["side_data_type"].as_str().is_some_and(|t| t.starts_with("DOVI")))) {
                    m.hdr.push("Dolby Vision".into());
                }
                match s["color_transfer"].as_str() {
                    Some("smpte2084") => m.hdr.push("HDR10".into()),
                    Some("arib-std-b67") => m.hdr.push("HLG".into()),
                    _ => {}
                }
            }
            "audio" if m.audio.len() < 40 => {
                let name = match codec { "ac3" => "Dolby Digital", "eac3" => "Dolby Digital Plus", "truehd" => "TrueHD", "aac" => "AAC", "mp3" => "MP3", "flac" => "FLAC", "opus" => "Opus", "vorbis" => "Vorbis", "dts" if profile.starts_with("DTS") => profile, "dts" => "DTS", x if x.starts_with("pcm") => "PCM", x => x };
                let atmos = if profile.contains("Atmos") { " Atmos" } else { "" };
                let channels = match s["channels"].as_i64().unwrap_or(0) { 0 => String::new(), 6 => "5.1".into(), 7 => "6.1".into(), 8 => "7.1".into(), n => format!("{n}.0") };
                m.audio.push(Track { language: tag(s), codec: short(name) + atmos, channels });
            }
            "subtitle" if m.subtitles.len() < 80 => {
                if ["hdmv_pgs_subtitle", "dvd_subtitle", "dvb_subtitle", "xsub"].contains(&codec) {
                    m.image_subtitles = true;
                }
                let l = tag(s);
                if !m.subtitles.contains(&l) {
                    m.subtitles.push(l);
                }
            }
            _ => {}
        }
    }
    m.video.is_some().then_some(m)
}

/// `Err` means that ffprobe is missing or does not answer. `Ok(None)` that the file is not a readable video.
pub async fn media(path: &Path) -> std::io::Result<Option<Media>> {
    // The prefix prevents a file name from being taken as an address or an option.
    let mut file = std::ffi::OsString::from("file:");
    file.push(path);
    let mut cmd = tokio::process::Command::new(std::env::var_os("RANSACKARR_FFPROBE").unwrap_or_else(|| "ffprobe".into()));
    cmd.args(["-v", "error", "-protocol_whitelist", "file", "-print_format", "json", "-show_format", "-show_streams", "-i"]).arg(file);
    let run = cmd.stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).output();
    let out = tokio::time::timeout(Duration::from_secs(60), run).await??;
    Ok(serde_json::from_slice(&out.stdout).ok().as_ref().and_then(media_from))
}

#[derive(Debug, Default, PartialEq)]
pub struct Video {
    pub resolution: Option<u16>,
    pub audio: Vec<&'static str>,
}

/// Fills in what the name did not say. The resolution from the file is valid even when the name claims another.
/// Languages in the name take precedence, tracks tend to be labelled wrong or not at all.
pub async fn complete(r: &mut Release, path: PathBuf) -> Option<Media> {
    if let Ok(Some(m)) = media(&path).await {
        r.resolution = m.resolution().or(r.resolution);
        if r.audio.is_empty() {
            for t in &m.audio {
                add(&mut r.audio, &t.language);
            }
        }
        return Some(m);
    }
    if r.resolution.is_some() && !r.audio.is_empty() {
        return None;
    }
    let v = tokio::task::spawn_blocking(move || read(&path)).await.unwrap_or_default();
    r.resolution = r.resolution.or(v.resolution);
    if r.audio.is_empty() {
        r.audio = v.audio;
    }
    None
}

pub fn read(path: &Path) -> Video {
    let Ok(mut f) = File::open(path) else { return Video::default() };
    let mut head = [0; 72];
    if f.read_exact(&mut head).is_err() || f.rewind().is_err() {
        return Video::default();
    }
    if head[..4] == [0x1A, 0x45, 0xDF, 0xA3] {
        matroska(&mut f).unwrap_or_default()
    } else if &head[4..8] == b"ftyp" {
        mp4(&mut f).unwrap_or_default()
    } else if &head[..4] == b"RIFF" && &head[24..28] == b"avih" {
        let n = |at: usize| u64::from(u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]));
        Video { resolution: class(n(64), n(68)), audio: vec![] }
    } else {
        Video::default()
    }
}

/// Cropped black bars change the height, the older 4:3 ratio the width. So one of them is enough.
fn class(w: u64, h: u64) -> Option<u16> {
    match (w, h) {
        (0, _) | (_, 0) => None,
        _ if w > 2600 || h > 1500 => Some(2160),
        _ if w > 1400 || h > 900 => Some(1080),
        _ if w > 1000 || h > 620 => Some(720),
        _ if h > 500 => Some(576),
        _ => Some(480),
    }
}

fn language(code: &str) -> Option<&'static str> {
    Some(match code.get(..3).unwrap_or(code).trim_end_matches('-') {
        "cze" | "ces" | "cs" => "cs",
        "slo" | "slk" | "sk" => "sk",
        "eng" | "en" => "en",
        "ger" | "deu" | "de" => "de",
        "pol" | "pl" => "pl",
        "hun" | "hu" => "hu",
        "fre" | "fra" | "fr" => "fr",
        "ita" | "it" => "it",
        "spa" | "es" => "es",
        _ => return None,
    })
}

fn add(list: &mut Vec<&'static str>, code: &str) {
    if let Some(l) = language(code) && !list.contains(&l) {
        list.push(l);
    }
}

/// The number of an element including its length bit, then the size without it. `None` for the size means unknown.
fn element(r: &mut impl Read) -> Option<(u32, Option<u64>)> {
    let mut b = [0];
    r.read_exact(&mut b).ok()?;
    let n = b[0].leading_zeros();
    if n > 3 {
        return None;
    }
    let mut id = u32::from(b[0]);
    for _ in 0..n {
        r.read_exact(&mut b).ok()?;
        id = id << 8 | u32::from(b[0]);
    }
    r.read_exact(&mut b).ok()?;
    let n = b[0].leading_zeros();
    if n > 7 {
        return None;
    }
    let mut size = u64::from(b[0]) & ((1 << (7 - n)) - 1);
    for _ in 0..n {
        r.read_exact(&mut b).ok()?;
        size = size << 8 | u64::from(b[0]);
    }
    Some((id, (size != (1 << (7 * (n + 1))) - 1).then_some(size)))
}

fn children(mut data: &[u8]) -> Vec<(u32, &[u8])> {
    let mut out = vec![];
    while !data.is_empty() {
        let Some((id, Some(size))) = element(&mut data) else { break };
        let Some((body, rest)) = usize::try_from(size).ok().and_then(|n| data.split_at_checked(n)) else { break };
        out.push((id, body));
        data = rest;
    }
    out
}

fn number(b: &[u8]) -> u64 {
    b.iter().take(8).fold(0, |n, x| n << 8 | u64::from(*x))
}

fn matroska(f: &mut File) -> Option<Video> {
    let (_, size) = element(f)?;
    f.seek_relative(i64::try_from(size?).ok()?).ok()?;
    let (0x1853_8067, _) = element(f)? else { return None };
    // The tracks tend to be right at the beginning, before the picture.
    for _ in 0..64 {
        let (id, size) = element(f)?;
        let size = size?;
        if id == 0x1F43_B675 {
            return None;
        }
        if id != 0x1654_AE6B {
            f.seek_relative(i64::try_from(size).ok()?).ok()?;
            continue;
        }
        let mut data = vec![];
        f.take(size.min(8 << 20)).read_to_end(&mut data).ok()?;
        let mut v = Video::default();
        for (_, track) in children(&data).into_iter().filter(|c| c.0 == 0xAE) {
            let parts = children(track);
            let get = |id: u32| parts.iter().find(|p| p.0 == id).map(|p| p.1);
            match get(0x83).map(number) {
                Some(1) if v.resolution.is_none() => {
                    let video = children(get(0xE0).unwrap_or_default());
                    let side = |id: u32| video.iter().find(|p| p.0 == id).map_or(0, |p| number(p.1));
                    v.resolution = class(side(0xB0), side(0xBA));
                }
                Some(2) => add(&mut v.audio, std::str::from_utf8(get(0x22_B59D).or(get(0x22_B59C)).unwrap_or_default()).unwrap_or_default()),
                _ => {}
            }
        }
        return Some(v);
    }
    None
}

fn boxes(mut data: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut out = vec![];
    while data.len() >= 8 {
        let size = number(&data[..4]) as usize;
        if size < 8 || size > data.len() {
            break;
        }
        out.push((&data[4..8], &data[8..size]));
        data = &data[size..];
    }
    out
}

fn mp4(f: &mut File) -> Option<Video> {
    let end = f.metadata().ok()?.len();
    let mut at = 0;
    for _ in 0..64 {
        let mut b = [0; 16];
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut b).ok()?;
        let (size, skip) = match number(&b[..4]) {
            1 => (number(&b[8..]), 16),
            0 => (end.checked_sub(at)?, 8),
            n => (n, 8),
        };
        if size < skip {
            return None;
        }
        if &b[4..8] != b"moov" {
            at = at.checked_add(size)?;
            continue;
        }
        f.seek(SeekFrom::Start(at + skip)).ok()?;
        let mut data = vec![];
        f.take((size - skip).min(64 << 20)).read_to_end(&mut data).ok()?;
        let mut v = Video::default();
        for (_, trak) in boxes(&data).into_iter().filter(|x| x.0 == b"trak") {
            let find = |list: &[u8], name: &[u8]| boxes(list).into_iter().find(|x| x.0 == name).map(|x| x.1.to_vec()).unwrap_or_default();
            let (tkhd, mdia) = (find(trak, b"tkhd"), find(trak, b"mdia"));
            let (hdlr, mdhd) = (find(&mdia, b"hdlr"), find(&mdia, b"mdhd"));
            match hdlr.get(8..12) {
                Some(b"vide") if v.resolution.is_none() && tkhd.len() >= 8 => {
                    let s = &tkhd[tkhd.len() - 8..];
                    v.resolution = class(number(&s[..4]) >> 16, number(&s[4..]) >> 16);
                }
                Some(b"soun") => {
                    let from = if mdhd.first() == Some(&1) { 32 } else { 20 };
                    let n = mdhd.get(from..from + 2).map_or(0, number) as u16;
                    let code: String = [10, 5, 0].iter().map(|s| char::from((n >> s & 31) as u8 + 0x60)).collect();
                    add(&mut v.audio, &code);
                }
                _ => {}
            }
        }
        return Some(v);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(id: &[u8], body: &[u8]) -> Vec<u8> {
        [id, &(0x1000_0000 | body.len() as u32).to_be_bytes(), body].concat()
    }

    pub fn mkv(w: u16, h: u16, langs: &[&str]) -> Vec<u8> {
        let mut tracks = el(&[0xAE], &[el(&[0x83], &[1]), el(&[0xE0], &[el(&[0xB0], &w.to_be_bytes()), el(&[0xBA], &h.to_be_bytes())].concat())].concat());
        for l in langs {
            tracks.extend(el(&[0xAE], &[el(&[0x83], &[2]), el(&[0x22, 0xB5, 0x9C], l.as_bytes())].concat()));
        }
        let inner = [el(&[0xEC], &[0; 90]), el(&[0x16, 0x54, 0xAE, 0x6B], &tracks)].concat();
        [el(&[0x1A, 0x45, 0xDF, 0xA3], &[0; 20]), vec![0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF], inner].concat()
    }

    fn check(name: &str, data: &[u8]) -> Video {
        let p = std::env::temp_dir().join(format!("ransackarr-probe-{}-{name}", std::process::id()));
        std::fs::write(&p, data).unwrap();
        let v = read(&p);
        std::fs::remove_file(p).unwrap();
        v
    }

    #[test]
    fn headers() {
        let good = mkv(3840, 1600, &["cze", "eng", "und", "cze"]);
        assert_eq!(check("a", &good), Video { resolution: Some(2160), audio: vec!["cs", "en"] });
        let bx = |n: &[u8], b: &[u8]| [&(b.len() as u32 + 8).to_be_bytes()[..], n, b].concat();
        let tkhd = [vec![0; 76], (1920u32 << 16).to_be_bytes().to_vec(), (800u32 << 16).to_be_bytes().to_vec()].concat();
        let hdlr = |t: &[u8]| bx(b"hdlr", &[&[0; 8], t, &[0; 12]].concat());
        let lang = ((19u16 << 10) | (12 << 5) | 11).to_be_bytes();
        let moov = [bx(b"trak", &[bx(b"tkhd", &tkhd), bx(b"mdia", &hdlr(b"vide"))].concat()),
            bx(b"trak", &bx(b"mdia", &[hdlr(b"soun"), bx(b"mdhd", &[&[0; 20][..], &lang, &[0; 2]].concat())].concat()))].concat();
        let mp4 = [bx(b"ftyp", &[0; 16]), bx(b"mdat", &[7; 100]), bx(b"moov", &moov)].concat();
        assert_eq!(check("b", &mp4), Video { resolution: Some(1080), audio: vec!["sk"] });
        // A cut off or damaged file must not bring anything down.
        for file in [&good, &mp4] {
            for n in 0..file.len() {
                check("c", &file[..n]);
                let mut bad = file.clone();
                bad[n] ^= 0xFF;
                check("c", &bad);
            }
        }
    }

    #[test]
    fn ffprobe_output() {
        let v = serde_json::json!({"format": {"duration": "7265.3"}, "streams": [
            {"codec_type": "video", "codec_name": "mjpeg", "disposition": {"attached_pic": 1}, "width": 600, "height": 900},
            {"codec_type": "video", "codec_name": "hevc", "width": 3840, "height": 1600, "pix_fmt": "yuv420p10le", "color_transfer": "smpte2084", "side_data_list": [{"side_data_type": "DOVI configuration record"}]},
            {"codec_type": "audio", "codec_name": "truehd", "profile": "Dolby TrueHD + Dolby Atmos", "channels": 8, "tags": {"language": "eng"}},
            {"codec_type": "audio", "codec_name": "dts", "profile": "DTS-HD MA", "channels": 6, "tags": {"language": "cze"}},
            {"codec_type": "audio", "codec_name": "ac3", "channels": 2, "tags": {"language": "und"}},
            {"codec_type": "subtitle", "codec_name": "subrip", "tags": {"language": "slo"}}, {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle", "tags": {"language": "slo"}}, {"codec_type": "subtitle", "tags": {"language": "jpn"}}]});
        let m = media_from(&v).unwrap();
        assert_eq!((m.resolution(), m.seconds, m.video.as_deref(), m.bits, m.image_subtitles), (Some(2160), 7265, Some("HEVC"), Some(10), true));
        assert_eq!((m.hdr, m.subtitles), (vec!["Dolby Vision".to_string(), "HDR10".into()], vec!["sk".to_string(), "jpn".into()]));
        let audio: Vec<_> = m.audio.iter().map(|t| format!("{}|{}|{}", t.language, t.codec, t.channels)).collect();
        assert_eq!(audio, ["en|TrueHD Atmos|7.1", "cs|DTS-HD MA|5.1", "|Dolby Digital|2.0"]);
        assert_eq!(media_from(&serde_json::json!({"streams": []})), None);
    }

    #[test]
    fn resolution_classes() {
        assert_eq!([class(1920, 804), class(1440, 1080), class(1280, 536), class(720, 576), class(640, 352), class(0, 5)], [Some(1080), Some(1080), Some(720), Some(576), Some(480), None]);
    }
}
