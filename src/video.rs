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
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        if start > 0.0 {
            cmd.args(["-ss", &format!("{start:.3}")]);
        }
        cmd.arg("-i")
            .arg(path)
            .args(["-an", "-sn", "-vf"])
            .arg(format!("scale={w}:{h}:flags=bilinear,fps={fps:.4}"))
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let child = cmd.spawn().ok()?;
        Self::run(child, None, w, h, fps, start, clock)
    }

    /// Live MPEG-TS (e.g. HDHomeRun) shared via the tuner tee. Output is letterboxed to 1280x720.
    pub fn start_live(url: &str, clock: Arc<Shared>) -> Option<Self> {
        let ff = crate::util::ffmpeg()?;
        let (w, h, fps) = (1280u32, 720u32, 30000.0 / 1001.0);
        let feed = crate::tv::subscribe(url).ok()?;
        let child = crate::util::tool_command(ff)
            .args(["-hide_banner", "-loglevel", "error", "-f", "mpegts", "-i", "pipe:0", "-an", "-sn", "-vf"])
            .arg(format!(
                "yadif=deint=interlaced,scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bilinear,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,fps=30000/1001"
            ))
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        Self::run(child, Some(feed), w, h, fps, 0.0, clock)
    }

    fn run(
        mut child: Child,
        feed: Option<crossbeam_channel::Receiver<Arc<Vec<u8>>>>,
        w: u32,
        h: u32,
        fps: f64,
        start: f64,
        clock: Arc<Shared>,
    ) -> Option<Self> {
        if let (Some(rx), Some(stdin)) = (feed, child.stdin.take()) {
            crate::tv::feed_child(rx, stdin);
        }
        let mut stdout = child.stdout.take()?;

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
                    let mut idx: u64 = 0;
                    loop {
                        let mut buf = vec![0u8; frame_bytes];
                        if stdout.read_exact(&mut buf).is_err() || stop.load(Ordering::Relaxed) {
                            return;
                        }
                        let pts = start + idx as f64 / fps;
                        idx += 1;
                        // Wait for the audio clock to reach this frame.
                        let mut clk = clock.position();
                        while pts > clk + 0.005 {
                            if stop.load(Ordering::Relaxed) {
                                return;
                            }
                            let wait = (pts - clk).clamp(0.001, 0.02);
                            std::thread::sleep(Duration::from_secs_f64(wait));
                            clk = clock.position();
                        }
                        // Drop frames that are hopelessly late (keep the first one).
                        if idx > 1 && pts < clk - 0.2 {
                            continue;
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
