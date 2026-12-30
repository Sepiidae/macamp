//! Decoded audio sources. Every source yields interleaved stereo f32 at the engine's rate.
//!
//! * `SymphoniaSource` – pure-Rust decoding (MP3, AAC/M4A, FLAC, WAV, OGG/Vorbis, ALAC, AIFF, ...)
//! * `FfmpegSource`    – anything else ffmpeg understands (WMA, Opus, APE, video soundtracks, ...)
//! * `SilenceSource`   – clock for videos without an audio track

use super::dsp::Resampler;
use anyhow::{anyhow, Result};
use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Stdio};
use std::sync::Arc;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

#[derive(Clone, Debug, Default, Serialize)]
pub struct TrackInfo {
    pub duration: Option<f64>,
    pub sample_rate: u32,
    pub channels: u32,
    pub bitrate_kbps: u32,
    pub codec: String,
    pub decoder: String,
    pub is_video: bool,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

/// Presentation time (on ffmpeg's `-copyts` timeline) of the first audio sample produced by
/// the current timed ffmpeg source. Video frames are scheduled relative to this.
static AUDIO_ORIGIN: parking_lot::Mutex<Option<f64>> = parking_lot::Mutex::new(None);

pub fn audio_origin() -> Option<f64> {
    *AUDIO_ORIGIN.lock()
}

/// Read ffmpeg's stderr, calling `f` with every `pts_time:` value on lines containing `tag`.
pub fn scan_pts(stderr: std::process::ChildStderr, tag: &'static str, mut f: impl FnMut(f64) + Send + 'static) {
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::BufReader::new(stderr).lines().map_while(|l| l.ok()) {
            if !line.contains(tag) {
                continue;
            }
            if let Some(i) = line.find("pts_time:") {
                let rest = &line[i + 9..];
                let num: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
                if let Ok(v) = num.parse::<f64>() {
                    f(v);
                }
            }
        }
    });
}

pub trait Source: Send {
    /// Next chunk of interleaved stereo samples at the output rate; `None` at end of stream.
    fn next_chunk(&mut self) -> Option<Vec<f32>>;
    /// Seek to an absolute time in seconds.
    fn seek(&mut self, secs: f64) -> bool;
}

pub fn open_source(path: &Path, out_rate: u32, video: bool) -> Result<(Box<dyn Source>, TrackInfo)> {
    let ps = path.to_string_lossy().to_string();
    if crate::tv::is_stream(&ps) {
        crate::util::ffmpeg().ok_or_else(|| anyhow!("streams need ffmpeg installed"))?;
        let input = if video { Input::Live(ps.clone()) } else { Input::Url(ps.clone()) };
        let src = FfmpegSource::with_input(input, out_rate, 0.0, video)?;
        let info = TrackInfo {
            duration: None,
            sample_rate: out_rate,
            channels: 2,
            codec: if video { "live tv".into() } else { "stream".into() },
            decoder: "ffmpeg".into(),
            is_video: video,
            ..Default::default()
        };
        return Ok((Box::new(src), info));
    }
    // Items from network media servers: on-demand HTTP files, decoded (and seeked) by ffmpeg.
    let remote = crate::dlna::is_remote(path);
    if !remote && !path.exists() {
        return Err(anyhow!("file not found: {}", path.display()));
    }
    if remote || crate::util::is_video_path(path) {
        let target = crate::dlna::target(path);
        let path = target.as_path();
        let probe = crate::probe::ffprobe(path).ok_or_else(|| {
            if remote {
                anyhow!("can't open {} (is ffmpeg installed and the server reachable?)", path.display())
            } else {
                anyhow!("video playback needs ffmpeg/ffprobe on PATH")
            }
        })?;
        let mut info = TrackInfo {
            duration: probe.duration,
            sample_rate: probe.sample_rate.unwrap_or(out_rate),
            channels: probe.channels.unwrap_or(2),
            bitrate_kbps: probe.bitrate.map(|b| (b / 1000) as u32).unwrap_or(0),
            codec: format!(
                "{}{}",
                probe.video_codec.clone().unwrap_or_default(),
                probe.audio_codec.as_ref().map(|a| format!("/{a}")).unwrap_or_default()
            ),
            decoder: "ffmpeg".into(),
            is_video: probe.has_video,
            width: probe.width,
            height: probe.height,
            fps: probe.fps,
        };
        if probe.has_audio {
            let src = FfmpegSource::with_input(Input::File(path.to_path_buf()), out_rate, 0.0, true)?;
            return Ok((Box::new(src), info));
        }
        info.channels = 0;
        return Ok((
            Box::new(SilenceSource::new(probe.duration.unwrap_or(0.0), out_rate)),
            info,
        ));
    }

    match SymphoniaSource::open(path, out_rate) {
        Ok((s, info)) => Ok((Box::new(s), info)),
        Err(e) => {
            if crate::util::ffmpeg().is_none() {
                return Err(e);
            }
            let probe = crate::probe::ffprobe(path).unwrap_or_default();
            if !probe.has_audio && probe.duration.is_none() {
                return Err(e);
            }
            let info = TrackInfo {
                duration: probe.duration,
                sample_rate: probe.sample_rate.unwrap_or(out_rate),
                channels: probe.channels.unwrap_or(2),
                bitrate_kbps: probe.bitrate.map(|b| (b / 1000) as u32).unwrap_or(0),
                codec: probe.audio_codec.unwrap_or_default(),
                decoder: "ffmpeg".into(),
                ..Default::default()
            };
            Ok((Box::new(FfmpegSource::new(path, out_rate, 0.0)?), info))
        }
    }
}

