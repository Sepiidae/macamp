//! Built-in web remote and LAN streaming.
//!
//! When enabled, the player serves a phone/TV-friendly control page on the local network.
//! Every API and media request must carry the access key (`?k=` or `X-RustyAmp-Key`).
//! Media can also be streamed *to* the browser:
//! * browser-playable files are served directly with HTTP Range support (seekable);
//! * everything else is transcoded by ffmpeg, as progressive MP4/MP3 or, for Safari/iOS,
//!   HLS sessions whose unguessable id doubles as the credential for segment requests.

use crate::core::Core;
use crate::library::{Library, Query};
use crate::util::percent_decode;
use crate::viz::{Analyzer, FFT_N, SPECTRUM_BANDS};
use anyhow::{anyhow, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const INDEX_HTML: &str = include_str!("index.html");
pub const DEFAULT_PORT: u16 = 8787;

#[derive(Clone, Serialize, Deserialize)]
struct Config {
    enabled: bool,
    port: u16,
    key: String,
}

impl Default for Config {
    fn default() -> Self {
        Config { enabled: false, port: DEFAULT_PORT, key: new_key() }
    }
}

fn new_key() -> String {
    crate::util::random_token()[..12].to_string()
}

struct State {
    core: Option<Arc<Mutex<Core>>>,
    server: Option<Arc<Server>>,
    cfg: Config,
    error: Option<String>,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State { core: None, server: None, cfg: load_config(), error: None }))
}

fn config_path() -> PathBuf {
    crate::util::data_dir().join("remote.json")
}

fn load_config() -> Config {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_config(c: &Config) {
    if let Ok(t) = serde_json::to_string_pretty(c) {
        let _ = std::fs::write(config_path(), t);
    }
}

/// Called once at startup by the GUI.
pub fn init(core: Arc<Mutex<Core>>) {
    let enabled = {
        let mut st = state().lock();
        st.core = Some(core);
        st.cfg.enabled
    };
    if enabled {
        let _ = set_enabled(true);
    }
    hls_janitor();
}

/// The best guess at this machine's LAN address (no packets are sent).
pub fn lan_ip() -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.168.255.255:9").ok().or_else(|| s.connect("10.255.255.255:9").ok())?;
    let ip = s.local_addr().ok()?.ip();
    if ip.is_unspecified() {
        None
    } else {
        Some(ip)
    }
}

pub fn url() -> Option<String> {
    let st = state().lock();
    st.server.as_ref()?;
    let ip = lan_ip().map(|i| i.to_string()).unwrap_or_else(|| "localhost".into());
    Some(format!("http://{ip}:{}/?k={}", st.cfg.port, st.cfg.key))
}

pub fn status() -> Value {
    let st = state().lock();
    let running = st.server.is_some();
    drop(st);
    json!({"enabled": running, "url": url(), "error": state().lock().error.clone()})
}

pub fn is_running() -> bool {
    state().lock().server.is_some()
}

pub fn regenerate_key() {
    let mut st = state().lock();
    st.cfg.key = new_key();
    save_config(&st.cfg);
}

pub fn set_enabled(on: bool) -> Result<Value> {
    let mut st = state().lock();
    if let Some(s) = st.server.take() {
        s.unblock();
    }
    st.cfg.enabled = on;
    save_config(&st.cfg);
    st.error = None;
    if !on {
        return Ok(json!({"enabled": false}));
    }
    let core = st.core.clone().ok_or_else(|| anyhow!("the remote runs inside the player window"))?;
    let server = match Server::http(("0.0.0.0", st.cfg.port)) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            st.error = Some(format!("port {} unavailable: {e}", st.cfg.port));
            st.cfg.enabled = false;
            return Err(anyhow!("port {} unavailable: {e}", st.cfg.port));
        }
    };
    st.server = Some(server.clone());
    drop(st);
    std::thread::Builder::new().name("web-remote".into()).spawn(move || {
        for req in server.incoming_requests() {
            let core = core.clone();
            std::thread::spawn(move || handle(req, core));
        }
    })?;
    Ok(status())
}

// ---- request handling --------------------------------------------------------------------------

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("valid header")
}

