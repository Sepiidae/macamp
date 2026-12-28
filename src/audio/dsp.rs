//! 10-band graphic equalizer (RBJ biquads) and a streaming linear resampler.

use serde::{Deserialize, Serialize};

pub const EQ_FREQS: [f32; 10] = [
    60.0, 170.0, 310.0, 600.0, 1000.0, 3000.0, 6000.0, 12000.0, 14000.0, 16000.0,
];
pub const EQ_LABELS: [&str; 10] = ["60", "170", "310", "600", "1K", "3K", "6K", "12K", "14K", "16K"];
pub const EQ_RANGE_DB: f32 = 12.0;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct EqSettings {
    pub enabled: bool,
    /// Preamp in dB.
    pub preamp: f32,
    /// Band gains in dB, -12..=12.
    pub gains: [f32; 10],
}

impl Default for EqSettings {
    fn default() -> Self {
        EqSettings { enabled: true, preamp: 0.0, gains: [0.0; 10] }
    }
}

pub fn eq_presets() -> &'static [(&'static str, [f32; 10])] {
    &[
        ("Flat", [0.0; 10]),
        ("Rock", [5.0, 3.5, -2.0, -4.0, -1.5, 2.0, 5.0, 6.5, 6.5, 6.5]),
        ("Pop", [-1.5, 2.0, 4.0, 5.0, 3.5, 0.0, -1.5, -1.5, -1.5, -1.5]),
        ("Jazz", [3.0, 2.0, 0.0, 2.0, -2.0, -2.0, 0.0, 2.0, 3.0, 4.0]),
        ("Classical", [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -4.5, -4.5, -4.5, -6.0]),
        ("Dance", [6.0, 4.5, 1.5, 0.0, 0.0, -3.0, -4.0, -4.0, 0.0, 0.0]),
        ("Bass Boost", [7.5, 6.0, 4.0, 2.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ("Treble Boost", [0.0, 0.0, 0.0, 0.0, 0.5, 2.5, 4.5, 6.5, 7.5, 8.5]),
        ("Vocal", [-2.0, -3.0, -1.0, 2.0, 4.0, 4.0, 3.0, 1.0, 0.0, -1.0]),
        ("Loudness", [5.5, 4.0, 0.0, -1.0, -2.0, 0.0, 1.0, 3.0, 4.5, 5.5]),
        ("Headphones", [3.0, 6.0, 3.0, -2.0, -1.0, 1.0, 3.0, 6.0, 7.5, 8.5]),
        ("Live", [-3.0, 0.0, 2.5, 3.0, 3.0, 3.0, 2.5, 1.5, 1.5, 1.5]),
        ("Soft", [3.0, 1.0, 0.0, -1.0, 0.0, 2.5, 5.0, 6.0, 7.0, 8.0]),
    ]
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn set_peaking(&mut self, f: f32, gain_db: f32, q: f32, fs: f32) {
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = std::f32::consts::TAU * f / fs;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q);
        let a0 = 1.0 + alpha / a;
        self.b0 = (1.0 + alpha * a) / a0;
        self.b1 = (-2.0 * c) / a0;
        self.b2 = (1.0 - alpha * a) / a0;
        self.a1 = (-2.0 * c) / a0;
        self.a2 = (1.0 - alpha / a) / a0;
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

pub struct Equalizer {
    l: [Biquad; 10],
    r: [Biquad; 10],
    active: [bool; 10],
    pre: f32,
    enabled: bool,
}

impl Default for Equalizer {
    fn default() -> Self {
        Equalizer {
            l: [Biquad::default(); 10],
            r: [Biquad::default(); 10],
            active: [false; 10],
            pre: 1.0,
            enabled: false,
        }
    }
}

impl Equalizer {
    pub fn configure(&mut self, s: &EqSettings, fs: f32) {
        self.enabled = s.enabled;
        self.pre = 10f32.powf(s.preamp / 20.0);
        for i in 0..10 {
            let g = s.gains[i].clamp(-EQ_RANGE_DB, EQ_RANGE_DB);
            let f = EQ_FREQS[i];
            let was_active = self.active[i];
            self.active[i] = g.abs() > 0.01 && f < fs * 0.45;
            if self.active[i] {
                self.l[i].set_peaking(f, g, 1.41, fs);
                self.r[i].set_peaking(f, g, 1.41, fs);
                if !was_active {
                    self.l[i].z1 = 0.0;
                    self.l[i].z2 = 0.0;
                    self.r[i].z1 = 0.0;
                    self.r[i].z2 = 0.0;
                }
            }
        }
    }

    #[inline]
    pub fn process(&mut self, mut l: f32, mut r: f32) -> (f32, f32) {
        if !self.enabled {
            return (l, r);
        }
        l *= self.pre;
        r *= self.pre;
        for i in 0..10 {
            if self.active[i] {
                l = self.l[i].process(l);
                r = self.r[i].process(r);
            }
        }
        (l, r)
    }
}

/// Streaming linear-interpolation resampler for interleaved stereo.
pub struct Resampler {
    ratio: f64,
    pos: f64,
    prev: [f32; 2],
    primed: bool,
}

impl Resampler {
    pub fn new(src_rate: u32, dst_rate: u32) -> Self {
        Resampler {
            ratio: src_rate as f64 / dst_rate.max(1) as f64,
            pos: -1.0,
            prev: [0.0; 2],
            primed: false,
        }
    }

    pub fn reset(&mut self) {
        self.pos = -1.0;
        self.primed = false;
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if (self.ratio - 1.0).abs() < 1e-9 {
            out.extend_from_slice(input);
            return;
        }
        let n = input.len() / 2;
        if n == 0 {
            return;
        }
        if !self.primed {
            self.prev = [input[0], input[1]];
            self.primed = true;
        }
        let get = |i: isize, c: usize| -> f32 {
            if i < 0 {
                self.prev[c]
            } else {
                input[i as usize * 2 + c]
            }
        };
        out.reserve(((n as f64) / self.ratio) as usize * 2 + 4);
        while self.pos < (n - 1) as f64 {
            let i = self.pos.floor();
            let f = (self.pos - i) as f32;
            let i = i as isize;
            for c in 0..2 {
                let a = get(i, c);
                let b = get(i + 1, c);
                out.push(a + (b - a) * f);
            }
            self.pos += self.ratio;
        }
        self.pos -= n as f64;
        self.prev = [input[(n - 1) * 2], input[(n - 1) * 2 + 1]];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_ratio() {
        let mut r = Resampler::new(44100, 48000);
        let input = vec![0.5f32; 44100 * 2];
        let mut out = Vec::new();
        r.process(&input, &mut out);
        let frames = out.len() / 2;
        assert!((frames as i64 - 48000).abs() < 4, "got {frames}");
        assert!(out.iter().all(|s| (s - 0.5).abs() < 1e-5));
    }

    #[test]
    fn flat_eq_is_transparent() {
        let mut eq = Equalizer::default();
        eq.configure(&EqSettings::default(), 44100.0);
        for i in 0..1000 {
            let x = (i as f32 * 0.05).sin();
            let (l, r) = eq.process(x, -x);
            assert!((l - x).abs() < 1e-6 && (r + x).abs() < 1e-6);
        }
    }

    #[test]
    fn boost_increases_level() {
        let mut eq = Equalizer::default();
        let mut s = EqSettings::default();
        s.gains[4] = 12.0; // 1 kHz
        eq.configure(&s, 48000.0);
        let mut peak = 0.0f32;
        for i in 0..48000 {
            let x = (std::f32::consts::TAU * 1000.0 * i as f32 / 48000.0).sin() * 0.1;
            let (l, _) = eq.process(x, x);
            if i > 4800 {
                peak = peak.max(l.abs());
            }
        }
        assert!(peak > 0.35, "peak {peak}");
    }
}