// ---------------------------------------------------------------------------------------------

pub struct SymphoniaSource {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    channels: usize,
    resampler: Resampler,
    sample_buf: Option<SampleBuffer<f32>>,
    sample_buf_frames: u64,
    stereo: Vec<f32>,
}

impl SymphoniaSource {
    pub fn open(path: &Path, out_rate: u32) -> Result<(Self, TrackInfo)> {
        let file = std::fs::File::open(path)?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        let ext = crate::util::ext_of(path);
        if !ext.is_empty() {
            hint.with_extension(&ext);
        }
        let probed = symphonia::default::get_probe().format(
            &hint,
            mss,
            &FormatOptions { enable_gapless: true, ..Default::default() },
            &MetadataOptions::default(),
        )?;
        let format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| anyhow!("no audio track"))?;
        let params = track.codec_params.clone();
        let decoder = symphonia::default::get_codecs().make(&params, &DecoderOptions::default())?;
        let track_id = track.id;
        let sr = params.sample_rate.unwrap_or(44100);
        let ch = params.channels.map(|c| c.count()).unwrap_or(2).max(1);
        let duration = match (params.time_base, params.n_frames) {
            (Some(tb), Some(n)) => {
                let t = tb.calc_time(n);
                Some(t.seconds as f64 + t.frac)
            }
            _ => None,
        };
        let codec = symphonia::default::get_codecs()
            .get_codec(params.codec)
            .map(|d| d.short_name.to_string())
            .unwrap_or_else(|| ext.clone());
        let bitrate_kbps = match duration {
            Some(d) if d > 0.5 => ((size as f64 * 8.0) / d / 1000.0).round() as u32,
            _ => 0,
        };
        let info = TrackInfo {
            duration,
            sample_rate: sr,
            channels: ch as u32,
            bitrate_kbps,
            codec,
            decoder: "symphonia".into(),
            ..Default::default()
        };
        Ok((
            SymphoniaSource {
                format,
                decoder,
                track_id,
                channels: ch,
                resampler: Resampler::new(sr, out_rate),
                sample_buf: None,
                sample_buf_frames: 0,
                stereo: Vec::new(),
            },
            info,
        ))
    }
}

