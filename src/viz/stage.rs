//! Full-size visualizer ("the stage"). A small software renderer in the spirit of the
//! classic plugin visualizers: per-pixel feedback warping with decay, additive waveforms,
//! fire, spectrograms, starfields, plasma and a big retro analyzer.

use super::{classic_bar_color, hsv, Analysis, SPECTRUM_BANDS};
use crate::util::Rng;
use rayon::prelude::*;
use std::f32::consts::{PI, TAU};

pub const PRESETS: &[&str] = &[
    "Hyperspace Tunnel",
    "Nebula Drift",
    "Spectral Fire",
    "Waterfall",
    "Kaleidoscope",
    "Starfield Beat",
    "Radial Burst",
    "Liquid Plasma",
    "Vortex Scope",
    "Classic Analyzer",
];

type Px = [f32; 3];

pub struct Stage {
    pub w: usize,
    pub h: usize,
    buf: Vec<Px>,
    tmp: Vec<Px>,
    heat: Vec<f32>,
    stars: Vec<[f32; 3]>,
    bars: Vec<f32>,
    peaks: Vec<f32>,
    peak_v: Vec<f32>,
    rng: Rng,
    t: f32,
    phase: f32,
    hue: f32,
    last_preset: usize,
    rgba: Vec<u8>,
}

impl Stage {
    pub fn new(w: usize, h: usize) -> Self {
        let mut rng = Rng::new();
        let stars = (0..500)
            .map(|_| [rng.f32() * 2.0 - 1.0, rng.f32() * 2.0 - 1.0, rng.f32().max(0.05)])
            .collect();
        Stage {
            w,
            h,
            buf: vec![[0.0; 3]; w * h],
            tmp: vec![[0.0; 3]; w * h],
            heat: vec![0.0; w * h],
            stars,
            bars: vec![0.0; 64],
            peaks: vec![0.0; 64],
            peak_v: vec![0.0; 64],
            rng,
            t: 0.0,
            phase: 0.0,
            hue: 0.0,
            last_preset: usize::MAX,
            rgba: vec![0; w * h * 4],
        }
    }

    fn aspect(&self) -> f32 {
        self.w as f32 / self.h as f32
    }

    /// Render one frame. Returns RGBA bytes (w*h*4).
    pub fn render(&mut self, preset: usize, a: &Analysis, dt: f32) -> &[u8] {
        let dt = dt.clamp(0.001, 0.1);
        self.t += dt;
        self.phase += dt * (0.5 + 0.7 * a.bass.min(2.5));
        self.hue = (self.hue + dt * (0.03 + 0.05 * a.treb.min(2.0)) + if a.beat { 0.07 } else { 0.0 }).fract();
        let preset = preset % PRESETS.len();
        if preset != self.last_preset {
            if matches!(preset, 2 | 3 | 7 | 9) {
                self.clear();
            }
            self.heat.iter_mut().for_each(|h| *h = 0.0);
            self.last_preset = preset;
        }
        match preset {
            0 => self.tunnel(a),
            1 => self.nebula(a),
            2 => self.fire(a),
            3 => self.waterfall(a),
            4 => self.kaleido(a),
            5 => self.starfield(a, dt),
            6 => self.radial(a),
            7 => self.plasma(a),
            8 => self.vortex(a),
            _ => self.analyzer(a, dt),
        }
        self.to_rgba();
        &self.rgba
    }

    // ---- primitives --------------------------------------------------------------------------

    fn clear(&mut self) {
        self.buf.iter_mut().for_each(|p| *p = [0.0; 3]);
    }

