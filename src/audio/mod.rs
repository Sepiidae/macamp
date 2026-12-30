//! Audio engine: a persistent cpal output stream fed by a decoder thread.

pub mod dsp;
pub mod source;

use crossbeam_channel::{unbounded, Receiver, Sender};
use dsp::{EqSettings, Equalizer};
use parking_lot::Mutex;
use source::{open_source, Source, TrackInfo};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};

pub const VIZ_LEN: usize = 4096;

/// Ring of the most recent output samples, read by the visualizers.
pub struct VizRing {
    l: Vec<f32>,
    r: Vec<f32>,
    pos: usize,
}

impl VizRing {
    fn new() -> Self {
        VizRing { l: vec![0.0; VIZ_LEN], r: vec![0.0; VIZ_LEN], pos: 0 }
    }
    #[inline]
    fn push(&mut self, l: f32, r: f32) {
        self.l[self.pos] = l;
        self.r[self.pos] = r;
        self.pos = (self.pos + 1) % VIZ_LEN;
    }
    /// The last `n` samples in chronological order.
    pub fn snapshot(&self, n: usize, l: &mut Vec<f32>, r: &mut Vec<f32>) {
        let n = n.min(VIZ_LEN);
        l.clear();
        r.clear();
        let start = (self.pos + VIZ_LEN - n) % VIZ_LEN;
        for i in 0..n {
            let k = (start + i) % VIZ_LEN;
            l.push(self.l[k]);
            r.push(self.r[k]);
        }
    }
}

/// State shared between the engine, the decoder thread and the audio callback.
pub struct Shared {
    pub rate: AtomicU32,
    pub buffer: Mutex<VecDeque<f32>>,
    volume: AtomicU32,
    balance: AtomicU32,
    pub paused: AtomicBool,
    played_frames: AtomicU64,
    /// Output latency (seconds, f32 bits): time from the callback until samples are audible.
    latency: AtomicU32,
    base_secs: Mutex<f64>,
    eq: Mutex<EqSettings>,
    eq_gen: AtomicU64,
    pub viz: Mutex<VizRing>,
    source_done: AtomicBool,
    loaded_gen: AtomicU64,
    pub info: Mutex<TrackInfo>,
    pub error: Mutex<Option<String>>,
    pub device_name: Mutex<String>,
    /// When the output callback last ran (ms on `now_ms`'s clock): a stalled stream stops calling.
    last_callback_ms: AtomicU64,
    /// The output stream reported an error (device gone, disconnected).
    stream_failed: AtomicBool,
    /// The output was reopened at a different sample rate: the current item must be decoded again.
    pub rate_changed: AtomicBool,
}

