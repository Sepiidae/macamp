//! Player core: queue, transport, shuffle/repeat, video, persisted settings and the
//! command dispatcher used by both the GUI and the local control socket (MCP bridge).

use crate::audio::dsp::{eq_presets, EqSettings};
use crate::audio::Engine;
use crate::library::Library;
use crate::playlist::{entry_for, Entry};
use crate::util::{collect_media, Rng};
use crate::video::VideoPlayer;
use crate::viz::stage::PRESETS;
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayState {
    Stopped,
    Playing,
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Tab {
    #[default]
    Visualizer,
    Video,
    Library,
    Tv,
    Network,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct VizSettings {
    /// 0 = spectrum, 1 = oscilloscope, 2 = off
    pub mini_mode: u8,
    pub stage_preset: usize,
    pub auto_cycle: bool,
    pub cycle_secs: f32,
    #[serde(skip)]
    pub preset_gen: u64,
    /// Reduce motion and flashing: None follows the operating system's setting.
    #[serde(default)]
    pub reduce_motion: Option<bool>,
    /// Show a still screen instead of the visualizer.
    #[serde(default)]
    pub visuals_off: bool,
}

impl VizSettings {
    /// The small player-window display mode; "Visuals off" blanks it too.
    pub fn mini_mode(&self) -> u8 {
        if self.visuals_off { 2 } else { self.mini_mode }
    }

    pub fn calm(&self) -> bool {
        self.reduce_motion.unwrap_or_else(crate::system_reduce_motion)
    }
}

impl Default for VizSettings {
    fn default() -> Self {
        VizSettings { mini_mode: 0, stage_preset: 0, auto_cycle: true, cycle_secs: 25.0, preset_gen: 0, reduce_motion: None, visuals_off: false }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct Settings {
    volume: Option<f32>,
    balance: Option<f32>,
    eq: Option<EqSettings>,
    shuffle: Option<bool>,
    repeat: Option<Repeat>,
    viz: Option<VizSettings>,
    playlist: Option<Vec<Entry>>,
    current: Option<usize>,
    #[serde(default)]
    skin: Option<String>,
    #[serde(default)]
    intro_played: bool,
    #[serde(default)]
    captions: bool,
    #[serde(default)]
    text_scale: Option<f32>,
    #[serde(default)]
    classic_readable: bool,
}

/// The startup clip (scripts/make_intro.sh), played once on first launch like a certain
/// llama-whipping player used to.
const INTRO_MP3: &[u8] = include_bytes!("../assets/intro.mp3");

/// The intro written out to the data directory, so it plays like any other file.
pub fn intro_path() -> PathBuf {
    let p = crate::util::data_dir().join("intro.mp3");
    if std::fs::metadata(&p).map(|m| m.len() != INTRO_MP3.len() as u64).unwrap_or(true) {
        let _ = std::fs::write(&p, INTRO_MP3);
    }
    p
}

/// Smallest and largest interface size (text size setting).
pub const TEXT_SCALE_MIN: f32 = 0.75;
pub const TEXT_SCALE_MAX: f32 = 2.0;

pub struct Core {
    pub engine: Engine,
    pub playlist: Vec<Entry>,
    pub current: Option<usize>,
    pub state: PlayState,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub video: Option<VideoPlayer>,
    pub lib: Option<Library>,
    pub viz: VizSettings,
    /// Requests from remote clients for the GUI (switch tab, reload library, ...).
    pub ui_tab_request: Option<Tab>,
    /// Media server (name or id) and folder id the NETWORK tab should open.
    pub ui_net_request: Option<(String, String)>,
    pub library_changed: bool,
    pub playlist_gen: u64,
    /// Classic skin in use (None = RustyAmp's own look); bump `skin_gen` after changing it.
    pub skin: Option<String>,
    pub skin_gen: u64,
    /// The intro has played once (first launch).
    pub intro_played: bool,
    /// Closed captions / subtitles switched on (saved).
    pub captions_on: bool,
    /// Caption tracks of the video playing now.
    pub captions: Option<crate::captions::Captions>,
    /// Interface size (1.0 = normal), saved.
    pub text_scale: f32,
    /// Classic skins: regular font for the title display and text colours raised to 4.5:1.
    pub classic_readable: bool,
    rng: Rng,
    history: Vec<usize>,
    fail_streak: usize,
    current_probe: Option<crate::probe::ProbeInfo>,
}

impl Core {
    pub fn new() -> Self {
        let lib = match Library::open_default() {
            Ok(l) => Some(l),
            Err(e) => {
                eprintln!("rustyamp: library unavailable: {e}");
                None
            }
        };
        let mut core = Core {
            engine: Engine::new(),
            playlist: Vec::new(),
            current: None,
            state: PlayState::Stopped,
            shuffle: false,
            repeat: Repeat::Off,
            video: None,
            lib,
            viz: VizSettings::default(),
            ui_tab_request: None,
            ui_net_request: None,
            library_changed: false,
            playlist_gen: 0,
            skin: None,
            skin_gen: 0,
            intro_played: false,
            captions_on: false,
            captions: None,
            text_scale: 1.0,
            classic_readable: false,
            rng: Rng::new(),
            history: Vec::new(),
            fail_streak: 0,
            current_probe: None,
        };
        core.load_settings();
        core
    }

    fn settings_path() -> PathBuf {
        crate::util::data_dir().join("settings.json")
    }

    fn load_settings(&mut self) {
        let Ok(text) = std::fs::read_to_string(Self::settings_path()) else { return };
        let Ok(s) = serde_json::from_str::<Settings>(&text) else { return };
        if let Some(v) = s.volume {
            self.engine.set_volume(v);
        }
        if let Some(b) = s.balance {
            self.engine.set_balance(b);
        }
        if let Some(eq) = s.eq {
            self.engine.set_eq(eq);
        }
        self.shuffle = s.shuffle.unwrap_or(false);
        self.repeat = s.repeat.unwrap_or_default();
        if let Some(v) = s.viz {
            self.viz = v;
        }
        self.skin = s.skin;
        self.intro_played = s.intro_played;
        self.captions_on = s.captions;
        self.text_scale = s.text_scale.unwrap_or(1.0).clamp(TEXT_SCALE_MIN, TEXT_SCALE_MAX);
        self.classic_readable = s.classic_readable;
        if let Some(p) = s.playlist {
            self.playlist = p;
            self.current = s.current.filter(|c| *c < self.playlist.len());
        }
    }

    pub fn save_settings(&self) {
        let s = Settings {
            volume: Some(self.engine.volume()),
            balance: Some(self.engine.balance()),
            eq: Some(self.engine.eq()),
            shuffle: Some(self.shuffle),
            repeat: Some(self.repeat),
            viz: Some(self.viz.clone()),
            playlist: Some(self.playlist.clone()),
            current: self.current,
            skin: self.skin.clone(),
            intro_played: self.intro_played,
            captions: self.captions_on,
            text_scale: Some(self.text_scale),
            classic_readable: self.classic_readable,
        };
        if let Ok(text) = serde_json::to_string_pretty(&s) {
            let tmp = Self::settings_path().with_extension("json.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(tmp, Self::settings_path());
            }
        }
    }

    // ---- queue -------------------------------------------------------------------------------

    pub fn add_paths(&mut self, paths: &[PathBuf]) -> usize {
        let (urls, local): (Vec<PathBuf>, Vec<PathBuf>) =
            paths.iter().cloned().partition(|p| crate::tv::is_stream(&p.to_string_lossy()));
        for u in &urls {
            let s = u.to_string_lossy().to_string();
            self.playlist.push(Entry { path: u.clone(), title: s, artist: String::new(), album: String::new(), duration: None, is_video: false });
        }
        let files = collect_media(&local);
        let n = files.len() + urls.len();
        for f in files {
            let e = entry_for(&f, self.lib.as_ref());
            self.playlist.push(e);
        }
        self.playlist_gen += 1;
        n
    }

    /// Play the intro clip, adding it to the playlist if it isn't there.
    pub fn play_intro(&mut self) {
        let path = intro_path();
        let idx = match self.playlist.iter().position(|e| e.path == path) {
            Some(i) => i,
            None => {
                self.playlist.push(entry_for(&path, self.lib.as_ref()));
                self.playlist_gen += 1;
                self.playlist.len() - 1
            }
        };
        self.intro_played = true;
        self.play_index(idx);
        self.save_settings();
    }

    /// Queue a network stream (internet radio, or live TV when `is_video`) and play it.
    pub fn play_url(&mut self, url: &str, title: &str, is_video: bool) {
        let path = PathBuf::from(url);
        let idx = match self.playlist.iter().position(|e| e.path == path) {
            Some(i) => i,
            None => {
                self.playlist.push(Entry {
                    path,
                    title: if title.is_empty() { url.to_string() } else { title.to_string() },
                    artist: String::new(),
                    album: String::new(),
                    duration: None,
                    is_video,
                });
                self.playlist_gen += 1;
                self.playlist.len() - 1
            }
        };
        self.play_index(idx);
    }

    /// Queue items from a network media server; optionally replace the queue and/or start playing
    /// the first of them. Returns how many were added.
    pub fn add_entries(&mut self, entries: Vec<Entry>, replace: bool, play: bool) -> usize {
        if replace {
            self.clear();
        }
        let start = self.playlist.len();
        let n = entries.len();
        self.playlist.extend(entries);
        self.playlist_gen += 1;
        if play && n > 0 {
            self.play_index(start);
        }
        n
    }

    pub fn current_is_stream(&self) -> bool {
        self.current
            .and_then(|c| self.playlist.get(c))
            .map(|e| crate::tv::is_stream(&e.path.to_string_lossy()))
            .unwrap_or(false)
    }

    pub fn clear(&mut self) {
        self.stop();
        self.playlist.clear();
        self.current = None;
        self.history.clear();
        self.playlist_gen += 1;
    }

    pub fn remove_indices(&mut self, mut idx: Vec<usize>) {
        idx.sort_unstable();
        idx.dedup();
        for i in idx.into_iter().rev() {
            if i >= self.playlist.len() {
                continue;
            }
            self.playlist.remove(i);
            match self.current {
                Some(c) if c == i => {
                    self.stop();
                    self.current = None;
                }
                Some(c) if c > i => self.current = Some(c - 1),
                _ => {}
            }
        }
        self.history.clear();
        self.playlist_gen += 1;
    }

    pub fn move_entry(&mut self, from: usize, to: usize) {
        if from >= self.playlist.len() || to >= self.playlist.len() || from == to {
            return;
        }
        let e = self.playlist.remove(from);
        self.playlist.insert(to, e);
        if let Some(c) = self.current {
            self.current = Some(if c == from {
                to
            } else if from < c && to >= c {
                c - 1
            } else if from > c && to <= c {
                c + 1
            } else {
                c
            });
        }
        self.playlist_gen += 1;
    }

    pub fn shuffle_list(&mut self) {
        let cur = self.current.map(|c| self.playlist[c].path.clone());
        let mut list = std::mem::take(&mut self.playlist);
        self.rng.shuffle(&mut list);
        self.playlist = list;
        self.current = cur.and_then(|p| self.playlist.iter().position(|e| e.path == p));
        self.playlist_gen += 1;
    }

    pub fn sort_list(&mut self, key: &str) {
        let cur = self.current.map(|c| self.playlist[c].path.clone());
        match key {
            "title" => self.playlist.sort_by_key(|e| e.title.to_lowercase()),
            "path" => self.playlist.sort_by(|a, b| a.path.cmp(&b.path)),
            "reverse" => self.playlist.reverse(),
            _ => self.playlist.sort_by_key(|e| (e.artist.to_lowercase(), e.album.to_lowercase(), e.path.clone())),
        }
        self.current = cur.and_then(|p| self.playlist.iter().position(|e| e.path == p));
        self.playlist_gen += 1;
    }

    // ---- transport ---------------------------------------------------------------------------

    pub fn play_index(&mut self, i: usize) {
        if i >= self.playlist.len() {
            return;
        }
        self.video = None;
        self.captions = None;
        let path = self.playlist[i].path.clone();
        if let Some(c) = self.current {
            if c != i {
                self.history.push(c);
                if self.history.len() > 500 {
                    self.history.remove(0);
                }
            }
        }
        self.current = Some(i);
        let is_video = self.playlist[i].is_video;
        self.engine.load(path.clone(), 0.0, is_video);
        self.state = PlayState::Playing;
        self.current_probe = None;
        if crate::tv::is_stream(&path.to_string_lossy()) {
            if is_video {
                self.video = VideoPlayer::start_live(&path.to_string_lossy(), self.engine.shared.clone());
                if self.video.is_some() {
                    self.ui_tab_request = Some(Tab::Video);
                    self.captions = Some(crate::captions::Captions::for_live(&path.to_string_lossy(), self.engine.shared.clone()));
                    self.apply_captions();
                }
            }
            return;
        }
        if is_video {
            let target = crate::dlna::target(&path);
            if let Some(p) = crate::probe::ffprobe(&target) {
                self.video = VideoPlayer::start(&target, &p, 0.0, self.engine.shared.clone());
                if self.video.is_some() {
                    self.ui_tab_request = Some(Tab::Video);
                    self.captions = Some(crate::captions::Captions::for_file(&target, &p.subtitles));
                    self.apply_captions();
                }
                self.current_probe = Some(p);
            }
        }
        if let Some(lib) = self.lib.as_ref().filter(|_| !crate::dlna::is_remote(&path)) {
            lib.record_play(&path);
        }
    }

    pub fn play(&mut self) {
        match self.state {
            PlayState::Paused => {
                self.engine.set_paused(false);
                self.state = PlayState::Playing;
            }
            PlayState::Playing => {
                if let Some(c) = self.current {
                    self.play_index(c); // classic: play restarts the track
                }
            }
            PlayState::Stopped => {
                if self.playlist.is_empty() {
                    return;
                }
                let i = self.current.unwrap_or(0).min(self.playlist.len() - 1);
                self.play_index(i);
            }
        }
    }

    pub fn pause(&mut self) {
        match self.state {
            PlayState::Playing => {
                self.engine.set_paused(true);
                self.state = PlayState::Paused;
            }
            PlayState::Paused => {
                self.engine.set_paused(false);
                self.state = PlayState::Playing;
            }
            PlayState::Stopped => {}
        }
    }

    pub fn toggle(&mut self) {
        if self.state == PlayState::Stopped {
            self.play();
        } else {
            self.pause();
        }
    }

    /// Start (or stop) loading captions for the current video to match `captions_on`.
    fn apply_captions(&mut self) {
        let on = self.captions_on;
        if let Some(c) = self.captions.as_mut() {
            let pick = if on { c.selected.or_else(|| c.preferred()) } else { None };
            c.select(pick);
        }
    }

    pub fn set_captions(&mut self, on: bool) {
        self.captions_on = on;
        self.apply_captions();
        self.save_settings();
    }

    /// Switch to another caption track of the current video (turns captions on).
    pub fn select_caption_track(&mut self, idx: usize) {
        self.captions_on = true;
        if let Some(c) = self.captions.as_mut() {
            c.select(Some(idx));
        }
        self.save_settings();
    }

    /// The caption text to show over the video right now.
    pub fn caption_text(&self) -> Option<String> {
        let c = self.captions.as_ref().filter(|_| self.captions_on)?;
        let stream_time = if c.live { crate::audio::source::audio_origin().map(|o| o + self.engine.shared.elapsed()) } else { None };
        c.text_at(self.engine.position(), stream_time)
    }

    pub fn stop(&mut self) {
        self.engine.stop();
        self.video = None;
        self.captions = None;
        self.state = PlayState::Stopped;
    }

    fn pick_next(&mut self, manual: bool) -> Option<usize> {
        let n = self.playlist.len();
        if n == 0 {
            return None;
        }
        if !manual && self.repeat == Repeat::One {
            return self.current;
        }
        if self.shuffle {
            if n == 1 {
                return if self.repeat != Repeat::Off || manual { Some(0) } else { None };
            }
            let cur = self.current.unwrap_or(usize::MAX);
            loop {
                let k = self.rng.below(n);
                if k != cur {
                    return Some(k);
                }
            }
        }
        match self.current {
            None => Some(0),
            Some(c) if c + 1 < n => Some(c + 1),
            Some(_) => {
                if self.repeat == Repeat::All || manual {
                    Some(0)
                } else {
                    None
                }
            }
        }
    }

    pub fn next(&mut self) {
        if let Some(i) = self.pick_next(true) {
            self.play_index(i);
        }
    }

    pub fn previous(&mut self) {
        if self.state != PlayState::Stopped && self.engine.position() > 3.0 {
            self.seek(0.0);
            return;
        }
        let n = self.playlist.len();
        if n == 0 {
            return;
        }
        if self.shuffle {
            if let Some(h) = self.history.pop() {
                if h < n {
                    let cur = self.current;
                    self.play_index(h);
                    self.history.pop(); // don't record the step back
                    let _ = cur;
                    return;
                }
            }
        }
        let i = match self.current {
            Some(c) if c > 0 => c - 1,
            _ => n - 1,
        };
        self.play_index(i);
    }

    pub fn seek(&mut self, secs: f64) {
        if self.state == PlayState::Stopped || self.current_is_stream() {
            return;
        }
        let dur = self.engine.info().duration.unwrap_or(f64::MAX);
        let secs = secs.clamp(0.0, (dur - 0.25).max(0.0));
        self.engine.seek(secs);
        if self.video.is_some() {
            if let (Some(c), Some(p)) = (self.current, self.current_probe.clone()) {
                let path = crate::dlna::target(&self.playlist[c].path);
                self.video = VideoPlayer::start(&path, &p, secs, self.engine.shared.clone());
            }
        }
    }

    /// Called ~10x/second: advances the queue when a track ends.
    pub fn tick(&mut self) {
        // The audio output was reopened at another sample rate: decode the current item again.
        if self.engine.shared.rate_changed.swap(false, std::sync::atomic::Ordering::SeqCst) && self.state != PlayState::Stopped {
            if let Some(c) = self.current {
                let pos = self.engine.position();
                let paused = self.state == PlayState::Paused;
                self.play_index(c);
                if pos > 1.0 {
                    self.seek(pos);
                }
                if paused {
                    self.pause();
                }
            }
            return;
        }
        if self.state != PlayState::Playing || !self.engine.finished() {
            return;
        }
        // A live channel that failed (no free tuner, tuner not sending): stop and say why
        // instead of silently moving on to the next item.
        if self.current_is_stream() {
            let url = self.current.and_then(|c| self.playlist.get(c)).map(|e| e.path.to_string_lossy().into_owned()).unwrap_or_default();
            if let Some(e) = crate::tv::take_stream_error(&url).or_else(|| self.engine.error()) {
                self.stop();
                self.engine.set_error(e);
                return;
            }
        }
        if self.engine.error().is_some() {
            self.fail_streak += 1;
        } else {
            self.fail_streak = 0;
        }
        if self.fail_streak > self.playlist.len().max(1) {
            self.stop();
            self.fail_streak = 0;
            return;
        }
        match self.pick_next(false) {
            Some(i) => self.play_index(i),
            None => {
                self.stop();
                self.current = Some(0).filter(|_| !self.playlist.is_empty());
            }
        }
    }

    pub fn set_preset(&mut self, i: usize) {
        self.viz.stage_preset = i % PRESETS.len();
        self.viz.preset_gen += 1;
    }

    // ---- status / dispatch -------------------------------------------------------------------

    pub fn status(&self) -> Value {
        let info = self.engine.info();
        let cur = self.current.and_then(|c| self.playlist.get(c));
        json!({
            "state": self.state,
            "position": (self.engine.position() * 10.0).round() / 10.0,
            "duration": info.duration.map(|d| (d * 10.0).round() / 10.0),
            "current_index": self.current,
            "track": cur.map(|e| json!({
                "path": e.path, "title": e.title, "artist": e.artist, "album": e.album, "is_video": e.is_video
            })),
            "format": {
                "codec": info.codec, "decoder": info.decoder, "sample_rate": info.sample_rate,
                "channels": info.channels, "bitrate_kbps": info.bitrate_kbps,
                "video": if info.is_video || self.video.is_some() { json!({
                    "width": self.video.as_ref().map(|v| v.width as u32).unwrap_or(info.width),
                    "height": self.video.as_ref().map(|v| v.height as u32).unwrap_or(info.height),
                    "fps": info.fps,
                    "frames_shown": self.video.as_ref().map(|v| v.frame_seq.load(std::sync::atomic::Ordering::Relaxed)),
                }) } else { Value::Null },
            },
            "volume": (self.engine.volume() * 100.0).round(),
            "balance": (self.engine.balance() * 100.0).round(),
            "shuffle": self.shuffle,
            "repeat": self.repeat,
            "queue_length": self.playlist.len(),
            "equalizer": self.engine.eq(),
            "captions": {
                "enabled": self.captions_on,
                "track": self.captions.as_ref().and_then(|c| c.label()),
                "tracks": self.captions.as_ref().map(|c| c.tracks.iter().map(|t| t.label.clone()).collect::<Vec<_>>()).unwrap_or_default(),
            },
            "visualization": {"preset": PRESETS[self.viz.stage_preset % PRESETS.len()], "auto_cycle": self.viz.auto_cycle},
            "error": self.engine.error(),
            "output_device": self.engine.shared.device_name.lock().clone(),
        })
    }

    fn queue_json(&self, offset: usize, limit: usize) -> Value {
        let items: Vec<Value> = self
            .playlist
            .iter()
            .enumerate()
            .skip(offset)
            .take(limit)
            .map(|(i, e)| {
                json!({
                    "index": i, "title": e.title, "artist": e.artist, "album": e.album,
                    "duration": e.duration.map(|d| d.round()), "path": e.path, "is_video": e.is_video,
                    "current": Some(i) == self.current,
                })
            })
            .collect();
        let total: f64 = self.playlist.iter().filter_map(|e| e.duration).sum();
        json!({"length": self.playlist.len(), "current_index": self.current, "total_duration": crate::util::fmt_time(total), "items": items})
    }

    /// Execute a named command (used by the control socket). Returns a JSON result.
    pub fn execute(&mut self, cmd: &str, args: &Value) -> Result<Value> {
        let s = |k: &str| args.get(k).and_then(|v| v.as_str()).map(|s| s.to_string());
        let f = |k: &str| args.get(k).and_then(|v| v.as_f64());
        let b = |k: &str| args.get(k).and_then(|v| v.as_bool());
        let paths = |k: &str| -> Vec<PathBuf> {
            args.get(k)
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|p| p.as_str()).map(PathBuf::from).collect())
                .unwrap_or_default()
        };
        match cmd {
            "status" => {}
            "play" => {
                if let Some(i) = args.get("index").and_then(|v| v.as_u64()) {
                    if i as usize >= self.playlist.len() {
                        return Err(anyhow!("index {i} out of range (queue has {})", self.playlist.len()));
                    }
                    self.play_index(i as usize);
                } else {
                    self.play();
                }
            }
            "pause" => {
                if self.state == PlayState::Playing {
                    self.pause();
                }
            }
            "resume" => {
                if self.state == PlayState::Paused {
                    self.pause();
                } else if self.state == PlayState::Stopped {
                    self.play();
                }
            }
            "toggle" => self.toggle(),
            "stop" => self.stop(),
            "next" => self.next(),
            "previous" => self.previous(),
            "seek" => {
                let dur = self.engine.info().duration.unwrap_or(0.0);
                let mut t = if let Some(p) = f("percent") {
                    dur * p.clamp(0.0, 100.0) / 100.0
                } else {
                    f("seconds").ok_or_else(|| anyhow!("give 'seconds' or 'percent'"))?
                };
                if b("relative").unwrap_or(false) {
                    t += self.engine.position();
                }
                self.seek(t);
            }
            "volume" => {
                if let Some(v) = f("volume") {
                    self.engine.set_volume((v / 100.0) as f32);
                }
                if let Some(v) = f("balance") {
                    self.engine.set_balance((v / 100.0) as f32);
                }
            }
            "mode" => {
                if let Some(v) = b("shuffle") {
                    self.shuffle = v;
                }
                if let Some(r) = s("repeat") {
                    self.repeat = match r.as_str() {
                        "all" => Repeat::All,
                        "one" | "track" => Repeat::One,
                        _ => Repeat::Off,
                    };
                }
                if let Some(t) = s("caption_track") {
                    let idx = self.captions.as_ref().and_then(|c| c.tracks.iter().position(|x| x.label.eq_ignore_ascii_case(&t)));
                    match idx {
                        Some(i) => self.select_caption_track(i),
                        None => bail!("no caption track called {t:?} in the video playing now"),
                    }
                } else if let Some(v) = b("captions") {
                    self.set_captions(v);
                }
            }
            "eq" => {
                let mut eq = self.engine.eq();
                if let Some(p) = s("preset") {
                    let (_, g) = eq_presets()
                        .iter()
                        .find(|(n, _)| n.eq_ignore_ascii_case(&p))
                        .ok_or_else(|| {
                            anyhow!(
                                "unknown preset; choose one of: {}",
                                eq_presets().iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
                            )
                        })?;
                    eq.gains = *g;
                    eq.enabled = true;
                }
                if let Some(e) = b("enabled") {
                    eq.enabled = e;
                }
                if let Some(p) = f("preamp") {
                    eq.preamp = (p as f32).clamp(-12.0, 12.0);
                }
                if let Some(bands) = args.get("bands").and_then(|v| v.as_array()) {
                    for (i, g) in bands.iter().take(10).enumerate() {
                        if let Some(g) = g.as_f64() {
                            eq.gains[i] = (g as f32).clamp(-12.0, 12.0);
                        }
                    }
                }
                self.engine.set_eq(eq);
                return Ok(json!({"equalizer": eq, "bands_hz": crate::audio::dsp::EQ_FREQS, "presets": eq_presets().iter().map(|(n, _)| *n).collect::<Vec<_>>()}));
            }
            "viz" => {
                if let Some(p) = args.get("preset") {
                    let idx = if let Some(i) = p.as_u64() {
                        Some(i as usize)
                    } else if let Some(name) = p.as_str() {
                        let n = name.to_lowercase();
                        PRESETS.iter().position(|x| x.to_lowercase().contains(&n))
                    } else {
                        None
                    };
                    let idx = idx.ok_or_else(|| anyhow!("unknown preset; choose one of: {}", PRESETS.join(", ")))?;
                    self.set_preset(idx);
                    self.ui_tab_request = Some(Tab::Visualizer);
                }
                if let Some(a) = b("auto_cycle") {
                    self.viz.auto_cycle = a;
                }
                if let Some(c) = f("cycle_seconds") {
                    self.viz.cycle_secs = (c as f32).clamp(3.0, 600.0);
                }
                if let Some(m) = s("mini_mode") {
                    self.viz.mini_mode = match m.as_str() {
                        "scope" | "oscilloscope" => 1,
                        "off" => 2,
                        _ => 0,
                    };
                }
                return Ok(json!({
                    "preset": PRESETS[self.viz.stage_preset % PRESETS.len()],
                    "presets": PRESETS, "auto_cycle": self.viz.auto_cycle, "cycle_seconds": self.viz.cycle_secs,
                    "mini_mode": (["spectrum", "oscilloscope", "off"][self.viz.mini_mode.min(2) as usize]),
                }));
            }
            "skin" => {
                if let Some(name) = s("name") {
                    let name = name.trim();
                    if name.is_empty() || name.eq_ignore_ascii_case("none") || name.eq_ignore_ascii_case("native") || name.eq_ignore_ascii_case("rustyamp") || name.eq_ignore_ascii_case("macamp") {
                        self.skin = None;
                    } else {
                        let e = crate::skin::find(name).ok_or_else(|| anyhow!("no skin named {name:?}"))?;
                        crate::skin::load(&e)?;
                        self.skin = Some(e.name);
                    }
                    self.skin_gen += 1;
                    self.save_settings();
                }
                let list: Vec<Value> = crate::skin::list()
                    .into_iter()
                    .map(|e| json!({"name": e.name, "builtin": matches!(e.source, crate::skin::Source::Builtin(_))}))
                    .collect();
                return Ok(json!({"current": self.skin.clone().unwrap_or_else(|| "native".into()), "skins": list}));
            }
            "show" => {
                self.ui_tab_request = Some(match s("tab").as_deref() {
                    Some("video") => Tab::Video,
                    Some("library") => Tab::Library,
                    Some("tv") => Tab::Tv,
                    Some("network") => Tab::Network,
                    _ => Tab::Visualizer,
                });
                if let Some(server) = s("server") {
                    self.ui_tab_request = Some(Tab::Network);
                    self.ui_net_request = Some((server, s("folder").unwrap_or_else(|| "0".into())));
                }
            }
            "queue_get" => {
                let off = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let lim = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(200) as usize;
                return Ok(self.queue_json(off, lim));
            }
            "queue_add" => {
                let p = paths("paths");
                if b("replace").unwrap_or(false) {
                    self.clear();
                }
                let start = self.playlist.len();
                let added = self.add_paths(&p);
                let insert_next = b("next").unwrap_or(false);
                if insert_next && added > 0 {
                    // Move the new block right after the current track.
                    let at = self.current.map(|c| c + 1).unwrap_or(0);
                    let block: Vec<Entry> = self.playlist.drain(start..).collect();
                    for (k, e) in block.into_iter().enumerate() {
                        self.playlist.insert(at + k, e);
                    }
                    if b("play_now").unwrap_or(false) {
                        self.play_index(at);
                    }
                } else if b("play_now").unwrap_or(false) && added > 0 {
                    self.play_index(start);
                }
                return Ok(json!({"added": added, "queue_length": self.playlist.len()}));
            }
            "queue_remove" => {
                let idx: Vec<usize> = args
                    .get("indices")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_u64()).map(|x| x as usize).collect())
                    .unwrap_or_default();
                self.remove_indices(idx);
                return Ok(json!({"queue_length": self.playlist.len()}));
            }
            "queue_move" => {
                let from = args.get("from").and_then(|v| v.as_u64()).ok_or_else(|| anyhow!("missing 'from'"))?;
                let to = args.get("to").and_then(|v| v.as_u64()).ok_or_else(|| anyhow!("missing 'to'"))?;
                self.move_entry(from as usize, to as usize);
                return Ok(self.queue_json(0, 200));
            }
            "queue_clear" => self.clear(),
            "queue_shuffle" => self.shuffle_list(),
            "queue_sort" => self.sort_list(&s("by").unwrap_or_else(|| "artist".into())),
            "net_add" => {
                let entries: Vec<Entry> = args
                    .get("items")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|i| serde_json::from_value::<crate::dlna::Item>(i.clone()).ok()).filter_map(|i| i.entry()).collect())
                    .unwrap_or_default();
                if entries.is_empty() {
                    return Err(anyhow!("no playable items"));
                }
                let n = self.add_entries(entries, b("replace").unwrap_or(false), b("play").unwrap_or(true));
                return Ok(json!({"added": n, "queue_length": self.playlist.len()}));
            }
            "play_url" => {
                let url = s("url").ok_or_else(|| anyhow!("missing url"))?;
                self.play_url(&url, &s("title").unwrap_or_default(), b("video").unwrap_or(false));
            }
            "remote" => {
                return match b("enabled") {
                    Some(on) => crate::remote::set_enabled(on),
                    None => Ok(crate::remote::status()),
                };
            }
            "library_changed" => {
                self.library_changed = true;
                return Ok(json!({"ok": true}));
            }
            other => return Err(anyhow!("unknown command '{other}'")),
        }
        Ok(self.status())
    }
}

impl Default for Core {
    fn default() -> Self {
        Self::new()
    }
}