fn json_response(v: &Value, code: u16) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_data(v.to_string().into_bytes())
        .with_status_code(StatusCode(code))
        .with_header(header("Content-Type", "application/json"))
        .with_header(header("Cache-Control", "no-store"))
}

fn parse_query(q: &str) -> HashMap<String, String> {
    q.split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect()
}

fn handle(mut req: Request, core: Arc<Mutex<Core>>) {
    let url = req.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
    let path = path.to_string();
    let q = parse_query(query);

    if path == "/" || path == "/index.html" {
        let r = Response::from_string(INDEX_HTML)
            .with_header(header("Content-Type", "text/html; charset=utf-8"))
            .with_header(header("Cache-Control", "no-store"));
        let _ = req.respond(r);
        return;
    }
    if let Some(rest) = path.strip_prefix("/hls/") {
        serve_hls(req, rest);
        return;
    }

    let key = state().lock().cfg.key.clone();
    let given = q.get("k").cloned().or_else(|| {
        req.headers()
            .iter()
            .find(|h| h.field.equiv("X-RustyAmp-Key"))
            .map(|h| h.value.as_str().to_string())
    });
    if given.as_deref() != Some(key.as_str()) {
        let _ = req.respond(json_response(&json!({"error": "invalid or missing access key"}), 401));
        return;
    }

    let mut body = String::new();
    if *req.method() == Method::Post {
        let _ = req.as_reader().take(1 << 20).read_to_string(&mut body);
    }
    let body: Value = serde_json::from_str(&body).unwrap_or(json!({}));

    if let Some(id) = path.strip_prefix("/media/track/") {
        let id: i64 = id.parse().unwrap_or(-1);
        match Library::open_default().ok().and_then(|l| l.track(id)) {
            Some(t) => serve_media(req, Path::new(&t.path), t.is_video, &q),
            None => {
                let _ = req.respond(json_response(&json!({"error": "no such track"}), 404));
            }
        }
        return;
    }
    if let Some(i) = path.strip_prefix("/media/queue/") {
        let entry = i.parse::<usize>().ok().and_then(|i| core.lock().playlist.get(i).cloned());
        match entry {
            Some(e) if crate::tv::is_stream(&e.path.to_string_lossy()) => {
                if e.is_video {
                    serve_live(req, &e.path.to_string_lossy());
                } else {
                    serve_transcode(req, &e.path.to_string_lossy(), false, 0.0, false);
                }
            }
            Some(e) if crate::dlna::is_remote(&e.path) => {
                let start: f64 = q.get("start").and_then(|s| s.parse().ok()).unwrap_or(0.0);
                serve_transcode(req, &crate::dlna::target(&e.path).to_string_lossy(), e.is_video, start, true);
            }
            Some(e) => serve_media(req, &e.path, e.is_video, &q),
            None => {
                let _ = req.respond(json_response(&json!({"error": "no such queue entry"}), 404));
            }
        }
        return;
    }
    if path == "/media/tv" {
        match q.get("url") {
            Some(u) if u.starts_with("http://") => serve_live(req, u),
            _ => {
                let _ = req.respond(json_response(&json!({"error": "missing url"}), 400));
            }
        }
        return;
    }

    let result = api(&path, &q, &body, &core);
    let resp = match result {
        Ok(v) => json_response(&v, 200),
        Err(e) => json_response(&json!({"error": e.to_string()}), 400),
    };
    let _ = req.respond(resp);
}

fn track_json(t: &crate::library::Track) -> Value {
    json!({
        "id": t.id, "title": t.display_title(), "artist": t.artist, "album": t.album,
        "track": t.track_no, "year": t.year, "duration": t.duration, "rating": t.rating,
        "is_video": t.is_video, "direct": browser_playable(Path::new(&t.path)),
    })
}