/// Milliseconds since the process started (monotonic).
fn now_ms() -> u64 {
    static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    T0.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

impl Shared {
    pub fn sample_rate(&self) -> u32 {
        self.rate.load(Ordering::Relaxed)
    }
    /// Current playback position in seconds.
    pub fn position(&self) -> f64 {
        *self.base_secs.lock() + self.elapsed()
    }
    /// Seconds of audio actually heard since the last load/seek (output latency removed).
    pub fn elapsed(&self) -> f64 {
        let rate = self.sample_rate().max(1) as f64;
        let lat = f32::from_bits(self.latency.load(Ordering::Relaxed)) as f64;
        (self.played_frames.load(Ordering::Relaxed) as f64 / rate - lat).max(0.0)
    }
    fn reset_position(&self, secs: f64) {
        self.buffer.lock().clear();
        *self.base_secs.lock() = secs;
        self.played_frames.store(0, Ordering::Relaxed);
    }
}

enum DecCmd {
    Load { path: PathBuf, start: f64, gen: u64, video: bool },
    Seek(f64),
    Stop,
}

pub struct Engine {
    pub shared: Arc<Shared>,
    cmd: Sender<DecCmd>,
    requested_gen: u64,
}

impl Engine {
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            rate: AtomicU32::new(44100),
            buffer: Mutex::new(VecDeque::with_capacity(48000)),
            volume: AtomicU32::new(0.8f32.to_bits()),
            balance: AtomicU32::new(0f32.to_bits()),
            paused: AtomicBool::new(true),
            played_frames: AtomicU64::new(0),
            latency: AtomicU32::new(0f32.to_bits()),
            base_secs: Mutex::new(0.0),
            eq: Mutex::new(EqSettings::default()),
            eq_gen: AtomicU64::new(1),
            viz: Mutex::new(VizRing::new()),
            source_done: AtomicBool::new(true),
            loaded_gen: AtomicU64::new(0),
            info: Mutex::new(TrackInfo::default()),
            error: Mutex::new(None),
            device_name: Mutex::new(String::new()),
            last_callback_ms: AtomicU64::new(0),
            stream_failed: AtomicBool::new(false),
            rate_changed: AtomicBool::new(false),
        });

        // The cpal stream is not Send on every platform, so it lives on its own thread, which
        // also reopens it when it fails: the device went away, a phone call took the audio, the
        // system closed the stream, or (desktop) the default output device changed.
        let (ready_tx, ready_rx) = crossbeam_channel::bounded::<()>(1);
        {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("audio-out".into())
                .spawn(move || output_thread(shared, ready_tx))
                .expect("spawn audio thread");
        }
        let _ = ready_rx.recv_timeout(Duration::from_secs(5));

        let (tx, rx) = unbounded();
        {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("decoder".into())
                .spawn(move || decoder_thread(shared, rx))
                .expect("spawn decoder thread");
        }
        Engine { shared, cmd: tx, requested_gen: 0 }
    }

    pub fn load(&mut self, path: PathBuf, start: f64, video: bool) {
        self.requested_gen += 1;
        self.shared.source_done.store(false, Ordering::SeqCst);
        *self.shared.error.lock() = None;
        let _ = self.cmd.send(DecCmd::Load { path, start, gen: self.requested_gen, video });
        self.shared.paused.store(false, Ordering::SeqCst);
    }

    pub fn seek(&self, secs: f64) {
        let _ = self.cmd.send(DecCmd::Seek(secs.max(0.0)));
    }

    pub fn stop(&mut self) {
        self.requested_gen += 1;
        self.shared.paused.store(true, Ordering::SeqCst);
        let _ = self.cmd.send(DecCmd::Stop);
    }

    pub fn set_paused(&self, p: bool) {
        self.shared.paused.store(p, Ordering::SeqCst);
    }

    pub fn position(&self) -> f64 {
        self.shared.position()
    }

    pub fn info(&self) -> TrackInfo {
        self.shared.info.lock().clone()
    }

    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().clone()
    }

    /// Report a problem to the user (shown until the next track loads).
    pub fn set_error(&self, e: String) {
        *self.shared.error.lock() = Some(e);
    }

    /// True once the requested track has been fully decoded and played out.
    pub fn finished(&self) -> bool {
        self.shared.loaded_gen.load(Ordering::SeqCst) == self.requested_gen
            && self.shared.source_done.load(Ordering::SeqCst)
            && self.shared.buffer.lock().len() < 2
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.shared.volume.load(Ordering::Relaxed))
    }
    pub fn set_volume(&self, v: f32) {
        self.shared.volume.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
    pub fn balance(&self) -> f32 {
        f32::from_bits(self.shared.balance.load(Ordering::Relaxed))
    }
    pub fn set_balance(&self, b: f32) {
        self.shared.balance.store(b.clamp(-1.0, 1.0).to_bits(), Ordering::Relaxed);
    }
    pub fn eq(&self) -> EqSettings {
        *self.shared.eq.lock()
    }
    pub fn set_eq(&self, s: EqSettings) {
        *self.shared.eq.lock() = s;
        self.shared.eq_gen.fetch_add(1, Ordering::SeqCst);
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

fn decoder_thread(shared: Arc<Shared>, rx: Receiver<DecCmd>) {
    let mut src: Option<Box<dyn Source>> = None;
    loop {
        let cmd = if src.is_none() {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        } else {
            match rx.try_recv() {
                Ok(c) => Some(c),
                Err(crossbeam_channel::TryRecvError::Empty) => None,
                Err(crossbeam_channel::TryRecvError::Disconnected) => return,
            }
        };

        if let Some(cmd) = cmd {
            match cmd {
                DecCmd::Load { path, start, gen, video } => {
                    src = None;
                    shared.reset_position(start);
                    let rate = shared.sample_rate();
                    match open_source(&path, rate, video) {
                        Ok((mut s, info)) => {
                            if start > 0.0 {
                                s.seek(start);
                            }
                            *shared.info.lock() = info;
                            *shared.error.lock() = None;
                            shared.source_done.store(false, Ordering::SeqCst);
                            src = Some(s);
                        }
                        Err(e) => {
                            *shared.info.lock() = TrackInfo::default();
                            *shared.error.lock() = Some(format!("{}: {e}", path.display()));
                            shared.source_done.store(true, Ordering::SeqCst);
                        }
                    }
                    shared.loaded_gen.store(gen, Ordering::SeqCst);
                }
                DecCmd::Seek(t) => {
                    if let Some(s) = src.as_mut() {
                        s.seek(t);
                        shared.reset_position(t);
                        shared.source_done.store(false, Ordering::SeqCst);
                    }
                }
                DecCmd::Stop => {
                    src = None;
                    shared.reset_position(0.0);
                    shared.source_done.store(true, Ordering::SeqCst);
                }
            }
            continue;
        }

        if let Some(s) = src.as_mut() {
            let target = shared.sample_rate() as usize / 2; // ~0.25 s of stereo samples
            let buffered = shared.buffer.lock().len();
            if buffered < target {
                match s.next_chunk() {
                    Some(chunk) => shared.buffer.lock().extend(chunk),
                    None => {
                        shared.source_done.store(true, Ordering::SeqCst);
                        src = None;
                    }
                }
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

fn output_thread(shared: Arc<Shared>, ready: crossbeam_channel::Sender<()>) {
    let open = |shared: &Arc<Shared>| match build_stream(shared.clone()) {
        Ok(s) => {
            *shared.error.lock() = None;
            Some(s)
        }
        Err(e) => {
            eprintln!("rustyamp: audio output unavailable: {e}");
            *shared.error.lock() = Some(format!("audio output unavailable: {e}"));
            None
        }
    };
    let mut stream = open(&shared);
    let _ = ready.send(());
    let mut last_try = now_ms();
    let mut last_device_check = now_ms();
    // Debug builds: RUSTYAMP_AUDIO_FAULT_SECS=N pretends the stream failed after N seconds.
    let mut fault_at = cfg!(debug_assertions)
        .then(|| std::env::var("RUSTYAMP_AUDIO_FAULT_SECS").ok()?.parse::<u64>().ok())
        .flatten()
        .map(|s| now_ms() + s * 1000);
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let now = now_ms();
        if fault_at.is_some_and(|t| now >= t) {
            fault_at = None;
            shared.stream_failed.store(true, Ordering::Relaxed);
        }
        let failed = shared.stream_failed.load(Ordering::Relaxed);
        // A healthy stream calls back every few ms, even while paused (it plays silence).
        let stalled = stream.is_some() && now.saturating_sub(shared.last_callback_ms.load(Ordering::Relaxed)) > 2000;
        let mut device_changed = false;
        if !cfg!(target_os = "android") && stream.is_some() && now - last_device_check > 2000 {
            last_device_check = now;
            let name = cpal::default_host().default_output_device().and_then(|d| d.name().ok());
            device_changed = name.is_some_and(|n| n != *shared.device_name.lock());
        }
        if !(failed || stalled || device_changed || stream.is_none()) || now - last_try < 2000 {
            continue;
        }
        last_try = now;
        let why = if device_changed { "output device changed" } else if failed { "stream error" } else if stalled { "stream stalled" } else { "retrying" };
        eprintln!("rustyamp: reopening audio output ({why})");
        let old_rate = shared.sample_rate();
        drop(stream.take());
        shared.stream_failed.store(false, Ordering::Relaxed);
        shared.last_callback_ms.store(now_ms(), Ordering::Relaxed);
        stream = open(&shared);
        if stream.is_some() && shared.sample_rate() != old_rate {
            shared.buffer.lock().clear();
            shared.rate_changed.store(true, Ordering::SeqCst);
        }
    }
}

fn build_stream(shared: Arc<Shared>) -> anyhow::Result<cpal::Stream> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("no output device"))?;
    *shared.device_name.lock() = device.name().unwrap_or_default();
    let supported = device.default_output_config()?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    shared.rate.store(config.sample_rate.0, Ordering::SeqCst);
    shared.last_callback_ms.store(now_ms(), Ordering::Relaxed);
    let stream = match format {
        cpal::SampleFormat::F32 => run::<f32>(&device, &config, shared)?,
        cpal::SampleFormat::I16 => run::<i16>(&device, &config, shared)?,
        cpal::SampleFormat::U16 => run::<u16>(&device, &config, shared)?,
        cpal::SampleFormat::I32 => run::<i32>(&device, &config, shared)?,
        other => anyhow::bail!("unsupported sample format {other:?}"),
    };
    stream.play()?;
    Ok(stream)
}

fn run<T>(device: &cpal::Device, config: &cpal::StreamConfig, shared: Arc<Shared>) -> anyhow::Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let rate = config.sample_rate.0 as f32;
    let mut eq = Equalizer::default();
    let mut eq_gen = 0u64;
    let on_error = shared.clone();
    let stream = device.build_output_stream(
        config,
        move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
            shared.last_callback_ms.store(now_ms(), Ordering::Relaxed);
            let ts = info.timestamp();
            if let Some(d) = ts.playback.duration_since(&ts.callback) {
                let l = d.as_secs_f32().min(1.0);
                let old = f32::from_bits(shared.latency.load(Ordering::Relaxed));
                let new = if old == 0.0 { l } else { old * 0.95 + l * 0.05 };
                shared.latency.store(new.to_bits(), Ordering::Relaxed);
            }
            let g = shared.eq_gen.load(Ordering::Relaxed);
            if g != eq_gen {
                eq_gen = g;
                eq.configure(&shared.eq.lock(), rate);
            }
            if shared.paused.load(Ordering::Relaxed) {
                for s in data.iter_mut() {
                    *s = T::from_sample(0.0f32);
                }
                return;
            }
            let vol = f32::from_bits(shared.volume.load(Ordering::Relaxed));
            let bal = f32::from_bits(shared.balance.load(Ordering::Relaxed));
            let vol = vol * vol; // perceptual-ish curve
            let lg = vol * (1.0 - bal).min(1.0);
            let rg = vol * (1.0 + bal).min(1.0);
            let mut buf = shared.buffer.lock();
            let mut viz = shared.viz.lock();
            let mut got = 0u64;
            for frame in data.chunks_mut(channels) {
                let (l, r) = if buf.len() >= 2 {
                    got += 1;
                    let l = buf.pop_front().unwrap_or(0.0);
                    let r = buf.pop_front().unwrap_or(0.0);
                    let (l, r) = eq.process(l, r);
                    viz.push(l, r);
                    ((l * lg).clamp(-1.0, 1.0), (r * rg).clamp(-1.0, 1.0))
                } else {
                    (0.0, 0.0)
                };
                if channels == 1 {
                    frame[0] = T::from_sample((l + r) * 0.5);
                } else {
                    for (c, s) in frame.iter_mut().enumerate() {
                        *s = T::from_sample(match c {
                            0 => l,
                            1 => r,
                            _ => 0.0,
                        });
                    }
                }
            }
            drop(viz);
            drop(buf);
            shared.played_frames.fetch_add(got, Ordering::Relaxed);
        },
        move |e| {
            eprintln!("rustyamp: audio stream error: {e}");
            on_error.stream_failed.store(true, Ordering::Relaxed);
        },
        None,
    )?;
    Ok(stream)
}