impl Source for SymphoniaSource {
    fn next_chunk(&mut self) -> Option<Vec<f32>> {
        let mut errors = 0;
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(_) => return None, // EOF or unrecoverable
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    let spec = *decoded.spec();
                    let frames = decoded.capacity() as u64;
                    if self.sample_buf.is_none() || self.sample_buf_frames < frames {
                        self.sample_buf = Some(SampleBuffer::new(frames, spec));
                        self.sample_buf_frames = frames;
                    }
                    let buf = self.sample_buf.as_mut().unwrap();
                    buf.copy_interleaved_ref(decoded);
                    let s = buf.samples();
                    let ch = spec.channels.count().max(1);
                    self.channels = ch;
                    self.stereo.clear();
                    self.stereo.reserve(s.len() / ch * 2);
                    for f in s.chunks_exact(ch) {
                        let (l, r) = match ch {
                            1 => (f[0], f[0]),
                            2 => (f[0], f[1]),
                            _ => {
                                // Simple downmix: FL/FR + centre (+ surrounds when present)
                                let c = f[2] * 0.707;
                                let (sl, sr) = if ch >= 6 { (f[4] * 0.5, f[5] * 0.5) } else { (0.0, 0.0) };
                                ((f[0] + c + sl) * 0.6, (f[1] + c + sr) * 0.6)
                            }
                        };
                        self.stereo.push(l);
                        self.stereo.push(r);
                    }
                    let mut out = Vec::with_capacity(self.stereo.len() + 8);
                    self.resampler.process(&self.stereo, &mut out);
                    return Some(out);
                }
                Err(SymError::DecodeError(_)) | Err(SymError::IoError(_)) => {
                    errors += 1;
                    if errors > 64 {
                        return None;
                    }
                    continue;
                }
                Err(_) => return None,
            }
        }
    }

    fn seek(&mut self, secs: f64) -> bool {
        let secs = secs.max(0.0);
        let ok = self
            .format
            .seek(
                SeekMode::Coarse,
                SeekTo::Time { time: Time::new(secs.trunc() as u64, secs.fract()), track_id: Some(self.track_id) },
            )
            .is_ok();
        self.decoder.reset();
        self.resampler.reset();
        ok
    }
}

// ---------------------------------------------------------------------------------------------

enum Input {
    File(PathBuf),
    Url(String),
    /// Live MPEG-TS shared through the tuner tee.
    Live(String),
}

pub struct FfmpegSource {
    input: Input,
    /// Report sample timestamps (needed when a video stream is synced to this audio).
    timed: bool,
    rate: u32,
    child: Option<Child>,
    stdout: Option<ChildStdout>,
    leftover: Vec<u8>,
}

impl FfmpegSource {
    pub fn new(path: &Path, rate: u32, start: f64) -> Result<Self> {
        Self::with_input(Input::File(path.to_path_buf()), rate, start, false)
    }

    fn with_input(input: Input, rate: u32, start: f64, timed: bool) -> Result<Self> {
        let mut s = FfmpegSource { input, timed, rate, child: None, stdout: None, leftover: Vec::new() };
        s.spawn(start)?;
        Ok(s)
    }

