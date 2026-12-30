//! Closed captions and subtitles.
//!
//! - Live TV: CEA-608 captions read straight out of the broadcast stream (`ts`), decoded by
//!   `cea608`, and timed on the stream's own clock like the video.
//! - Video files: sidecar `.srt`/`.vtt` files and text subtitle tracks inside the file
//!   (`subs`), timed by playback position.
//!
//! Nothing runs until a track is selected, so captions cost nothing while they're off.

pub mod cea608;
pub mod subs;
pub mod ts;

use parking_lot::Mutex;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use subs::{Cue, Embedded};

#[derive(Clone, Debug)]
pub enum Source {
    /// CEA-608 channel (1 = CC1, 2 = CC2) in a live stream.
    Broadcast { url: String, channel: u8 },
    Sidecar(PathBuf),
    Embedded { path: PathBuf, track: Embedded },
}

#[derive(Clone, Debug)]
pub struct Track {
    pub label: String,
    pub source: Source,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    /// File cues (may still be growing while ffmpeg extracts them).
    Cues(Vec<Cue>),
    /// Live caption screens: (stream time in seconds, text) whenever the screen changed.
    Live(VecDeque<(f64, String)>),
}

pub struct Captions {
    pub tracks: Vec<Track>,
    pub selected: Option<usize>,
    pub live: bool,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    /// Audio clock of a live stream (for RUSTYAMP_AV_DEBUG timing reports).
    clock: Option<Arc<crate::audio::Shared>>,
}

impl Drop for Captions {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Captions {
    fn new(tracks: Vec<Track>, live: bool) -> Self {
        Captions { tracks, selected: None, live, state: Arc::default(), stop: Arc::new(AtomicBool::new(false)), clock: None }
    }

    /// Caption channels of a live broadcast.
    pub fn for_live(url: &str, clock: Arc<crate::audio::Shared>) -> Self {
        let tracks = (1..=2).map(|ch| Track { label: format!("CC{ch}"), source: Source::Broadcast { url: url.to_string(), channel: ch } }).collect();
        let mut c = Self::new(tracks, true);
        c.clock = Some(clock);
        c
    }

    /// Subtitle files next to the video, then text tracks inside it. Network files only get
    /// their embedded tracks when they're local (extracting means reading the whole file).
    pub fn for_file(path: &Path, embedded: &[Embedded]) -> Self {
        let mut tracks: Vec<Track> = subs::sidecars(path).into_iter().map(|p| Track { label: subs::sidecar_label(path, &p), source: Source::Sidecar(p) }).collect();
        let local = path.exists();
        tracks.extend(
            embedded
                .iter()
                .filter(|e| local && subs::is_text_codec(&e.codec))
                .map(|e| Track { label: subs::embedded_label(e), source: Source::Embedded { path: path.to_path_buf(), track: e.clone() } }),
        );
        Self::new(tracks, false)
    }

    /// The track to pick when captions are switched on: a default or forced embedded track,
    /// else the first one.
    pub fn preferred(&self) -> Option<usize> {
        if self.tracks.is_empty() {
            return None;
        }
        let pos = self.tracks.iter().position(|t| matches!(&t.source, Source::Embedded { track, .. } if track.default));
        Some(pos.unwrap_or(0))
    }

    pub fn select(&mut self, idx: Option<usize>) {
        if idx == self.selected {
            return;
        }
        // stop the previous loader and start from a clean slate
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::new(AtomicBool::new(false));
        self.state = Arc::default();
        self.selected = idx.filter(|&i| i < self.tracks.len());
        let Some(track) = self.selected.map(|i| self.tracks[i].clone()) else { return };
        let (state, stop, clock) = (self.state.clone(), self.stop.clone(), self.clock.clone());
        let _ = std::thread::Builder::new().name("captions".into()).spawn(move || match track.source {
            Source::Broadcast { url, channel } => run_live(&url, channel, state, stop, clock),
            Source::Sidecar(p) => {
                let text = std::fs::read(&p).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
                *state.lock() = State::Cues(subs::parse(&text));
            }
            Source::Embedded { path, track } => run_extract(&path, track.index, state, stop),
        });
    }

