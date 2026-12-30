//! Media probing through ffprobe (used for video and for formats symphonia can't open).

use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::process::Stdio;

#[derive(Debug, Clone, Default, Serialize)]
pub struct ProbeInfo {
    pub duration: Option<f64>,
    pub has_audio: bool,
    pub has_video: bool,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub bitrate: Option<u64>,
    pub audio_codec: Option<String>,
    pub video_codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Subtitle streams, in order (ffmpeg `0:s:N`).
    pub subtitles: Vec<crate::captions::subs::Embedded>,
}

fn parse_rate(s: &str) -> Option<f64> {
    let mut it = s.split('/');
    let n: f64 = it.next()?.trim().parse().ok()?;
    let d: f64 = it.next().map(|d| d.trim().parse().unwrap_or(1.0)).unwrap_or(1.0);
    if d == 0.0 || n == 0.0 {
        None
    } else {
        Some(n / d)
    }
}

fn tag(tags: &Value, key: &str) -> Option<String> {
    let obj = tags.as_object()?;
    obj.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .and_then(|(_, v)| v.as_str())
        .map(|s| s.to_string())
}

pub fn ffprobe(path: &Path) -> Option<ProbeInfo> {
    let out = crate::util::tool_command(crate::util::ffprobe()?)
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    let mut info = ProbeInfo::default();
    if let Some(streams) = v["streams"].as_array() {
        for s in streams {
            match s["codec_type"].as_str() {
                Some("audio") if !info.has_audio => {
                    info.has_audio = true;
                    info.audio_codec = s["codec_name"].as_str().map(String::from);
                    info.sample_rate = s["sample_rate"].as_str().and_then(|x| x.parse().ok());
                    info.channels = s["channels"].as_u64().map(|c| c as u32);
                }
                Some("video") if !info.has_video => {
                    if s["disposition"]["attached_pic"].as_i64() == Some(1) {
                        continue; // cover art, not real video
                    }
                    let w = s["width"].as_u64().unwrap_or(0) as u32;
                    let h = s["height"].as_u64().unwrap_or(0) as u32;
                    if w == 0 || h == 0 {
                        continue;
                    }
                    info.has_video = true;
                    info.width = w;
                    info.height = h;
                    info.video_codec = s["codec_name"].as_str().map(String::from);
                    info.fps = s["avg_frame_rate"]
                        .as_str()
                        .and_then(parse_rate)
                        .or_else(|| s["r_frame_rate"].as_str().and_then(parse_rate))
                        .filter(|f| *f > 1.0 && *f < 240.0)
                        .unwrap_or(25.0);
                }
                Some("subtitle") => {
                    let tags = &s["tags"];
                    info.subtitles.push(crate::captions::subs::Embedded {
                        index: info.subtitles.len(),
                        codec: s["codec_name"].as_str().unwrap_or("").to_string(),
                        language: tag(tags, "language"),
                        title: tag(tags, "title"),
                        default: s["disposition"]["default"].as_i64() == Some(1),
                        forced: s["disposition"]["forced"].as_i64() == Some(1),
                    });
                }
                _ => {}
            }
        }
    }
    let f = &v["format"];
    info.duration = f["duration"].as_str().and_then(|d| d.parse().ok());
    info.bitrate = f["bit_rate"].as_str().and_then(|d| d.parse().ok());
    info.title = tag(&f["tags"], "title");
    info.artist = tag(&f["tags"], "artist");
    info.album = tag(&f["tags"], "album");
    Some(info)
}