fn api(path: &str, q: &HashMap<String, String>, body: &Value, core: &Arc<Mutex<Core>>) -> Result<Value> {
    match path {
        "/api/status" => {
            let c = core.lock();
            let mut s = c.status();
            if let Some(i) = c.current {
                if let Some(e) = c.playlist.get(i) {
                    s["track"]["direct"] = json!(browser_playable(&e.path));
                }
            }
            s["presets"] = json!(crate::viz::stage::PRESETS);
            s["eq_presets"] = json!(crate::audio::dsp::eq_presets().iter().map(|(n, _)| *n).collect::<Vec<_>>());
            Ok(s)
        }
        "/api/cmd" => {
            let cmd = body["cmd"].as_str().ok_or_else(|| anyhow!("missing cmd"))?;
            if matches!(cmd, "queue_add") {
                return Err(anyhow!("use /api/library/play"));
            }
            let args = body.get("args").cloned().unwrap_or(json!({}));
            core.lock().execute(cmd, &args)
        }
        "/api/queue" => core.lock().execute("queue_get", &json!({"limit": 5000})),
        "/api/spectrum" => Ok(spectrum(core)),
        "/api/library/search" => {
            let lib = Library::open_default()?;
            let qy = Query {
                text: q.get("q").cloned().filter(|s| !s.is_empty()),
                artist: q.get("artist").cloned().filter(|s| !s.is_empty()),
                album: q.get("album").cloned().filter(|s| !s.is_empty()),
                genre: q.get("genre").cloned().filter(|s| !s.is_empty()),
                video: q.get("video").map(|v| v == "1"),
                limit: Some(q.get("limit").and_then(|l| l.parse().ok()).unwrap_or(300)),
                sort: q.get("sort").cloned(),
                ..Default::default()
            };
            Ok(json!({"tracks": lib.search(&qy)?.iter().map(track_json).collect::<Vec<_>>()}))
        }
        "/api/library/artists" => {
            let lib = Library::open_default()?;
            Ok(json!(lib.artists(None).into_iter().map(|(a, c)| json!({"name": a, "count": c})).collect::<Vec<_>>()))
        }
        "/api/library/albums" => {
            let lib = Library::open_default()?;
            Ok(json!(lib.albums(q.get("artist").map(|s| s.as_str()))))
        }
        "/api/library/genres" => {
            let lib = Library::open_default()?;
            Ok(json!(lib.genres().into_iter().map(|(g, c)| json!({"name": g, "count": c})).collect::<Vec<_>>()))
        }
        "/api/library/play" => {
            let ids: Vec<i64> = body["ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect()).unwrap_or_default();
            let lib = Library::open_default()?;
            let paths: Vec<String> = lib.tracks_by_ids(&ids).into_iter().map(|t| t.path).collect();
            let mode = body["mode"].as_str().unwrap_or("play");
            let index = body["index"].as_u64().unwrap_or(0) as usize;
            let mut c = core.lock();
            match mode {
                "enqueue" => c.execute("queue_add", &json!({"paths": paths})),
                "next" => c.execute("queue_add", &json!({"paths": paths, "next": true})),
                _ => {
                    c.execute("queue_add", &json!({"paths": paths, "replace": true}))?;
                    c.execute("play", &json!({"index": index}))
                }
            }
        }
        "/api/tv/channels" => {
            static CACHE: OnceLock<Mutex<Option<(Instant, Value)>>> = OnceLock::new();
            let cache = CACHE.get_or_init(|| Mutex::new(None));
            if let Some((t, v)) = cache.lock().as_ref() {
                if t.elapsed() < Duration::from_secs(300) {
                    return Ok(v.clone());
                }
            }
            let v = json!({"channels": crate::tv::all_channels()?});
            *cache.lock() = Some((Instant::now(), v.clone()));
            Ok(v)
        }
        "/api/tv/watch" => {
            let url = body["url"].as_str().ok_or_else(|| anyhow!("missing url"))?;
            let title = body["title"].as_str().unwrap_or("Live TV");
            core.lock().play_url(url, title, true);
            Ok(json!({"ok": true}))
        }
        "/api/hls" => hls_start(body, core),
        _ => Err(anyhow!("unknown endpoint {path}")),
    }
}

fn spectrum(core: &Arc<Mutex<Core>>) -> Value {
    static AN: OnceLock<Mutex<(Analyzer, Instant)>> = OnceLock::new();
    let an = AN.get_or_init(|| Mutex::new((Analyzer::new(), Instant::now())));
    let (shared, playing) = {
        let c = core.lock();
        (c.engine.shared.clone(), c.state == crate::core::PlayState::Playing)
    };
    let (mut l, mut r) = (Vec::new(), Vec::new());
    shared.viz.lock().snapshot(FFT_N, &mut l, &mut r);
    let mut g = an.lock();
    let dt = g.1.elapsed().as_secs_f32();
    g.1 = Instant::now();
    g.0.update(&l, &r, shared.sample_rate() as f32, dt, playing);
    let a = &g.0.a;
    let n = 32;
    let bars: Vec<f32> = (0..n)
        .map(|i| {
            let b0 = i * SPECTRUM_BANDS * 15 / 16 / n;
            let b1 = ((i + 1) * SPECTRUM_BANDS * 15 / 16 / n).max(b0 + 1);
            (a.spectrum[b0..b1].iter().cloned().fold(0.0f32, f32::max) * 100.0).round() / 100.0
        })
        .collect();
    json!({"bars": bars, "beat": a.beat_pulse > 0.5, "level": a.level})
}

// ---- media -------------------------------------------------------------------------------------

fn mime_for(p: &Path) -> &'static str {
    match crate::util::ext_of(p).as_str() {
        "mp3" => "audio/mpeg",
        "m4a" | "m4b" | "aac" | "alac" => "audio/mp4",
        "flac" => "audio/flac",
        "wav" | "wave" => "audio/wav",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

/// Formats virtually every modern browser plays natively.
pub fn browser_playable(p: &Path) -> bool {
    matches!(crate::util::ext_of(p).as_str(), "mp3" | "m4a" | "m4b" | "aac" | "flac" | "wav" | "mp4" | "m4v" | "mov" | "webm" | "ogg" | "opus")
}

fn serve_media(req: Request, path: &Path, is_video: bool, q: &HashMap<String, String>) {
    let start: f64 = q.get("start").and_then(|s| s.parse().ok()).unwrap_or(0.0);
    if q.get("transcode").map(|t| t == "1").unwrap_or(false) || !browser_playable(path) {
        serve_transcode(req, &path.to_string_lossy(), is_video, start, true);
        return;
    }
    let Ok(mut f) = File::open(path) else {
        let _ = req.respond(json_response(&json!({"error": "file not found"}), 404));
        return;
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let range = req
        .headers()
        .iter()
        .find(|h| h.field.equiv("Range"))
        .and_then(|h| h.value.as_str().strip_prefix("bytes=").map(String::from));
    let mime = mime_for(path);
    if let Some(r) = range {
        let (a, b) = r.split_once('-').unwrap_or((r.as_str(), ""));
        let (s, e) = if a.is_empty() {
            let n: u64 = b.parse().unwrap_or(0).min(len);
            (len - n, len.saturating_sub(1))
        } else {
            let s: u64 = a.parse().unwrap_or(0);
            let e: u64 = b.parse().unwrap_or(len.saturating_sub(1)).min(len.saturating_sub(1));
            (s, e)
        };
        if s >= len || s > e {
            let _ = req.respond(
                Response::empty(StatusCode(416)).with_header(header("Content-Range", &format!("bytes */{len}"))),
            );
            return;
        }
        let _ = f.seek(SeekFrom::Start(s));
        let n = e - s + 1;
        let resp = Response::new(
            StatusCode(206),
            vec![
                header("Content-Type", mime),
                header("Accept-Ranges", "bytes"),
                header("Content-Range", &format!("bytes {s}-{e}/{len}")),
            ],
            f.take(n),
            Some(n as usize),
            None,
        );
        let _ = req.respond(resp);
    } else {
        let resp = Response::new(
            StatusCode(200),
            vec![header("Content-Type", mime), header("Accept-Ranges", "bytes")],
            f,
            Some(len as usize),
            None,
        );
        let _ = req.respond(resp);
    }
}

/// Reads a child's stdout and kills the child when the client goes away.
struct ChildReader {
    child: Child,
    out: ChildStdout,
}

impl Read for ChildReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.out.read(buf)
    }
}

impl Drop for ChildReader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn video_encode_args() -> Vec<String> {
    [
        "-c:v", "libx264", "-preset", "veryfast", "-tune", "zerolatency", "-profile:v", "main",
        "-pix_fmt", "yuv420p", "-g", "48", "-sc_threshold", "0", "-b:v", "3500k", "-maxrate", "4500k",
        "-bufsize", "9000k", "-c:a", "aac", "-b:a", "160k", "-ac", "2",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

const VIDEO_FILTER: &str = "yadif=deint=interlaced,scale=-2:'min(720,ih)'";

/// Progressive transcode: fragmented MP4 for video, MP3 for audio.
fn serve_transcode(req: Request, input: &str, video: bool, start: f64, is_file: bool) {
    let Some(ff) = crate::util::ffmpeg() else {
        let _ = req.respond(json_response(&json!({"error": "ffmpeg is not installed"}), 501));
        return;
    };
    let mut cmd = crate::util::tool_command(ff);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    if is_file && start > 0.0 {
        cmd.args(["-ss", &format!("{start:.2}")]);
    }
    cmd.arg("-i").arg(input);
    let mime = if video {
        cmd.args(["-map", "0:v:0", "-map", "0:a:0?", "-vf", VIDEO_FILTER]).args(video_encode_args());
        cmd.args(["-movflags", "frag_keyframe+empty_moov+default_base_moof", "-f", "mp4", "pipe:1"]);
        "video/mp4"
    } else {
        cmd.args(["-vn", "-c:a", "libmp3lame", "-b:a", "192k", "-ac", "2", "-f", "mp3", "pipe:1"]);
        "audio/mpeg"
    };
    respond_child(req, cmd, None, mime);
}

fn respond_child(req: Request, mut cmd: std::process::Command, feed: Option<crossbeam_channel::Receiver<Arc<Vec<u8>>>>, mime: &str) {
    cmd.stdin(if feed.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = req.respond(json_response(&json!({"error": format!("ffmpeg failed: {e}")}), 500));
            return;
        }
    };
    if let (Some(rx), Some(stdin)) = (feed, child.stdin.take()) {
        crate::tv::feed_child(rx, stdin);
    }
    let out = child.stdout.take().expect("piped stdout");
    let reader = ChildReader { child, out };
    let resp = Response::new(
        StatusCode(200),
        vec![header("Content-Type", mime), header("Cache-Control", "no-store")],
        reader,
        None,
        None,
    );
    let _ = req.respond(resp);
}

/// Live TV → fragmented MP4 (shares the tuner with the desktop if it's on the same channel).
fn serve_live(req: Request, url: &str) {
    let Some(ff) = crate::util::ffmpeg() else {
        let _ = req.respond(json_response(&json!({"error": "ffmpeg is not installed"}), 501));
        return;
    };
    let feed = match crate::tv::subscribe(url) {
        Ok(f) => f,
        Err(e) => {
            let _ = req.respond(json_response(&json!({"error": e.to_string()}), 503));
            return;
        }
    };
    let mut cmd = crate::util::tool_command(ff);
    cmd.args(["-hide_banner", "-loglevel", "error"]).args(crate::tv::LIVE_INPUT_ARGS).args(["-i", "pipe:0", "-map", "0:v:0", "-map", "0:a:0?", "-vf", VIDEO_FILTER])
        .args(video_encode_args())
        .args(["-movflags", "frag_keyframe+empty_moov+default_base_moof", "-f", "mp4", "pipe:1"]);
    respond_child(req, cmd, Some(feed), "video/mp4");
}

// ---- HLS sessions (Safari / iOS) ---------------------------------------------------------------

struct HlsSession {
    dir: PathBuf,
    child: Child,
    last: Instant,
}

fn hls_sessions() -> &'static Mutex<HashMap<String, HlsSession>> {
    static H: OnceLock<Mutex<HashMap<String, HlsSession>>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(HashMap::new()))
}