    /// Caption text to show. `pos` is the playback position (files); `stream_time` is the
    /// broadcast clock of what's being heard right now (live).
    pub fn text_at(&self, pos: f64, stream_time: Option<f64>) -> Option<String> {
        match &*self.state.lock() {
            State::Idle => None,
            State::Cues(c) => subs::text_at(c, pos),
            State::Live(ev) => {
                let t = stream_time?;
                let n = ev.partition_point(|(et, _)| *et <= t);
                let (et, txt) = ev.get(n.checked_sub(1)?)?;
                if txt.is_empty() {
                    // Pop-on captions are usually cleared one frame before the next one is
                    // swapped in: keep the old one up through that gap instead of flickering.
                    let next_soon = ev.get(n).is_some_and(|(nt, _)| nt - et < 0.15);
                    let prev = n.checked_sub(2).and_then(|i| ev.get(i)).map(|(_, s)| s.clone());
                    return prev.filter(|s| next_soon && !s.is_empty());
                }
                Some(txt.clone())
            }
        }
    }

    pub fn label(&self) -> Option<&str> {
        self.selected.map(|i| self.tracks[i].label.as_str())
    }
}

/// Read captions from the live stream (sharing the tuner connection with audio and video).
fn run_live(url: &str, channel: u8, state: Arc<Mutex<State>>, stop: Arc<AtomicBool>, clock: Option<Arc<crate::audio::Shared>>) {
    let debug = std::env::var_os("RUSTYAMP_AV_DEBUG").is_some();
    let rx = match crate::tv::subscribe(url) {
        Ok(rx) => rx,
        Err(e) => {
            eprintln!("rustyamp: captions: {e}");
            return;
        }
    };
    *state.lock() = State::Live(VecDeque::new());
    let mut ex = ts::CcExtractor::default();
    let mut dec = cea608::Decoder::new(channel);
    let mut last = String::new();
    while let Ok(chunk) = rx.recv() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        for (t, a, b) in ex.feed(&chunk) {
            if dec.feed(a, b) {
                let txt = dec.text();
                if txt != last {
                    if debug {
                        // how far ahead of the sound the caption arrived (negative = late)
                        let heard = crate::audio::source::audio_origin().zip(clock.as_ref()).map(|(o, c)| o + c.elapsed());
                        eprintln!("cc: {:+.2}s {}", heard.map(|h| t - h).unwrap_or(f64::NAN), txt.replace('\n', " | "));
                    }
                    last = txt.clone();
                    if let State::Live(ev) = &mut *state.lock() {
                        ev.push_back((t, txt));
                        while ev.len() > 400 {
                            ev.pop_front();
                        }
                    }
                }
            }
        }
    }
}

/// Extract an embedded text track as SRT with ffmpeg, publishing cues as they arrive.
fn run_extract(path: &Path, index: usize, state: Arc<Mutex<State>>, stop: Arc<AtomicBool>) {
    let Some(ff) = crate::util::ffmpeg() else { return };
    let Ok(mut child) = crate::util::tool_command(ff)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", &format!("0:s:{index}"), "-f", "srt", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    *state.lock() = State::Cues(Vec::new());
    let Some(out) = child.stdout.take() else { return };
    let mut parser = subs::CueParser::default();
    let insert = |c: Cue| {
        if let State::Cues(cues) = &mut *state.lock() {
            let at = cues.partition_point(|x| x.start <= c.start);
            cues.insert(at, c);
        }
    };
    for line in BufReader::new(out).lines() {
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            break;
        }
        let Ok(line) = line else { break };
        if let Some(c) = parser.line(&line) {
            insert(c);
        }
    }
    if let Some(c) = parser.finish() {
        insert(c);
    }
    let _ = child.wait();
}
