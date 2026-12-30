//! Subtitles for video files: sidecar .srt/.vtt files and text subtitle tracks inside the
//! file (extracted by ffmpeg as SRT).

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// A text subtitle track inside a media file.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Embedded {
    /// Index among the file's subtitle streams (ffmpeg `0:s:N`).
    pub index: usize,
    pub codec: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub default: bool,
    pub forced: bool,
}

/// Subtitle codecs ffmpeg can turn into text. Picture-based ones (Blu-ray PGS, DVD and DVB
/// bitmaps) can't be shown as text.
pub fn is_text_codec(codec: &str) -> bool {
    matches!(codec, "subrip" | "srt" | "ass" | "ssa" | "mov_text" | "webvtt" | "text" | "eia_608" | "microdvd" | "sami" | "realtext" | "subviewer" | "jacosub" | "mpl2" | "pjs" | "vplayer" | "stl")
}

/// Subtitle files next to a video: `movie.srt`, `movie.en.srt`, `movie.vtt`, ...
pub fn sidecars(video: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(stem)) = (video.parent(), video.file_stem().and_then(|s| s.to_str())) else { return vec![] };
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut found: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let ext = p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            matches!(ext.as_deref(), Some("srt" | "vtt")) && (p.file_stem().and_then(|s| s.to_str()) == Some(stem) || name.starts_with(&format!("{stem}.")))
        })
        .collect();
    // exact name first, then alphabetical
    found.sort_by_key(|p| (p.file_stem().and_then(|s| s.to_str()) != Some(stem), p.clone()));
    found
}

/// Label for a sidecar file: the part between the video's name and the extension, if any
/// (`movie.en.srt` -> "en").
pub fn sidecar_label(video: &Path, sub: &Path) -> String {
    let stem = video.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let sub_stem = sub.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let extra = sub_stem.strip_prefix(stem).unwrap_or("").trim_start_matches('.');
    let ext = sub.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_uppercase();
    if extra.is_empty() {
        format!("{ext} file")
    } else {
        format!("{extra} ({ext} file)")
    }
}

pub fn embedded_label(e: &Embedded) -> String {
    let mut parts = vec![];
    if let Some(t) = e.title.as_ref().filter(|t| !t.is_empty()) {
        parts.push(t.clone());
    }
    if let Some(l) = e.language.as_ref().filter(|l| !l.is_empty() && *l != "und") {
        parts.push(l.clone());
    }
    if e.codec == "eia_608" {
        parts.push("CC".into());
    }
    if e.forced {
        parts.push("forced".into());
    }
    if parts.is_empty() {
        format!("Track {}", e.index + 1)
    } else {
        parts.join(" · ")
    }
}

/// Parse a timestamp: `01:02:03,456`, `01:02:03.456` or `02:03.456`.
fn parse_time(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let parts: Vec<&str> = s.split(':').collect();
    let (h, m, sec) = match parts.as_slice() {
        [h, m, s] => (h.parse::<f64>().ok()?, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        [m, s] => (0.0, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        _ => return None,
    };
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// Remove markup: HTML-like tags (`<i>`, `<font ...>`), ASS override blocks (`{\an8}`) and
/// ASS escapes (`\N` line break, `\h` hard space).
pub fn clean_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth_angle = false;
    let mut depth_brace = false;
    for c in s.chars() {
        match c {
            '<' if !depth_brace => depth_angle = true,
            '>' if depth_angle => depth_angle = false,
            '{' if !depth_angle => depth_brace = true,
            '}' if depth_brace => depth_brace = false,
            _ if depth_angle || depth_brace => {}
            c => out.push(c),
        }
    }
    let out = out.replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ");
    out.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

/// Incremental SRT/WebVTT parser: feed lines, get cues as each block ends.
#[derive(Default)]
pub struct CueParser {
    timing: Option<(f64, f64)>,
    lines: Vec<String>,
}

impl CueParser {
    pub fn line(&mut self, line: &str) -> Option<Cue> {
        let line = line.trim_end_matches(['\r', '\n']).trim_start_matches('\u{feff}');
        if line.trim().is_empty() {
            return self.finish();
        }
        if let Some((a, b)) = line.split_once("-->") {
            let done = self.finish();
            let end = b.split_whitespace().next().unwrap_or("");
            if let (Some(s), Some(e)) = (parse_time(a), parse_time(end)) {
                self.timing = Some((s, e));
            }
            return done;
        }
        if self.timing.is_some() {
            self.lines.push(line.to_string());
        }
        None
    }

    pub fn finish(&mut self) -> Option<Cue> {
        let (start, end) = self.timing.take()?;
        let text = clean_text(&std::mem::take(&mut self.lines).join("\n"));
        (!text.is_empty()).then_some(Cue { start, end, text })
    }
}

pub fn parse(text: &str) -> Vec<Cue> {
    let mut p = CueParser::default();
    let mut cues: Vec<Cue> = text.lines().filter_map(|l| p.line(l)).collect();
    cues.extend(p.finish());
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    cues
}

/// Text of the cues showing at `t` (several can overlap).
pub fn text_at(cues: &[Cue], t: f64) -> Option<String> {
    // cues are sorted by start: look at those that started already
    let n = cues.partition_point(|c| c.start <= t);
    let lines: Vec<&str> = cues[..n].iter().rev().take(16).filter(|c| c.end > t).map(|c| c.text.as_str()).collect();
    (!lines.is_empty()).then(|| lines.into_iter().rev().collect::<Vec<_>>().join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_srt() {
        let srt = "1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Hello</i> there\r\n\r\n2\r\n00:00:03,000 --> 00:00:04,000\r\n{\\an8}Line one\\Nline two\r\n";
        let cues = parse(srt);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0], Cue { start: 1.0, end: 2.5, text: "Hello there".into() });
        assert_eq!(cues[1].text, "Line one\nline two");
        assert_eq!(text_at(&cues, 1.2).as_deref(), Some("Hello there"));
        assert_eq!(text_at(&cues, 2.7), None);
    }

    #[test]
    fn parses_webvtt() {
        let vtt = "WEBVTT\n\nNOTE comment\n\nintro\n00:01.000 --> 00:02.000 align:center\nHi &amp; welcome\n\n01:00:00.000 --> 01:00:01.000\n<v Bob>Later</v>\n";
        let cues = parse(vtt);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].text, "Hi & welcome");
        assert_eq!(cues[1].start, 3600.0);
        assert_eq!(cues[1].text, "Later");
    }

    #[test]
    fn overlapping_cues_stack() {
        let cues = vec![Cue { start: 0.0, end: 10.0, text: "A".into() }, Cue { start: 1.0, end: 2.0, text: "B".into() }];
        assert_eq!(text_at(&cues, 1.5).as_deref(), Some("A\nB"));
    }

    #[test]
    fn finds_sidecars() {
        let dir = std::env::temp_dir().join(format!("rustyamp-subs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["movie.mp4", "movie.srt", "movie.en.vtt", "movie2.srt", "other.srt"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let v = dir.join("movie.mp4");
        let found: Vec<String> = sidecars(&v).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(found, vec!["movie.srt", "movie.en.vtt"]);
        assert_eq!(sidecar_label(&v, &dir.join("movie.en.vtt")), "en (VTT file)");
        std::fs::remove_dir_all(dir).ok();
    }
}