    fn spawn(&mut self, start: f64) -> Result<()> {
        self.kill();
        let ff = crate::util::ffmpeg().ok_or_else(|| anyhow!("ffmpeg not found"))?;
        let mut cmd = crate::util::tool_command(ff);
        cmd.args(["-hide_banner", "-loglevel", if self.timed { "info" } else { "error" }]);
        if self.timed {
            cmd.arg("-copyts");
            *AUDIO_ORIGIN.lock() = None;
        }
        let mut feed = None;
        let mut es_feed = None;
        let es_pts: Arc<parking_lot::Mutex<Option<f64>>> = Arc::new(parking_lot::Mutex::new(None));
        match &self.input {
            Input::File(p) => {
                cmd.arg("-nostdin");
                if start > 0.0 {
                    cmd.args(["-ss", &format!("{start:.3}")]);
                }
                cmd.arg("-i").arg(p);
            }
            Input::Url(u) => {
                // give up on a server that stops sending (15 s) instead of waiting forever
                cmd.args(["-nostdin", "-rw_timeout", "15000000", "-reconnect", "1", "-reconnect_streamed", "1", "-i"]).arg(u);
            }
            Input::Live(u) => {
                let rx = crate::tv::subscribe(u)?;
                // The tee's first chunk starts with the stream tables (PAT + PMT).
                let first = rx.recv_timeout(std::time::Duration::from_secs(10)).map_err(|_| anyhow!("no data from the tuner"))?;
                match crate::tv::first_audio_stream(&first) {
                    // Feed the bare audio stream: decoding starts as its first frames arrive.
                    Some((pid, fmt)) => {
                        // (no probing: frames arrive in real time, so every byte waited for costs ~1 ms)
                        cmd.args(["-probesize", "32", "-analyzeduration", "1", "-fflags", "+nobuffer", "-f", fmt, "-i", "pipe:0"]);
                        es_feed = Some((first, rx, pid));
                    }
                    None => {
                        cmd.args(crate::tv::LIVE_INPUT_ARGS).args(["-i", "pipe:0", "-map", "0:a:0"]);
                        feed = Some((first, rx));
                    }
                }
            }
        }
        cmd.args(["-vn", "-sn"]);
        if self.timed {
            cmd.args(["-af", "ashowinfo"]);
        }
        if matches!(self.input, Input::Live(_)) {
            cmd.args(["-flush_packets", "1"]); // hand each decoded frame over at once
        }
        cmd.args(["-f", "f32le", "-acodec", "pcm_f32le", "-ac", "2", "-ar"])
            .arg(self.rate.to_string())
            .arg("-")
            .stdin(if feed.is_some() || es_feed.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(if self.timed { Stdio::piped() } else { Stdio::null() });
        let mut child = cmd.spawn()?;
        if let Some(err) = child.stderr.take() {
            let mut first = true;
            let es = es_feed.is_some();
            let es_pts = es_pts.clone();
            scan_pts(err, "ashowinfo", move |t| {
                if first {
                    first = false;
                    crate::tv::trace("audio decoder started");
                    // A bare elementary stream starts at 0: put it back on the broadcast clock.
                    let origin = if es { es_pts.lock().map(|p| p + t).unwrap_or(t) } else { t };
                    *AUDIO_ORIGIN.lock() = Some(origin);
                }
            });
        }
        if let Some(stdin) = child.stdin.take() {
            if let Some((first, rx, pid)) = es_feed {
                crate::tv::feed_child_es(first, rx, pid, es_pts, stdin);
            } else if let Some((first, rx)) = feed {
                crate::tv::feed_child_after(first, rx, stdin);
            }
        }
        self.stdout = child.stdout.take();
        self.child = Some(child);
        self.leftover.clear();
        Ok(())
    }

    fn kill(&mut self) {
        self.stdout = None;
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for FfmpegSource {
    fn drop(&mut self) {
        self.kill();
    }
}

impl Source for FfmpegSource {
    fn next_chunk(&mut self) -> Option<Vec<f32>> {
        let stdout = self.stdout.as_mut()?;
        let mut buf = vec![0u8; 32768];
        let n = match stdout.read(&mut buf) {
            Ok(0) | Err(_) => return None,
            Ok(n) => n,
        };
        self.leftover.extend_from_slice(&buf[..n]);
        // Keep whole stereo frames (8 bytes).
        let usable = self.leftover.len() / 8 * 8;
        let out: Vec<f32> = self.leftover[..usable]
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        self.leftover.drain(..usable);
        Some(out)
    }

    fn seek(&mut self, secs: f64) -> bool {
        if !matches!(self.input, Input::File(_)) {
            return false; // live streams can't seek
        }
        self.spawn(secs.max(0.0)).is_ok()
    }
}

// ---------------------------------------------------------------------------------------------

pub struct SilenceSource {
    total_frames: u64,
    pos: u64,
    rate: u32,
}

impl SilenceSource {
    pub fn new(duration: f64, rate: u32) -> Self {
        SilenceSource { total_frames: (duration * rate as f64) as u64, pos: 0, rate }
    }
}

impl Source for SilenceSource {
    fn next_chunk(&mut self) -> Option<Vec<f32>> {
        if self.pos >= self.total_frames {
            return None;
        }
        let n = 2048.min(self.total_frames - self.pos);
        self.pos += n;
        Some(vec![0.0; n as usize * 2])
    }
    fn seek(&mut self, secs: f64) -> bool {
        self.pos = ((secs.max(0.0)) * self.rate as f64) as u64;
        true
    }
}
