//! Audio analysis shared by every visualizer: FFT spectrum, waveforms, bass/mid/treble
//! energy (relative to their running averages, MilkDrop-style) and beat detection.

pub mod calm;
pub mod stage;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

pub const FFT_N: usize = 2048;
pub const SPECTRUM_BANDS: usize = 256;
pub const WAVE_LEN: usize = 576;

#[derive(Clone)]
pub struct Analysis {
    /// Log-frequency spectrum, 0..1, `SPECTRUM_BANDS` long (20 Hz .. 18 kHz).
    pub spectrum: Vec<f32>,
    /// Most recent waveform, -1..1.
    pub wave_l: Vec<f32>,
    pub wave_r: Vec<f32>,
    /// Energies relative to their long-term average (≈1.0 is "normal").
    pub bass: f32,
    pub mid: f32,
    pub treb: f32,
    /// RMS level 0..1.
    pub level: f32,
    pub beat: bool,
    /// 1.0 on a beat, decays towards 0.
    pub beat_pulse: f32,
    pub time: f64,
}

impl Default for Analysis {
    fn default() -> Self {
        Analysis {
            spectrum: vec![0.0; SPECTRUM_BANDS],
            wave_l: vec![0.0; WAVE_LEN],
            wave_r: vec![0.0; WAVE_LEN],
            bass: 0.0,
            mid: 0.0,
            treb: 0.0,
            level: 0.0,
            beat: false,
            beat_pulse: 0.0,
            time: 0.0,
        }
    }
}

pub struct Analyzer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    window_sum: f32,
    buf: Vec<Complex<f32>>,
    mags: Vec<f32>,
    avg: [f32; 3],
    short: [f32; 3],
    last_beat: f64,
    pub a: Analysis,
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyzer {
    pub fn new() -> Self {
        let fft = FftPlanner::new().plan_fft_forward(FFT_N);
        let window: Vec<f32> = (0..FFT_N)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / (FFT_N - 1) as f32).cos())
            .collect();
        let window_sum = window.iter().sum();
        Analyzer {
            fft,
            window,
            window_sum,
            buf: vec![Complex::new(0.0, 0.0); FFT_N],
            mags: vec![0.0; FFT_N / 2],
            avg: [1e-4; 3],
            short: [0.0; 3],
            last_beat: 0.0,
            a: Analysis::default(),
        }
    }

    /// `l`/`r` should hold at least `FFT_N` recent samples (fewer is zero-padded).
    pub fn update(&mut self, l: &[f32], r: &[f32], rate: f32, dt: f32, active: bool) {
        let dt = dt.clamp(0.001, 0.1);
        self.a.time += dt as f64;
        let n = FFT_N;
        let off = l.len().saturating_sub(n);
        let mut sumsq = 0.0f32;
        for i in 0..n {
            let (sl, sr) = if active && off + i < l.len() {
                (l[off + i], r.get(off + i).copied().unwrap_or(0.0))
            } else {
                (0.0, 0.0)
            };
            let m = (sl + sr) * 0.5;
            sumsq += m * m;
            self.buf[i] = Complex::new(m * self.window[i], 0.0);
        }
        self.fft.process(&mut self.buf);
        let norm = 2.0 / self.window_sum;
        for k in 0..n / 2 {
            self.mags[k] = self.buf[k].norm() * norm;
        }

        // Log-spaced bands with a gentle +3 dB/octave tilt so treble is visible.
        let (fmin, fmax) = (20.0f32, 18000.0f32.min(rate * 0.48));
        let bin_hz = rate / n as f32;
        let smooth = (dt * 14.0).min(1.0);
        for b in 0..SPECTRUM_BANDS {
            let f0 = fmin * (fmax / fmin).powf(b as f32 / SPECTRUM_BANDS as f32);
            let f1 = fmin * (fmax / fmin).powf((b + 1) as f32 / SPECTRUM_BANDS as f32);
            let k0 = (f0 / bin_hz).floor() as usize;
            let k1 = ((f1 / bin_hz).ceil() as usize).max(k0 + 1).min(n / 2 - 1);
            let mut m = 0.0f32;
            for k in k0.min(n / 2 - 1)..=k1 {
                m = m.max(self.mags[k]);
            }
            let fc = (f0 * f1).sqrt();
            let tilt = 3.0 * (fc / 1000.0).log2();
            let db = 20.0 * (m + 1e-9).log10() + tilt;
            let v = ((db + 66.0) / 60.0).clamp(0.0, 1.0);
            let old = self.a.spectrum[b];
            self.a.spectrum[b] = if v > old { v } else { old + (v - old) * smooth };
        }

        // Band energies.
        let ranges = [(20.0, 250.0), (250.0, 2500.0), (2500.0, 16000.0)];
        let mut e = [0.0f32; 3];
        for (i, (lo, hi)) in ranges.iter().enumerate() {
            let k0 = (*lo / bin_hz) as usize;
            let k1 = ((*hi / bin_hz) as usize).min(n / 2 - 1);
            for k in k0..=k1 {
                e[i] += self.mags[k] * self.mags[k];
            }
        }
        let long_k = 1.0 - (-dt / 2.0).exp();
        let short_k = 1.0 - (-dt / 0.06).exp();
        let mut rel = [0.0f32; 3];
        for i in 0..3 {
            self.avg[i] += (e[i] - self.avg[i]) * long_k;
            self.short[i] += (e[i] - self.short[i]) * short_k;
            rel[i] = if self.avg[i] > 1e-7 { (self.short[i] / self.avg[i]).min(4.0) } else { 0.0 };
        }
        let s = (dt * 10.0).min(1.0);
        self.a.bass += (rel[0] - self.a.bass) * s;
        self.a.mid += (rel[1] - self.a.mid) * s;
        self.a.treb += (rel[2] - self.a.treb) * s;

        self.a.beat = false;
        if rel[0] > 1.45 && self.avg[0] > 1e-6 && self.a.time - self.last_beat > 0.28 {
            self.a.beat = true;
            self.a.beat_pulse = 1.0;
            self.last_beat = self.a.time;
        }
        self.a.beat_pulse = (self.a.beat_pulse - dt * 3.0).max(0.0);
        self.a.level = (sumsq / n as f32).sqrt().min(1.0);

        // Waveforms: the most recent WAVE_LEN samples.
        let off = l.len().saturating_sub(WAVE_LEN);
        for i in 0..WAVE_LEN {
            let (sl, sr) = if active && off + i < l.len() {
                (l[off + i], r.get(off + i).copied().unwrap_or(0.0))
            } else {
                (0.0, 0.0)
            };
            self.a.wave_l[i] = sl;
            self.a.wave_r[i] = sr;
        }
    }
}

pub fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let i = h.floor();
    let f = h - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match i as i32 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

/// The classic analyzer gradient: green at the bottom, through yellow, to red at the top.
pub fn classic_bar_color(t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        let k = t / 0.5;
        [0.1 + 0.85 * k, 0.85, 0.12]
    } else {
        let k = (t - 0.5) / 0.5;
        [0.95, 0.85 * (1.0 - k) + 0.12 * k, 0.12]
    }
}
