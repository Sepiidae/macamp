//! Playlist entries and M3U import/export.

use crate::library::Library;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub path: PathBuf,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    pub duration: Option<f64>,
    #[serde(default)]
    pub is_video: bool,
}

impl Entry {
    pub fn display(&self) -> String {
        if self.artist.is_empty() {
            self.title.clone()
        } else {
            format!("{} - {}", self.artist, self.title)
        }
    }
}

/// Build an entry, preferring library metadata, then file tags, then the file name.
pub fn entry_for(path: &Path, lib: Option<&Library>) -> Entry {
    let is_video = crate::util::is_video_path(path);
    if let Some(t) = lib.and_then(|l| l.track_by_path(path)) {
        return Entry {
            path: path.to_path_buf(),
            title: t.display_title(),
            artist: t.artist.clone().unwrap_or_default(),
            album: t.album.clone().unwrap_or_default(),
            duration: t.duration,
            is_video,
        };
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    let mut e = Entry { path: path.to_path_buf(), title: stem, artist: String::new(), album: String::new(), duration: None, is_video };
    if let Some(m) = crate::library::read_tags(path) {
        if let Some(t) = m.title.filter(|s| !s.trim().is_empty()) {
            e.title = t;
        }
        e.artist = m.artist.unwrap_or_default();
        e.album = m.album.unwrap_or_default();
        e.duration = m.duration;
    }
    e
}

pub fn load_m3u(path: &Path) -> Vec<PathBuf> {
    let base = path.parent().unwrap_or(Path::new("."));
    let Ok(text) = std::fs::read_to_string(path) else { return vec![] };
    text.lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}'))
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let l = l.strip_prefix("file://").unwrap_or(l);
            let p = PathBuf::from(l);
            if p.is_absolute() {
                p
            } else {
                base.join(p)
            }
        })
        .collect()
}

pub fn save_m3u(path: &Path, entries: &[Entry]) -> std::io::Result<()> {
    let mut s = String::from("#EXTM3U\n");
    for e in entries {
        s.push_str(&format!(
            "#EXTINF:{},{}\n{}\n",
            e.duration.map(|d| d.round() as i64).unwrap_or(-1),
            e.display(),
            e.path.display()
        ));
    }
    std::fs::write(path, s)
}
