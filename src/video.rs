//! Video support grafted onto the audio player: ffmpeg decodes RGBA frames which are
//! presented in sync with the audio clock (the audio engine is the master clock).

use crate::audio::Shared;
use crate::probe::ProbeInfo;
use parking_lot::Mutex;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub struct VideoPlayer {
    pub width: usize,
    pub height: usize,
    pub frame: Arc<Mutex<Option<Arc<Vec<u8>>>>>,
    pub frame_seq: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

const MAX_W: u32 = 1280;

impl VideoPlayer {
    pub fn start(path: &Path, probe: &ProbeInfo, start: f64, clock: Arc<Shared>) -> Option<Self> {
        if !probe.has_video {
            return None;
        }
        let ff = crate::util::ffmpeg()?;
        let mut w = probe.width.min(MAX_W);
        let mut h = (probe.height as f64 * w as f64 / probe.width.max(1) as f64).round() as u32;
        w = (w / 2 * 2).max(2);
        h = (h / 2 * 2).max(2);
        let fps = if probe.fps > 0.0 { probe.fps } else { 25.0 };

        let mut cmd = crate::util::tool_command(ff);
        cmd.args(["-hide_banner", "-loglevel", "info", "-nostdin", "-copyts"]);
        if start > 0.0 {
            cmd.args(["-ss", &format!("{start:.3}")]);
        }
        cmd.arg("-i")
            .arg(path)
            .args(["-an", "-sn", "-vf"])
            .arg(format!("scale={w}:{h}:flags=bilinear,showinfo"))
            .args(["-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = cmd.spawn().ok()?;
        Self::run(child, None, w, h, fps, start, clock, false)
    }

    /// Live MPEG-TS (e.g. HDHomeRun) shared via the tuner tee. Output is letterboxed to 1280x720.
    pub fn start_live(url: &str, clock: Arc<Shared>) -> Option<Self> {
        let ff = crate::util::ffmpeg()?;
        let (w, h, fps) = (1280u32, 720u32, 30000.0 / 1001.0);
        let mut child = crate::util::tool_command(ff)
            .args(["-hide_banner", "-loglevel", "info", "-copyts"])
            // frame threading holds several frames back before the first comes out
            .args(["-thread_type", "slice"])
            .args(crate::tv::LIVE_INPUT_ARGS)
            .args(["-i", "pipe:0", "-map", "0:v:0", "-vf"])
            .arg(format!(
                "yadif=deint=interlaced,scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bilinear,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,showinfo"
            ))
            .args(["-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        // Connect to the tuner in the background so the UI never waits on the network.
        if let Some(stdin) = child.stdin.take() {
            crate::tv::feed_child_url(url.to_string(), stdin);
        }
        Self::run(child, None, w, h, fps, 0.0, clock, true)
    }

    fn run(
        mut child: Child,
        feed: Option<crossbeam_channel::Receiver<Arc<Vec<u8>>>>,
        w: u32,
        h: u32,
        fps: f64,
        start: f64,
        clock: Arc<Shared>,
        live: bool,
    ) -> Option<Self> {
        if let (Some(rx), Some(stdin)) = (feed, child.stdin.take()) {
            crate::tv::feed_child(rx, stdin);
        }
        let mut stdout = child.stdout.take()?;
        let (pts_tx, pts_rx) = crossbeam_channel::unbounded::<f64>();
        if let Some(err) = child.stderr.take() {
            crate::audio::source::scan_pts(err, "showinfo", move |t| {
                let _ = pts_tx.send(t);
            });
        }

        let frame = Arc::new(Mutex::new(None));
        let frame_seq = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(Some(child)));

        {
            let frame = frame.clone();
            let frame_seq = frame_seq.clone();
            let stop = stop.clone();
            let frame_bytes = (w * h * 4) as usize;
            std::thread::Builder::new()
                .name("video".into())
                .spawn(move || {
                    let _ = start;
                    let mut idx: u64 = 0;
                    let mut origin: Option<f64> = None;
                    let mut shown = 0u64;
                    loop {
                        let mut buf = vec![0u8; frame_bytes];
                        if stdout.read_exact(&mut buf).is_err() || stop.load(Ordering::Relaxed) {
                            return;
                        }
                        let vpts = pts_rx.recv_timeout(Duration::from_millis(500)).ok();
                        if idx == 0 {
                            crate::tv::trace("first video frame decoded");
                        }
                        // Time of this frame measured on the "audio heard since start" scale.
                        let target = match vpts {
                            Some(v) => {
                                if origin.is_none() {
                                    // Wait (briefly) for the audio decoder to report its first timestamp.
                                    let t0 = std::time::Instant::now();
                                    while crate::audio::source::audio_origin().is_none() && t0.elapsed() < Duration::from_secs(3) {
                                        if stop.load(Ordering::Relaxed) {
                                            return;
                                        }
                                        std::thread::sleep(Duration::from_millis(5));
                                    }
                                    origin = Some(crate::audio::source::audio_origin().unwrap_or(v));
                                }
                                // Follow the audio origin if the audio decoder restarted.
                                if let Some(a) = crate::audio::source::audio_origin() {
                                    origin = Some(a);
                                }
                                v - origin.unwrap_or(v)
                            }
                            None => idx as f64 / fps,
                        };
                        idx += 1;
                        // Live: broadcasters send video well ahead of its audio (up to ~2 s on
                        // cable HD). Show the first picture the moment it's decoded and keep the
                        // sound playing without a gap; motion starts once the audio reaches it.
                        let mut clk = clock.elapsed();
                        let first_live = live && shown == 0;
                        // Wait for the audio that's actually audible to reach this frame.
                        while !first_live && target > clk + 0.005 {
                            if stop.load(Ordering::Relaxed) {
                                return;
                            }
                            let wait = (target - clk).clamp(0.001, 0.02);
                            std::thread::sleep(Duration::from_secs_f64(wait));
                            clk = clock.elapsed();
                        }
                        // Drop frames that are already late to catch up (always show the first).
                        if shown > 0 && target < clk - 0.12 {
                            continue;
                        }
                        shown += 1;
                        if shown == 1 {
                            crate::tv::trace("first video frame shown");
                        }
                        if std::env::var_os("RUSTYAMP_AV_DEBUG").is_some() && (shown <= 3 || shown % 50 == 0) {
                            eprintln!("av: frame {shown} target {target:.3}s heard {:.3}s diff {:+.3}s", clock.elapsed(), clock.elapsed() - target);
                        }
                        *frame.lock() = Some(Arc::new(buf));
                        frame_seq.fetch_add(1, Ordering::Release);
                    }
                })
                .ok()?;
        }

        Some(VideoPlayer { width: w as usize, height: h as usize, frame, frame_seq, stop, child })
    }

    pub fn latest(&self) -> Option<Arc<Vec<u8>>> {
        self.frame.lock().clone()
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.child.lock().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