fn hls_janitor() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(10));
        let mut m = hls_sessions().lock();
        let stale: Vec<String> = m.iter().filter(|(_, s)| s.last.elapsed() > Duration::from_secs(45)).map(|(k, _)| k.clone()).collect();
        for k in stale {
            if let Some(mut s) = m.remove(&k) {
                let _ = s.child.kill();
                let _ = s.child.wait();
                let _ = std::fs::remove_dir_all(&s.dir);
            }
        }
    });
}

fn hls_start(body: &Value, core: &Arc<Mutex<Core>>) -> Result<Value> {
    let ff = crate::util::ffmpeg().ok_or_else(|| anyhow!("ffmpeg is not installed"))?;
    let start = body["start"].as_f64().unwrap_or(0.0);
    let (input, video, live): (String, bool, bool) = if let Some(id) = body["track"].as_i64() {
        let t = Library::open_default()?.track(id).ok_or_else(|| anyhow!("no such track"))?;
        (t.path.clone(), t.is_video, false)
    } else if let Some(i) = body["queue"].as_u64() {
        let e = core.lock().playlist.get(i as usize).cloned().ok_or_else(|| anyhow!("no such queue entry"))?;
        let s = crate::dlna::target(&e.path).to_string_lossy().to_string();
        let live = !crate::dlna::is_remote(&e.path) && crate::tv::is_stream(&s);
        (s, e.is_video, live)
    } else if let Some(u) = body["tv"].as_str() {
        (u.to_string(), true, true)
    } else {
        return Err(anyhow!("give track, queue or tv"));
    };
    let sid = crate::util::random_token();
    let dir = std::env::temp_dir().join(format!("rustyamp-hls-{sid}"));
    std::fs::create_dir_all(&dir)?;
    let mut cmd = crate::util::tool_command(ff);
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    let mut feed = None;
    if live && video && input.starts_with("http://") {
        feed = Some(crate::tv::subscribe(&input)?);
        cmd.args(crate::tv::LIVE_INPUT_ARGS).args(["-i", "pipe:0"]);
    } else {
        cmd.arg("-nostdin");
        if start > 0.0 && !live {
            cmd.args(["-ss", &format!("{start:.2}")]);
        }
        cmd.arg("-i").arg(&input);
    }
    if video {
        cmd.args(["-map", "0:v:0", "-map", "0:a:0?", "-vf", VIDEO_FILTER]).args(video_encode_args());
    } else {
        cmd.args(["-vn", "-c:a", "aac", "-b:a", "192k", "-ac", "2"]);
    }
    cmd.args(["-f", "hls", "-hls_time", "2"]);
    if live {
        cmd.args(["-hls_list_size", "8", "-hls_flags", "delete_segments+omit_endlist"]);
    } else {
        cmd.args(["-hls_list_size", "0", "-hls_playlist_type", "event"]);
    }
    cmd.arg("-hls_segment_filename").arg(dir.join("seg%05d.ts")).arg(dir.join("index.m3u8"));
    cmd.stdin(if feed.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = cmd.spawn()?;
    if let (Some(rx), Some(stdin)) = (feed, child.stdin.take()) {
        crate::tv::feed_child(rx, stdin);
    }
    hls_sessions().lock().insert(sid.clone(), HlsSession { dir, child, last: Instant::now() });
    Ok(json!({"url": format!("/hls/{sid}/index.m3u8"), "live": live}))
}

fn serve_hls(req: Request, rest: &str) {
    let (sid, file) = rest.split_once('/').unwrap_or((rest, ""));
    let ok_name = !file.is_empty() && file.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
    let dir = {
        let mut m = hls_sessions().lock();
        match m.get_mut(sid) {
            Some(s) if ok_name => {
                s.last = Instant::now();
                Some(s.dir.clone())
            }
            _ => None,
        }
    };
    let Some(dir) = dir else {
        let _ = req.respond(Response::empty(StatusCode(404)));
        return;
    };
    let path = dir.join(file);
    // The playlist appears once the first segment is ready.
    let t0 = Instant::now();
    while !path.exists() && t0.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(100));
    }
    match std::fs::read(&path) {
        Ok(data) => {
            let mime = if file.ends_with(".m3u8") { "application/vnd.apple.mpegurl" } else { "video/mp2t" };
            let _ = req.respond(
                Response::from_data(data)
                    .with_header(header("Content-Type", mime))
                    .with_header(header("Cache-Control", "no-store")),
            );
        }
        Err(_) => {
            let _ = req.respond(Response::empty(StatusCode(404)));
        }
    }
}
