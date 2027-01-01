//! Small shared helpers: paths, external tools, formatting, randomness.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const AUDIO_EXTS: &[&str] = &[
    "mp3", "aac", "m4a", "m4b", "flac", "wav", "wave", "ogg", "oga", "opus", "aif", "aiff", "aifc",
    "alac", "wma", "ape", "wv", "mka", "caf", "mp2", "mpc", "ac3", "dts", "amr", "au", "snd",
];
pub const VIDEO_EXTS: &[&str] = &[
    "mp4", "m4v", "mkv", "mov", "avi", "webm", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts", "3gp",
    "ogv", "vob",
];
pub const PLAYLIST_EXTS: &[&str] = &["m3u", "m3u8"];

pub fn ext_of(p: &Path) -> String {
    p.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub fn is_video_path(p: &Path) -> bool {
    VIDEO_EXTS.contains(&ext_of(p).as_str())
}

pub fn is_media_path(p: &Path) -> bool {
    let e = ext_of(p);
    AUDIO_EXTS.contains(&e.as_str()) || VIDEO_EXTS.contains(&e.as_str())
}

pub fn is_playlist_path(p: &Path) -> bool {
    PLAYLIST_EXTS.contains(&ext_of(p).as_str())
}

/// Per-user data directory (database, settings, control socket info).
/// Override with the `RUSTYAMP_DATA_DIR` environment variable.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("RUSTYAMP_DATA_DIR") {
        let d = PathBuf::from(d);
        let _ = std::fs::create_dir_all(&d);
        return d;
    }
    let base = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
    let d = base.join("RustyAmp");
    // RustyAmp was called MacAmp up to 0.2: carry its library, settings and skins over.
    let old = base.join("MacAmp");
    if !d.exists() && old.is_dir() {
        let _ = std::fs::rename(&old, &d);
    }
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Locate an executable on PATH, also checking common Homebrew locations
/// (apps launched from Finder get a minimal PATH).
pub fn find_tool(name: &str) -> Option<PathBuf> {
    // Bundled tools (Android ships ffmpeg/ffprobe as lib<name>.so in the native library folder).
    if let Some(dir) = std::env::var_os("RUSTYAMP_TOOLS_DIR") {
        let dir = PathBuf::from(dir);
        for c in [dir.join(name), dir.join(format!("lib{name}.so"))] {
            if c.is_file() {
                return Some(c);
            }
        }
    }
    let name = &if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let c = dir.join(name);
            if c.is_file() {
                return Some(c);
            }
        }
    }
    for d in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/snap/bin", "C:\\ffmpeg\\bin"] {
        let c = Path::new(d).join(name);
        if c.is_file() {
            return Some(c);
        }
    }
    None
}

pub fn ffmpeg() -> Option<&'static Path> {
    static F: OnceLock<Option<PathBuf>> = OnceLock::new();
    F.get_or_init(|| find_tool("ffmpeg")).as_deref()
}

pub fn ffprobe() -> Option<&'static Path> {
    static F: OnceLock<Option<PathBuf>> = OnceLock::new();
    F.get_or_init(|| find_tool("ffprobe")).as_deref()
}

pub fn fmt_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "0:00".into();
    }
    let s = secs as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn random_u64() -> u64 {
    let mut h = RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    h.write_u32(std::process::id());
    h.finish()
}

pub fn random_token() -> String {
    format!("{:016x}{:016x}", random_u64(), random_u64())
}

/// Tiny xorshift PRNG (good enough for shuffle and visuals).
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new() -> Self {
        Rng(random_u64() | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// Uniform in [0, 1).
    pub fn f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }
    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = self.below(i + 1);
            v.swap(i, j);
        }
    }
}

impl Default for Rng {
    fn default() -> Self {
        Self::new()
    }
}

/// Expand files, folders (recursively) and m3u playlists into a list of media files.
pub fn collect_media(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        if p.is_dir() {
            let mut files: Vec<PathBuf> = walkdir::WalkDir::new(p)
                .follow_links(true)
                .into_iter()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_type().is_file() && is_media_path(e.path()))
                .map(|e| e.into_path())
                .collect();
            files.sort();
            out.extend(files);
        } else if is_playlist_path(p) {
            out.extend(crate::playlist::load_m3u(p).into_iter().filter(|x| x.exists()));
        } else if p.is_file() {
            out.push(p.clone());
        }
    }
    out
}

/// Make a string safe to use as a single path component.
pub fn sanitize_component(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    out = out.trim().trim_matches('.').trim().to_string();
    if out.chars().count() > 120 {
        out = out.chars().take(120).collect();
    }
    if out.is_empty() {
        "_".into()
    } else {
        out
    }
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// A `Command` for helper tools that never flashes a console window on Windows.
pub fn tool_command(program: &Path) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_time() {
        assert_eq!(fmt_time(0.0), "0:00");
        assert_eq!(fmt_time(65.4), "1:05");
        assert_eq!(fmt_time(3725.0), "1:02:05");
        assert_eq!(fmt_time(f64::NAN), "0:00");
    }

    #[test]
    fn sanitizes_components() {
        assert_eq!(sanitize_component("AC/DC: Live?"), "AC_DC_ Live_");
        assert_eq!(sanitize_component("  ..  "), "_");
    }

    #[test]
    fn classifies_paths() {
        assert!(is_media_path(Path::new("a/b.MP3")));
        assert!(is_video_path(Path::new("x.mkv")));
        assert!(!is_media_path(Path::new("notes.txt")));
    }
}

/// Where people can support RustyAmp.
pub const SPONSOR_URL: &str = "https://github.com/sponsors/Sepiidae";

/// Open a web page in the default browser.
pub fn open_url(url: &str) -> anyhow::Result<()> {
    #[cfg(target_os = "android")]
    return crate::android::open_url(url);
    #[cfg(not(target_os = "android"))]
    {
        #[cfg(target_os = "macos")]
        let r = std::process::Command::new("open").arg(url).spawn();
        #[cfg(windows)]
        let r = tool_command(Path::new("rundll32")).arg("url.dll,FileProtocolHandler").arg(url).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let r = std::process::Command::new("xdg-open").arg(url).spawn();
        r.map(|_| ()).map_err(|e| anyhow::anyhow!("could not open {url}: {e}"))
    }
}