    /// Feedback pass: every pixel samples the previous frame at a warped location.
    /// `f` maps destination (u, v) to source (u, v); u spans ±aspect, v spans ±1.
    fn warp<F>(&mut self, decay: f32, f: F)
    where
        F: Fn(f32, f32) -> (f32, f32) + Sync,
    {
        let (w, h) = (self.w, self.h);
        let aspect = self.aspect();
        let src = &self.buf;
        self.tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let v = (y as f32 + 0.5) / h as f32 * 2.0 - 1.0;
            for (x, px) in row.iter_mut().enumerate() {
                let u = ((x as f32 + 0.5) / w as f32 * 2.0 - 1.0) * aspect;
                let (su, sv) = f(u, v);
                let sx = (su / aspect * 0.5 + 0.5) * w as f32 - 0.5;
                let sy = (sv * 0.5 + 0.5) * h as f32 - 0.5;
                let c = sample(src, w, h, sx, sy);
                *px = [c[0] * decay, c[1] * decay, c[2] * decay];
            }
        });
        std::mem::swap(&mut self.buf, &mut self.tmp);
    }

    #[inline]
    fn splat(&mut self, x: f32, y: f32, c: Px) {
        if !(x >= 0.0 && y >= 0.0 && x < (self.w - 1) as f32 && y < (self.h - 1) as f32) {
            return;
        }
        let x0 = x as usize;
        let y0 = y as usize;
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let w = self.w;
        let ws = [(1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy];
        let idx = [y0 * w + x0, y0 * w + x0 + 1, (y0 + 1) * w + x0, (y0 + 1) * w + x0 + 1];
        for k in 0..4 {
            let p = &mut self.buf[idx[k]];
            p[0] += c[0] * ws[k];
            p[1] += c[1] * ws[k];
            p[2] += c[2] * ws[k];
        }
    }

    fn line_px(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Px) {
        let n = ((x1 - x0).abs().max((y1 - y0).abs()).ceil() as usize).clamp(1, 4000);
        for i in 0..=n {
            let t = i as f32 / n as f32;
            self.splat(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, c);
        }
    }

    fn to_px(&self, u: f32, v: f32) -> (f32, f32) {
        let a = self.aspect();
        ((u / a * 0.5 + 0.5) * self.w as f32, (v * 0.5 + 0.5) * self.h as f32)
    }

    /// Line in normalized coordinates (u: ±aspect, v: ±1).
    fn line(&mut self, u0: f32, v0: f32, u1: f32, v1: f32, c: Px) {
        let (x0, y0) = self.to_px(u0, v0);
        let (x1, y1) = self.to_px(u1, v1);
        self.line_px(x0, y0, x1, y1, c);
    }

    fn thick_line(&mut self, u0: f32, v0: f32, u1: f32, v1: f32, c: Px) {
        let (x0, y0) = self.to_px(u0, v0);
        let (x1, y1) = self.to_px(u1, v1);
        self.line_px(x0, y0, x1, y1, c);
        self.line_px(x0 + 0.7, y0 + 0.7, x1 + 0.7, y1 + 0.7, c);
    }

    fn fill_rect(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, c: Px) {
        for y in y0.min(self.h)..y1.min(self.h) {
            let row = y * self.w;
            for x in x0.min(self.w)..x1.min(self.w) {
                self.buf[row + x] = c;
            }
        }
    }

    fn to_rgba(&mut self) {
        self.rgba.par_chunks_mut(4).zip(self.buf.par_iter()).for_each(|(o, p)| {
            o[0] = (p[0].clamp(0.0, 1.0) * 255.0) as u8;
            o[1] = (p[1].clamp(0.0, 1.0) * 255.0) as u8;
            o[2] = (p[2].clamp(0.0, 1.0) * 255.0) as u8;
            o[3] = 255;
        });
    }

    fn wave_at(a: &Analysis, i: usize, right: bool) -> f32 {
        let w = if right { &a.wave_r } else { &a.wave_l };
        w[i % w.len()]
    }

    // ---- presets -----------------------------------------------------------------------------

    fn tunnel(&mut self, a: &Analysis) {
        let zoom = 0.965 - 0.03 * (a.bass - 1.0).clamp(0.0, 1.5);
        let rot = 0.015 * (self.t * 0.37).sin() + 0.05 * a.beat_pulse;
        let (s, c) = rot.sin_cos();
        let t = self.t;
        self.warp(0.935, move |u, v| {
            let r = (u * u + v * v).sqrt();
            let z = zoom + 0.012 * (r * 7.0 - t * 2.5).sin();
            let (x, y) = (u * z, v * z);
            (x * c - y * s, x * s + y * c)
        });
        let n = a.wave_l.len();
        let col = hsv(self.hue, 0.75, 0.55 + 0.6 * a.beat_pulse);
        let base_r = 0.32 + 0.12 * a.beat_pulse + 0.05 * a.bass.min(2.0);
        let mut prev: Option<(f32, f32)> = None;
        let steps = 192;
        for i in 0..=steps {
            let ang = i as f32 / steps as f32 * TAU + self.t * 0.3;
            let s = Self::wave_at(a, i * n / steps, false);
            let r = base_r + s * 0.3;
            let p = (r * ang.cos(), r * ang.sin());
            if let Some(q) = prev {
                self.thick_line(q.0, q.1, p.0, p.1, col);
            }
            prev = Some(p);
        }
    }

    fn nebula(&mut self, a: &Analysis) {
        let amp = 0.006 + 0.012 * a.mid.min(2.0);
        let t = self.t;
        let z = 0.992 - 0.01 * a.beat_pulse;
        self.warp(0.955, move |u, v| {
            (u * z + amp * (v * 5.0 + t).sin(), v * z + amp * (u * 5.0 + t * 1.3).cos())
        });
        let aspect = self.aspect();
        let n = a.wave_l.len();
        let c1 = hsv(self.hue, 0.8, 0.5);
        let c2 = hsv(self.hue + 0.5, 0.8, 0.5);
        let steps = 240;
        for ch in 0..2 {
            let (col, off, right) = if ch == 0 { (c1, -0.35, false) } else { (c2, 0.35, true) };
            let mut prev = None;
            for i in 0..=steps {
                let u = -aspect + 2.0 * aspect * i as f32 / steps as f32;
                let v = off + Self::wave_at(a, i * n / steps, right) * 0.45;
                if let Some((pu, pv)) = prev {
                    self.line(pu, pv, u, v, col);
                }
                prev = Some((u, v));
            }
        }
        // Spectrum sparks rising from the centre.
        for b in (0..SPECTRUM_BANDS).step_by(8) {
            let m = a.spectrum[b];
            if m > 0.55 {
                let u = (b as f32 / SPECTRUM_BANDS as f32 * 2.0 - 1.0) * aspect;
                let (x, y) = self.to_px(u, 0.0 - m * 0.2);
                self.splat(x, y, hsv(self.hue + b as f32 / 512.0, 0.5, m * 1.5));
            }
        }
    }

    fn fire(&mut self, a: &Analysis) {
        let (w, h) = (self.w, self.h);
        // Seed the bottom rows from the spectrum (bass on the left, mirrored).
        for x in 0..w {
            let fx = (x as f32 / w as f32 * 2.0 - 1.0).abs();
            let band = ((fx * 0.85) * SPECTRUM_BANDS as f32) as usize;
            let m = a.spectrum[band.min(SPECTRUM_BANDS - 1)];
            let flicker = self.rng.f32();
            let v = (m * 1.6 + flicker * 0.25 * m + a.beat_pulse * 0.3).min(1.6);
            self.heat[(h - 1) * w + x] = v;
            self.heat[(h - 2) * w + x] = v * (0.8 + 0.2 * flicker);
        }
        let cool = 0.985 - 0.006 * (1.0 - a.bass.min(1.5) / 1.5);
        for y in 0..h - 2 {
            for x in 0..w {
                let xl = if x == 0 { w - 1 } else { x - 1 };
                let xr = if x == w - 1 { 0 } else { x + 1 };
                let s = self.heat[(y + 1) * w + xl]
                    + self.heat[(y + 1) * w + x]
                    + self.heat[(y + 1) * w + xr]
                    + self.heat[(y + 2) * w + x];
                self.heat[y * w + x] = (s * 0.25 * cool - 0.0015).max(0.0);
            }
        }
        for i in 0..w * h {
            let v = self.heat[i];
            self.buf[i] = [(v * 3.0).min(1.0), (v * 3.0 - 1.0).clamp(0.0, 1.0), (v * 3.0 - 2.0).clamp(0.0, 1.0)];
        }
    }

    fn waterfall(&mut self, a: &Analysis) {
        let (w, h) = (self.w, self.h);
        let rows = 2;
        self.buf.copy_within(rows * w.., 0);
        for r in 0..rows {
            let y = h - 1 - r;
            for x in 0..w {
                let b = x * SPECTRUM_BANDS / w;
                let m = a.spectrum[b].powf(1.4);
                // magma-like palette
                let c = [
                    (m * 1.8).min(1.0),
                    (m * 1.6 - 0.45).clamp(0.0, 1.0),
                    (0.35 * m + (m * 2.0 - 1.4).max(0.0)).min(1.0),
                ];
                self.buf[y * w + x] = c;
            }
        }
    }

    fn kaleido(&mut self, a: &Analysis) {
        let t = self.t;
        let rot = 0.01 + 0.02 * a.beat_pulse;
        let (s, c) = rot.sin_cos();
        let _ = t;
        self.warp(0.9, move |u, v| {
            let (x, y) = (u * 1.012, v * 1.012);
            (x * c - y * s, x * s + y * c)
        });
        let n = a.wave_l.len();
        let steps = 96;
        let folds = 6;
        for k in 0..folds {
            let base = k as f32 * TAU / folds as f32 + self.t * 0.2;
            let col = hsv(self.hue + k as f32 * 0.07, 0.7, 0.45 + 0.4 * a.beat_pulse);
            for mirror in [1.0f32, -1.0] {
                let mut prev: Option<(f32, f32)> = None;
                for i in 0..=steps {
                    let r = 0.05 + 0.95 * i as f32 / steps as f32;
                    let off = Self::wave_at(a, i * n / steps, k % 2 == 1) * 0.18 * mirror;
                    let (bs, bc) = base.sin_cos();
                    let p = (r * bc - off * bs, r * bs + off * bc);
                    if let Some(q) = prev {
                        self.line(q.0, q.1, p.0, p.1, col);
                    }
                    prev = Some(p);
                }
            }
        }
    }

    fn starfield(&mut self, a: &Analysis, dt: f32) {
        self.warp(0.78, |u, v| (u * 0.985, v * 0.985));
        let speed = 0.25 + 1.4 * (a.bass - 0.8).max(0.0) + 1.2 * a.beat_pulse;
        let aspect = self.aspect();
        let tint = hsv(self.hue, 0.35, 1.0);
        for i in 0..self.stars.len() {
            let mut s = self.stars[i];
            s[2] -= speed * dt * 0.5;
            let mut u = s[0] / s[2] * 0.5 * aspect;
            let mut v = s[1] / s[2] * 0.5;
            if s[2] <= 0.02 || u.abs() > aspect || v.abs() > 1.0 {
                s = [self.rng.f32() * 2.0 - 1.0, self.rng.f32() * 2.0 - 1.0, 1.0];
                u = s[0] * 0.5 * aspect;
                v = s[1] * 0.5;
            }
            self.stars[i] = s;
            let b = ((1.0 - s[2]).powi(2) * 1.6).min(1.5);
            let (x, y) = self.to_px(u, v);
            let c = [tint[0] * b, tint[1] * b, tint[2] * b];
            self.splat(x, y, c);
            if s[2] < 0.4 {
                self.splat(x + 1.0, y, c);
                self.splat(x, y + 1.0, c);
            }
        }
        if a.beat {
            let f = 0.06;
            self.buf.iter_mut().for_each(|p| {
                p[0] += f * 0.5;
                p[1] += f * 0.3;
                p[2] += f;
            });
        }
    }

    fn radial(&mut self, a: &Analysis) {
        let z = 0.955 - 0.02 * a.beat_pulse;
        let r: f32 = 0.004;
        let (s, c) = r.sin_cos();
        self.warp(0.9, move |u, v| {
            let (x, y) = (u * z, v * z);
            (x * c - y * s, x * s + y * c)
        });
        let bars = 72;
        let r0 = 0.14 + 0.06 * a.beat_pulse;
        for i in 0..bars {
            let b = (i * (SPECTRUM_BANDS * 3 / 4) / bars).min(SPECTRUM_BANDS - 1);
            let m = a.spectrum[b];
            let ang = i as f32 / bars as f32 * PI;
            let col = hsv(self.hue + i as f32 / bars as f32 * 0.5, 0.85, 0.35 + 0.6 * m);
            for sign in [1.0f32, -1.0] {
                let ang = PI / 2.0 + sign * ang + self.t * 0.1;
                let (sa, ca) = ang.sin_cos();
                let r1 = r0 + m * 0.75;
                self.thick_line(r0 * ca, r0 * sa, r1 * ca, r1 * sa, col);
            }
        }
    }

    fn plasma(&mut self, a: &Analysis) {
        let (w, h) = (self.w, self.h);
        let t = self.phase;
        let hue = self.hue;
        let bright = 0.45 + 0.35 * a.level.min(1.0) * 3.0 + 0.25 * a.beat_pulse;
        let warp = 1.0 + 0.4 * a.mid.min(2.0);
        self.buf.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let fy = y as f32 / h as f32 * 6.0;
            for (x, p) in row.iter_mut().enumerate() {
                let fx = x as f32 / w as f32 * 8.0;
                let v = (fx * 0.9 * warp + t).sin()
                    + (fy * 1.1 + t * 1.3).sin()
                    + ((fx + fy) * 0.6 + t * 0.7).sin()
                    + (((fx - 4.0).powi(2) + (fy - 3.0).powi(2)).sqrt() * 1.3 - t * 1.6).sin();
                let k = v * PI * 0.5 + hue * TAU;
                *p = [
                    (0.5 + 0.5 * k.sin()) * bright,
                    (0.5 + 0.5 * (k + 2.094).sin()) * bright,
                    (0.5 + 0.5 * (k + 4.189).sin()) * bright,
                ];
            }
        });
        let aspect = self.aspect();
        let n = a.wave_l.len();
        let steps = 200;
        let mut prev = None;
        for i in 0..=steps {
            let u = -aspect + 2.0 * aspect * i as f32 / steps as f32;
            let v = Self::wave_at(a, i * n / steps, false) * 0.5;
            if let Some((pu, pv)) = prev {
                self.thick_line(pu, pv, u, v, [0.5, 0.5, 0.5]);
            }
            prev = Some((u, v));
        }
    }

    fn vortex(&mut self, a: &Analysis) {
        let swirl = 0.06 * (1.0 + 0.6 * a.treb.min(2.0));
        let z = 0.985 - 0.015 * a.beat_pulse;
        self.warp(0.94, move |u, v| {
            let r = (u * u + v * v).sqrt();
            let ang = swirl * (1.0 - r.min(1.2) / 1.2);
            let (s, c) = ang.sin_cos();
            ((u * c - v * s) * z, (u * s + v * c) * z)
        });
        let n = a.wave_l.len();
        let col = hsv(self.hue + 0.15, 0.6, 0.5 + 0.5 * a.beat_pulse);
        let mut prev: Option<(f32, f32)> = None;
        for i in 0..n {
            let l = a.wave_l[i];
            let r = a.wave_r[i];
            let p = ((l - r) * 0.707 * 0.9, (l + r) * 0.707 * 0.9);
            if let Some(q) = prev {
                self.line(q.0, q.1, p.0, p.1, col);
            }
            prev = Some(p);
        }
    }

    fn analyzer(&mut self, a: &Analysis, dt: f32) {
        let (w, h) = (self.w, self.h);
        self.buf.iter_mut().for_each(|p| *p = [0.02, 0.02, 0.035]);
        // grid
        for gy in (0..h).step_by(h / 12) {
            self.fill_rect(0, gy, w, gy + 1, [0.06, 0.07, 0.09]);
        }
        let nb = self.bars.len();
        let base = (h as f32 * 0.74) as usize;
        let top = (h as f32 * 0.06) as usize;
        let cell = 4usize;
        let bar_w = w / nb;
        for i in 0..nb {
            let b0 = i * SPECTRUM_BANDS / nb;
            let b1 = ((i + 1) * SPECTRUM_BANDS / nb).max(b0 + 1);
            let m = a.spectrum[b0..b1].iter().cloned().fold(0.0f32, f32::max);
            self.bars[i] = if m > self.bars[i] { m } else { (self.bars[i] - dt * 1.6).max(m) };
            if self.bars[i] >= self.peaks[i] {
                self.peaks[i] = self.bars[i];
                self.peak_v[i] = 0.0;
            } else {
                self.peak_v[i] += dt * 1.2;
                self.peaks[i] = (self.peaks[i] - self.peak_v[i] * dt).max(0.0);
            }
            let x0 = i * bar_w + 1;
            let x1 = (i + 1) * bar_w - 1;
            let span = base - top;
            let hpx = (self.bars[i] * span as f32) as usize;
            let mut y = 0;
            while y + cell <= hpx {
                let c = classic_bar_color(y as f32 / span as f32);
                self.fill_rect(x0, base - y - cell + 1, x1, base - y, c);
                // reflection
                let ry = base + 2 + y / 2;
                if ry + 1 < h {
                    self.fill_rect(x0, ry, x1, ry + 1, [c[0] * 0.18, c[1] * 0.18, c[2] * 0.18]);
                }
                y += cell;
            }
            let py = base.saturating_sub((self.peaks[i] * span as f32) as usize + 2);
            self.fill_rect(x0, py, x1, py + 2, [0.85, 0.85, 0.9]);
        }
    }
}

#[inline]
fn sample(buf: &[Px], w: usize, h: usize, x: f32, y: f32) -> Px {
    if !(x >= 0.0 && y >= 0.0 && x <= (w - 1) as f32 && y <= (h - 1) as f32) {
        return [0.0; 3];
    }
    let x0 = x as usize;
    let y0 = y as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let a = buf[y0 * w + x0];
    let b = buf[y0 * w + x1];
    let c = buf[y1 * w + x0];
    let d = buf[y1 * w + x1];
    let mut o = [0.0; 3];
    for k in 0..3 {
        let top = a[k] + (b[k] - a[k]) * fx;
        let bot = c[k] + (d[k] - c[k]) * fx;
        o[k] = top + (bot - top) * fy;
    }
    o
}
