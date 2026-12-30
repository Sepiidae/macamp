//! Draws RustyAmp's bundled classic skins (assets/skins/*.wsz) and the app icon
//! (assets/icon.png, icon.ico, icon.icns). Everything here is original artwork, generated
//! from code, released with the project under the MIT license.
//!
//!     cargo run --example gen_skins

#[path = "../src/skin/layout.rs"]
mod layout;

use image::{ImageFormat, Rgb, RgbImage, RgbaImage};
use layout::R;
use std::io::{Cursor, Write};

type C = [u8; 3];

#[derive(Clone, Copy, PartialEq)]
enum Tex {
    Brushed,
    Scanline,
    Paper,
}

#[derive(Clone, Copy)]
struct Theme {
    name: &'static str,
    frame: C,
    frame_hi: C,
    frame_lo: C,
    face: C,
    ink: C,
    label: C,
    lcd_bg: C,
    lcd_fg: C,
    lcd_dim: C,
    accent: C,
    title_a: C,
    title_b: C,
    title_ink: C,
    tex: Tex,
}

const THEMES: &[Theme] = &[
    Theme {
        name: "Midnight Chrome",
        frame: [0x3a, 0x42, 0x55],
        frame_hi: [0x8a, 0x96, 0xb0],
        frame_lo: [0x16, 0x1a, 0x24],
        face: [0x52, 0x5c, 0x74],
        ink: [0xe6, 0xec, 0xf8],
        label: [0xc1, 0xca, 0xdb],
        lcd_bg: [0x05, 0x0a, 0x12],
        lcd_fg: [0x4c, 0xe0, 0xff],
        lcd_dim: [0x12, 0x2c, 0x3a],
        accent: [0xff, 0x9a, 0x3c],
        title_a: [0x65, 0x72, 0x91],
        title_b: [0x2a, 0x32, 0x46],
        title_ink: [0xff, 0xff, 0xff],
        tex: Tex::Brushed,
    },
    Theme {
        name: "Neon Arcade",
        frame: [0x1c, 0x12, 0x2a],
        frame_hi: [0x6a, 0x3c, 0x8e],
        frame_lo: [0x08, 0x04, 0x0e],
        face: [0x2c, 0x1c, 0x42],
        ink: [0xff, 0x5c, 0xd6],
        label: [0x9c, 0x7c, 0xc8],
        lcd_bg: [0x02, 0x00, 0x08],
        lcd_fg: [0x3c, 0xff, 0xf0],
        lcd_dim: [0x0c, 0x2a, 0x30],
        accent: [0xff, 0x3c, 0xb4],
        title_a: [0x8a, 0x24, 0xc8],
        title_b: [0x24, 0x0c, 0x50],
        title_ink: [0xff, 0xe4, 0xff],
        tex: Tex::Scanline,
    },
    Theme {
        name: "Copper Console",
        frame: [0x5a, 0x38, 0x22],
        frame_hi: [0xc8, 0x8c, 0x5a],
        frame_lo: [0x22, 0x12, 0x08],
        face: [0x74, 0x4a, 0x2c],
        ink: [0xff, 0xe0, 0xb4],
        label: [0xe6, 0xc2, 0x9a],
        lcd_bg: [0x10, 0x08, 0x02],
        lcd_fg: [0xff, 0xb4, 0x2c],
        lcd_dim: [0x3a, 0x22, 0x08],
        accent: [0xff, 0x5a, 0x24],
        title_a: [0x94, 0x5d, 0x34],
        title_b: [0x4a, 0x2a, 0x14],
        title_ink: [0xff, 0xf0, 0xd8],
        tex: Tex::Brushed,
    },
    Theme {
        name: "Paper Mint",
        frame: [0xd8, 0xe4, 0xd8],
        frame_hi: [0xfa, 0xff, 0xfa],
        frame_lo: [0x88, 0x9c, 0x8c],
        face: [0xe8, 0xf0, 0xe6],
        ink: [0x2a, 0x4a, 0x38],
        label: [0x3e, 0x57, 0x48],
        lcd_bg: [0x1a, 0x2e, 0x24],
        lcd_fg: [0x9c, 0xff, 0xb8],
        lcd_dim: [0x2c, 0x4a, 0x3a],
        accent: [0xff, 0x7a, 0x5c],
        title_a: [0xa8, 0xd8, 0xbc],
        title_b: [0x6c, 0xa8, 0x88],
        title_ink: [0x14, 0x30, 0x22],
        tex: Tex::Paper,
    },
];

// ---- color helpers ----------------------------------------------------------------------------

fn lerp(a: C, b: C, t: f32) -> C {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8)
}

fn shade(c: C, f: f32) -> C {
    [0, 1, 2].map(|i| (c[i] as f32 * f).clamp(0.0, 255.0) as u8)
}

fn hash(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 13;
    (h & 0xffff) as f32 / 65535.0
}

// ---- canvas -----------------------------------------------------------------------------------

struct Canvas {
    img: RgbImage,
}

impl Canvas {
    fn new(w: i32, h: i32, bg: C) -> Self {
        Canvas { img: RgbImage::from_pixel(w as u32, h as u32, Rgb(bg)) }
    }
    fn px(&mut self, x: i32, y: i32, c: C) {
        if x >= 0 && y >= 0 && (x as u32) < self.img.width() && (y as u32) < self.img.height() {
            self.img.put_pixel(x as u32, y as u32, Rgb(c));
        }
    }
    fn get(&self, x: i32, y: i32) -> C {
        self.img.get_pixel(x as u32, y as u32).0
    }
    fn fill(&mut self, r: R, c: C) {
        for y in r.1..r.1 + r.3 {
            for x in r.0..r.0 + r.2 {
                self.px(x, y, c);
            }
        }
    }
    fn vgrad(&mut self, r: R, a: C, b: C) {
        for y in 0..r.3 {
            let c = lerp(a, b, y as f32 / (r.3 - 1).max(1) as f32);
            self.fill(R(r.0, r.1 + y, r.2, 1), c);
        }
    }
    fn hline(&mut self, x0: i32, x1: i32, y: i32, c: C) {
        for x in x0..x1 {
            self.px(x, y, c);
        }
    }
    fn vline(&mut self, x: i32, y0: i32, y1: i32, c: C) {
        for y in y0..y1 {
            self.px(x, y, c);
        }
    }
    /// 1 px bevel: `tl` on the top/left edges, `br` on the bottom/right.
    fn bevel(&mut self, r: R, tl: C, br: C) {
        self.hline(r.0, r.0 + r.2, r.1, tl);
        self.vline(r.0, r.1, r.1 + r.3, tl);
        self.hline(r.0, r.0 + r.2, r.1 + r.3 - 1, br);
        self.vline(r.0 + r.2 - 1, r.1, r.1 + r.3, br);
    }
    fn texture(&mut self, r: R, tex: Tex) {
        for y in r.1..r.1 + r.3 {
            for x in r.0..r.0 + r.2 {
                let c = self.get(x, y);
                let f = match tex {
                    Tex::Brushed => 0.94 + 0.08 * (hash(0, y) * 0.55 + hash(x / 9, y) * 0.45),
                    Tex::Scanline => if y % 2 == 1 { 0.86 } else { 1.0 },
                    Tex::Paper => 0.975 + 0.035 * hash(x, y),
                };
                self.px(x, y, shade(c, f));
            }
        }
    }
    fn text(&mut self, x: i32, y: i32, s: &str, c: C) {
        let mut cx = x;
        for ch in s.chars() {
            if let Some(rows) = font(ch) {
                for (ry, row) in rows.iter().enumerate() {
                    for (rx, b) in row.bytes().enumerate() {
                        if b == b'#' {
                            self.px(cx + rx as i32, y + ry as i32, c);
                        }
                    }
                }
            }
            cx += 5;
        }
    }
    fn text_w(s: &str) -> i32 {
        s.chars().count() as i32 * 5 - 1
    }
    fn text_center(&mut self, r: R, s: &str, c: C) {
        let x = r.0 + (r.2 - Self::text_w(s)) / 2;
        let y = r.1 + (r.3 - 5) / 2;
        self.text(x, y, s, c);
    }
    fn tri(&mut self, pts: [(f32, f32); 3], c: C) {
        let (minx, maxx) = (pts.iter().map(|p| p.0).fold(f32::MAX, f32::min), pts.iter().map(|p| p.0).fold(f32::MIN, f32::max));
        let (miny, maxy) = (pts.iter().map(|p| p.1).fold(f32::MAX, f32::min), pts.iter().map(|p| p.1).fold(f32::MIN, f32::max));
        let edge = |a: (f32, f32), b: (f32, f32), p: (f32, f32)| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
        for y in miny.floor() as i32..=maxy.ceil() as i32 {
            for x in minx.floor() as i32..=maxx.ceil() as i32 {
                let p = (x as f32 + 0.5, y as f32 + 0.5);
                let e0 = edge(pts[0], pts[1], p);
                let e1 = edge(pts[1], pts[2], p);
                let e2 = edge(pts[2], pts[0], p);
                if (e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0) || (e0 <= 0.0 && e1 <= 0.0 && e2 <= 0.0) {
                    self.px(x, y, c);
                }
            }
        }
    }
    fn bmp(&self) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        self.img.write_to(&mut out, ImageFormat::Bmp).unwrap();
        out.into_inner()
    }
}

/// RustyAmp's own 4x5 pixel font for text.bmp and the labels.
fn font(c: char) -> Option<[&'static str; 5]> {
    let c = c.to_lowercase().next().unwrap_or(c);
    Some(match c {
        'a' => [".##.", "#..#", "####", "#..#", "#..#"],
        'b' => ["###.", "#..#", "###.", "#..#", "###."],
        'c' => [".###", "#...", "#...", "#...", ".###"],
        'd' => ["###.", "#..#", "#..#", "#..#", "###."],
        'e' => ["####", "#...", "###.", "#...", "####"],
        'f' => ["####", "#...", "###.", "#...", "#..."],
        'g' => [".###", "#...", "#.##", "#..#", ".###"],
        'h' => ["#..#", "#..#", "####", "#..#", "#..#"],
        'i' => ["###.", ".#..", ".#..", ".#..", "###."],
        'j' => ["..##", "...#", "...#", "#..#", ".##."],
        'k' => ["#..#", "#.#.", "##..", "#.#.", "#..#"],
        'l' => ["#...", "#...", "#...", "#...", "####"],
        'm' => ["#..#", "####", "####", "#..#", "#..#"],
        'n' => ["#..#", "##.#", "#.##", "#..#", "#..#"],
        'o' => [".##.", "#..#", "#..#", "#..#", ".##."],
        'p' => ["###.", "#..#", "###.", "#...", "#..."],
        'q' => [".##.", "#..#", "#..#", "#.#.", ".#.#"],
        'r' => ["###.", "#..#", "###.", "#.#.", "#..#"],
        's' => [".###", "#...", ".##.", "...#", "###."],
        't' => ["###.", ".#..", ".#..", ".#..", ".#.."],
        'u' => ["#..#", "#..#", "#..#", "#..#", ".##."],
        'v' => ["#..#", "#..#", "#..#", ".##.", ".##."],
        'w' => ["#..#", "#..#", "####", "####", "#..#"],
        'x' => ["#..#", "#..#", ".##.", "#..#", "#..#"],
        'y' => ["#..#", "#..#", ".###", "...#", ".##."],
        'z' => ["####", "...#", ".##.", "#...", "####"],
        '0' => [".##.", "#.##", "#..#", "##.#", ".##."],
        '1' => [".#..", "##..", ".#..", ".#..", "###."],
        '2' => ["###.", "...#", ".##.", "#...", "####"],
        '3' => ["###.", "...#", ".##.", "...#", "###."],
        '4' => ["#..#", "#..#", "####", "...#", "...#"],
        '5' => ["####", "#...", "###.", "...#", "###."],
        '6' => [".##.", "#...", "###.", "#..#", ".##."],
        '7' => ["####", "...#", "..#.", ".#..", ".#.."],
        '8' => [".##.", "#..#", ".##.", "#..#", ".##."],
        '9' => [".##.", "#..#", ".###", "...#", ".##."],
        '"' => ["#.#.", "#.#.", "....", "....", "...."],
        '@' => [".##.", "#..#", "#.##", "#...", ".###"],
        '…' => ["....", "....", "....", "....", "#.#."],
        '.' => ["....", "....", "....", "....", ".#.."],
        ':' => ["....", ".#..", "....", ".#..", "...."],
        '(' => ["..#.", ".#..", ".#..", ".#..", "..#."],
        ')' => [".#..", "..#.", "..#.", "..#.", ".#.."],
        '-' => ["....", "....", "###.", "....", "...."],
        '\'' => [".#..", ".#..", "....", "....", "...."],
        '!' => [".#..", ".#..", ".#..", "....", ".#.."],
        '_' => ["....", "....", "....", "....", "####"],
        '+' => ["....", ".#..", "###.", ".#..", "...."],
        '\\' => ["#...", "#...", ".#..", "..#.", "..#."],
        '/' => ["..#.", "..#.", ".#..", "#...", "#..."],
        '[' => [".##.", ".#..", ".#..", ".#..", ".##."],
        ']' => [".##.", "..#.", "..#.", "..#.", ".##."],
        '^' => [".#..", "#.#.", "....", "....", "...."],
        '&' => [".#..", "#.#.", ".#..", "#.#.", ".#.#"],
        '%' => ["#..#", "..#.", ".#..", "#...", "#..#"],
        ',' => ["....", "....", "....", ".#..", "#..."],
        '=' => ["....", "###.", "....", "###.", "...."],
        '$' => [".###", "##..", ".##.", "..##", "###."],
        '#' => [".#.#", "####", ".#.#", "####", ".#.#"],
        'å' => [".##.", "....", "####", "#..#", "#..#"],
        'ö' => ["#..#", ".##.", "#..#", "#..#", ".##."],
        'ä' => ["#..#", ".##.", "#..#", "####", "#..#"],
        '?' => ["###.", "...#", ".##.", "....", ".#.."],
        '*' => ["....", "#.#.", ".#..", "#.#.", "...."],
        ' ' => ["....", "....", "....", "....", "...."],
        _ => return None,
    })
}

// ---- reusable pieces --------------------------------------------------------------------------

fn frame_fill(c: &mut Canvas, t: &Theme, r: R) {
    c.vgrad(r, lerp(t.frame, t.frame_hi, 0.18), shade(t.frame, 0.9));
    c.texture(r, t.tex);
}

/// Flat fill for pieces that get tiled, so no gradient seams show.
fn frame_flat(c: &mut Canvas, t: &Theme, r: R) {
    c.fill(r, lerp(t.frame, t.frame_hi, 0.08));
    c.texture(r, t.tex);
}

fn sunken(c: &mut Canvas, t: &Theme, r: R, bg: C) {
    c.fill(r, bg);
    c.bevel(r, t.frame_lo, t.frame_hi);
}

fn button(c: &mut Canvas, t: &Theme, r: R, pressed: bool) {
    if pressed {
        c.vgrad(r, shade(t.face, 0.75), shade(t.face, 0.9));
        c.bevel(r, t.frame_lo, lerp(t.face, t.frame_hi, 0.4));
    } else {
        c.vgrad(r, lerp(t.face, t.frame_hi, 0.25), shade(t.face, 0.88));
        c.bevel(r, t.frame_hi, t.frame_lo);
    }
}

fn led(c: &mut Canvas, t: &Theme, x: i32, y: i32, on: bool) {
    let col = if on { t.accent } else { shade(t.face, 0.55) };
    c.fill(R(x, y, 4, 3), col);
    if on {
        c.px(x, y, lerp(t.accent, [255, 255, 255], 0.6));
    }
}

/// A labelled toggle with an LED, in its four states.
fn toggle(c: &mut Canvas, t: &Theme, r: R, label: &str, pressed: bool, on: bool) {
    button(c, t, r, pressed);
    let o = if pressed { 1 } else { 0 };
    led(c, t, r.0 + 3 + o, r.1 + (r.3 - 3) / 2 + o, on);
    let tr = R(r.0 + 7 + o, r.1 + o, r.2 - 8, r.3);
    c.text_center(tr, label, if on { t.ink } else { lerp(t.ink, t.face, 0.35) });
}

fn grooves(c: &mut Canvas, t: &Theme, x0: i32, x1: i32, y: i32, rows: i32, hi: C, lo: C) {
    let _ = t;
    for i in 0..rows {
        c.hline(x0, x1, y + i * 2, hi);
        c.hline(x0, x1, y + i * 2 + 1, lo);
    }
}

fn seven_seg(c: &mut Canvas, x: i32, y: i32, digit: Option<u8>, on: C, off: C) {
    // segments: a b c d e f g
    const MAP: [u8; 10] = [0x3f, 0x06, 0x5b, 0x4f, 0x66, 0x6d, 0x7d, 0x07, 0x7f, 0x6f];
    let bits = digit.map(|d| MAP[d as usize]).unwrap_or(0);
    let seg = |c: &mut Canvas, i: u8, r: R| c.fill(r, if bits & (1 << i) != 0 { on } else { off });
    seg(c, 0, R(x + 2, y + 0, 5, 1));
    seg(c, 1, R(x + 7, y + 1, 1, 5));
    seg(c, 2, R(x + 7, y + 7, 1, 5));
    seg(c, 3, R(x + 2, y + 12, 5, 1));
    seg(c, 4, R(x + 1, y + 7, 1, 5));
    seg(c, 5, R(x + 1, y + 1, 1, 5));
    seg(c, 6, R(x + 2, y + 6, 5, 1));
}

// ---- sheets -----------------------------------------------------------------------------------

fn title_bar(c: &mut Canvas, t: &Theme, r: R, text: &str, active: bool) {
    let (a, b, ink) = if active { (t.title_a, t.title_b, t.title_ink) } else { (lerp(t.title_a, t.frame, 0.7), lerp(t.title_b, t.frame, 0.7), lerp(t.title_ink, t.frame, 0.5)) };
    c.vgrad(r, a, b);
    c.texture(r, t.tex);
    c.bevel(r, lerp(a, [255, 255, 255], 0.35), shade(b, 0.6));
    let tw = Canvas::text_w(text);
    let tx = r.0 + (r.2 - tw) / 2;
    let hi = lerp(a, [255, 255, 255], 0.3);
    let lo = shade(b, 0.55);
    grooves(c, t, r.0 + 18, tx - 5, r.1 + 4, 3, hi, lo);
    grooves(c, t, tx + tw + 5, r.0 + r.2 - 36, r.1 + 4, 3, hi, lo);
    c.text(tx, r.1 + 5, text, ink);
}

fn main_bmp(t: &Theme) -> Canvas {
    let mut c = Canvas::new(275, 116, t.frame);
    frame_fill(&mut c, t, R(0, 0, 275, 116));
    c.bevel(R(0, 0, 275, 116), t.frame_hi, t.frame_lo);
    title_bar(&mut c, t, R(0, 0, 275, 14), "rustyamp", true);
    // display: clutter bar, state, time, visualizer
    sunken(&mut c, t, R(8, 20, 99, 47), t.lcd_bg);
    for y in (23..65).step_by(2) {
        for x in (20..105).step_by(2) {
            if hash(x, y) > 0.995 {
                c.px(x, y, t.lcd_dim);
            }
        }
    }
    // marquee + kbps / khz boxes
    sunken(&mut c, t, R(108, 23, 159, 13), t.lcd_bg);
    sunken(&mut c, t, R(108, 40, 22, 11), t.lcd_bg);
    c.text(133, 43, "kbps", t.label);
    sunken(&mut c, t, R(153, 40, 15, 11), t.lcd_bg);
    c.text(171, 43, "khz", t.label);
    // engraved rule above the seek bar and a small emblem
    c.hline(10, 266, 69, shade(t.frame, 0.7));
    c.hline(10, 266, 70, lerp(t.frame, t.frame_hi, 0.4));
    for i in 0..5 {
        let h = [5, 9, 12, 7, 10][i];
        let x = 246 + i as i32 * 4;
        c.fill(R(x, 104 - h, 3, h), lerp(t.lcd_fg, t.accent, i as f32 / 4.0));
    }
    c
}

fn titlebar_bmp(t: &Theme) -> Canvas {
    let mut c = Canvas::new(344, 87, t.frame);
    frame_fill(&mut c, t, R(0, 0, 344, 87));
    title_bar(&mut c, t, layout::main::TITLE_ACTIVE, "rustyamp", true);
    title_bar(&mut c, t, layout::main::TITLE_INACTIVE, "rustyamp", false);
    title_bar(&mut c, t, layout::main::SHADE_BG_ACTIVE, "", true);
    title_bar(&mut c, t, layout::main::SHADE_BG, "", false);
    // window buttons
    let icons: [(R, R, u8); 4] = [
        (layout::main::OPTIONS, layout::main::OPTIONS_DOWN, 0),
        (layout::main::MINIMIZE, layout::main::MINIMIZE_DOWN, 1),
        (layout::main::CLOSE, layout::main::CLOSE_DOWN, 2),
        (layout::main::SHADE, layout::main::SHADE_DOWN, 3),
    ];
    for (n, d, kind) in icons {
        for (r, pressed) in [(n, false), (d, true)] {
            button(&mut c, t, r, pressed);
            let o = if pressed { 1 } else { 0 };
            let (x, y) = (r.0 + o, r.1 + o);
            match kind {
                0 => c.fill(R(x + 3, y + 3, 3, 3), t.ink),
                1 => c.fill(R(x + 2, y + 6, 5, 1), t.ink),
                2 => {
                    for i in 0..5 {
                        c.px(x + 2 + i, y + 2 + i, t.ink);
                        c.px(x + 6 - i, y + 2 + i, t.ink);
                    }
                }
                _ => c.fill(R(x + 2, y + 2, 5, 2), t.ink),
            }
        }
    }
    // clutter bar (O A I D V)
    for (r, on) in [(layout::main::CLUTTER, true), (layout::main::CLUTTER_OFF, false)] {
        c.fill(r, shade(t.lcd_bg, 1.0));
        c.bevel(r, t.frame_lo, t.frame_hi);
        for (i, ch) in "oaidv".chars().enumerate() {
            c.text(r.0 + 2, r.1 + 3 + i as i32 * 8, &ch.to_string(), if on { t.lcd_dim } else { shade(t.lcd_dim, 0.6) });
        }
    }
    c
}

fn cbuttons_bmp(t: &Theme) -> Canvas {
    use layout::main::*;
    let mut c = Canvas::new(136, 36, t.frame);
    for (i, (n, d, _)) in [PREV, PLAY, PAUSE, STOP, NEXT, EJECT].into_iter().enumerate() {
        for (r, pressed) in [(n, false), (d, true)] {
            button(&mut c, t, r, pressed);
            let o = if pressed { 1.0 } else { 0.0 };
            let cx = r.0 as f32 + r.2 as f32 / 2.0 + o;
            let cy = r.1 as f32 + r.3 as f32 / 2.0 + o;
            let ink = if pressed { t.accent } else { t.ink };
            match i {
                0 => {
                    c.fill(R((cx - 6.0) as i32, (cy - 4.0) as i32, 2, 8), ink);
                    c.tri([(cx - 4.0, cy), (cx + 1.0, cy - 4.5), (cx + 1.0, cy + 4.5)], ink);
                    c.tri([(cx + 1.0, cy), (cx + 6.0, cy - 4.5), (cx + 6.0, cy + 4.5)], ink);
                }
                1 => c.tri([(cx - 3.5, cy - 5.0), (cx - 3.5, cy + 5.0), (cx + 5.0, cy)], ink),
                2 => {
                    c.fill(R((cx - 4.0) as i32, (cy - 4.0) as i32, 3, 9), ink);
                    c.fill(R((cx + 1.0) as i32, (cy - 4.0) as i32, 3, 9), ink);
                }
                3 => c.fill(R((cx - 4.0) as i32, (cy - 4.0) as i32, 8, 8), ink),
                4 => {
                    c.tri([(cx - 6.0, cy - 4.5), (cx - 6.0, cy + 4.5), (cx - 1.0, cy)], ink);
                    c.tri([(cx - 1.0, cy - 4.5), (cx - 1.0, cy + 4.5), (cx + 4.0, cy)], ink);
                    c.fill(R((cx + 4.0) as i32, (cy - 4.0) as i32, 2, 8), ink);
                }
                _ => {
                    c.tri([(cx - 5.0, cy + 1.0), (cx + 5.0, cy + 1.0), (cx, cy - 5.0)], ink);
                    c.fill(R((cx - 5.0) as i32, (cy + 3.0) as i32, 10, 2), ink);
                }
            }
        }
    }
    c
}

fn posbar_bmp(t: &Theme) -> Canvas {
    use layout::main::*;
    let mut c = Canvas::new(307, 10, t.frame);
    frame_fill(&mut c, t, R(0, 0, 307, 10));
    sunken(&mut c, t, R(0, 2, 248, 6), shade(t.lcd_bg, 1.0));
    c.hline(2, 246, 4, t.lcd_dim);
    c.hline(2, 246, 5, shade(t.lcd_dim, 0.7));
    for (r, pressed) in [(POS_THUMB, false), (POS_THUMB_DOWN, true)] {
        button(&mut c, t, r, pressed);
        let grip = if pressed { t.accent } else { lerp(t.ink, t.face, 0.3) };
        for i in 0..3 {
            c.vline(r.0 + 11 + i * 3, r.1 + 3, r.1 + 7, grip);
        }
    }
    c
}

fn volume_bmp(t: &Theme, balance: bool) -> Canvas {
    use layout::main::*;
    let mut c = Canvas::new(68, 433, t.frame);
    frame_fill(&mut c, t, R(0, 0, 68, 433));
    for i in 0..28 {
        let y = i * 15;
        let f = i as f32 / 27.0;
        if balance {
            let x0 = BAL_FRAME_X;
            let w = BAL_FRAME_W;
            sunken(&mut c, t, R(x0, y + 4, w, 5), t.lcd_bg);
            let half = ((w as f32 / 2.0 - 1.0) * f).round() as i32;
            let col = lerp(t.lcd_fg, t.accent, f);
            let mid = x0 + w / 2;
            c.fill(R(mid - half, y + 5, half * 2, 3), col);
            c.fill(R(mid, y + 5, 1, 3), t.lcd_fg);
        } else {
            sunken(&mut c, t, R(0, y + 4, 68, 5), t.lcd_bg);
            let w = (66.0 * f).round() as i32;
            for x in 0..w {
                c.vline(1 + x, y + 5, y + 8, lerp(t.lcd_fg, t.accent, x as f32 / 66.0));
            }
        }
    }
    for (r, pressed) in [(VOL_THUMB, false), (VOL_THUMB_DOWN, true)] {
        button(&mut c, t, r, pressed);
        c.vline(r.0 + 6, r.1 + 3, r.1 + 8, if pressed { t.accent } else { t.ink });
    }
    c
}

fn numbers_bmp(t: &Theme) -> Canvas {
    let mut c = Canvas::new(99, 13, t.lcd_bg);
    for d in 0..10u8 {
        seven_seg(&mut c, d as i32 * 9, 0, Some(d), t.lcd_fg, t.lcd_dim);
    }
    seven_seg(&mut c, 90, 0, None, t.lcd_fg, t.lcd_dim);
    c
}

fn text_bmp(t: &Theme) -> Canvas {
    let mut c = Canvas::new(155, 18, t.lcd_bg);
    let chars = "abcdefghijklmnopqrstuvwxyz\"@0123456789….:()-'!_+\\/[]^&%,=$#åöä?*";
    for ch in chars.chars() {
        let (row, col) = layout::glyph(ch);
        c.text(col * 5, row * 6, &ch.to_string(), t.lcd_fg);
    }
    c
}

fn monoster_bmp(t: &Theme) -> Canvas {
    use layout::main::*;
    let mut c = Canvas::new(56, 24, t.frame);
    frame_fill(&mut c, t, R(0, 0, 56, 24));
    for (r, label, on) in [(STEREO_ON, "stereo", true), (STEREO_OFF, "stereo", false), (MONO_ON, "mono", true), (MONO_OFF, "mono", false)] {
        let light_frame = t.frame.iter().map(|&v| v as u32).sum::<u32>() > 450;
        let lit = if light_frame { t.ink } else { t.lcd_fg };
        c.text_center(r, label, if on { lit } else { lerp(t.label, t.frame, 0.6) });
    }
    c
}

fn playpaus_bmp(t: &Theme) -> Canvas {
    let mut c = Canvas::new(42, 9, t.lcd_bg);
    c.tri([(2.0, 1.0), (2.0, 8.0), (8.0, 4.5)], t.lcd_fg);
    c.fill(R(11, 1, 2, 7), t.lcd_fg);
    c.fill(R(14, 1, 2, 7), t.lcd_fg);
    c.fill(R(20, 2, 5, 5), t.lcd_dim);
    c.fill(R(36, 1, 2, 7), t.lcd_dim);
    c.fill(R(39, 1, 2, 7), t.accent);
    c
}

fn shufrep_bmp(t: &Theme) -> Canvas {
    use layout::main::*;
    let mut c = Canvas::new(92, 85, t.frame);
    frame_fill(&mut c, t, R(0, 0, 92, 85));
    for (set, label) in [(REPEAT, "rep"), (SHUFFLE, "shuffle"), (EQ_BTN, "eq"), (PL_BTN, "pl")] {
        for (k, r) in set.iter().enumerate() {
            toggle(&mut c, t, *r, label, k == 1 || k == 3, k >= 2);
        }
    }
    c
}

fn eqmain_bmp(t: &Theme) -> Canvas {
    use layout::eq::*;
    let mut c = Canvas::new(275, 315, t.frame);
    frame_fill(&mut c, t, R(0, 0, 275, 315));
    // window background
    c.bevel(R(0, 0, 275, 116), t.frame_hi, t.frame_lo);
    title_bar(&mut c, t, R(0, 0, 275, 14), "equalizer", true);
    sunken(&mut c, t, R(16, 34, 24, 71), shade(t.frame, 0.8));
    sunken(&mut c, t, R(74, 34, 186, 71), shade(t.frame, 0.8));
    for (i, l) in ["+12", "0", "-12"].iter().enumerate() {
        c.text(44 + (15 - Canvas::text_w(l)), 39 + i as i32 * 28, l, t.label);
    }
    for (i, l) in ["60", "170", "310", "600", "1k", "3k", "6k", "12k", "14k", "16k"].iter().enumerate() {
        let (x, _) = band_at(i);
        c.text(x + 7 - Canvas::text_w(l) / 2, 107, l, t.label);
    }
    c.text(21 + 7 - Canvas::text_w("pre") / 2, 107, "pre", t.label);
    // buttons (four states each)
    for (set, label) in [(ON, "on"), (AUTO, "auto")] {
        for (k, r) in set.iter().enumerate() {
            toggle(&mut c, t, *r, label, k >= 2, k == 1 || k == 3);
        }
    }
    for (r, pressed) in [(CLOSE, false), (CLOSE_DOWN, true)] {
        button(&mut c, t, r, pressed);
        let o = if pressed { 1 } else { 0 };
        for i in 0..5 {
            c.px(r.0 + 2 + i + o, r.1 + 2 + i + o, t.ink);
            c.px(r.0 + 6 - i + o, r.1 + 2 + i + o, t.ink);
        }
    }
    title_bar(&mut c, t, TITLE_ACTIVE, "equalizer", true);
    title_bar(&mut c, t, TITLE_INACTIVE, "equalizer", false);
    for (r, pressed) in [(THUMB, false), (THUMB_DOWN, true)] {
        button(&mut c, t, r, pressed);
        c.hline(r.0 + 2, r.0 + 9, r.1 + 5, if pressed { t.accent } else { t.ink });
    }
    for n in 0..28 {
        let r = slider_frame(n);
        c.fill(r, shade(t.frame, 0.8));
        let f = n as f32 / 27.0;
        let track = R(r.0 + 5, r.1 + 1, 4, 61);
        c.fill(track, t.lcd_bg);
        c.bevel(track, t.frame_lo, t.frame_hi);
        // lit from the 0 dB line towards the gain
        let mid = r.1 + 31;
        let lvl = r.1 + 56 - (f * 50.0).round() as i32;
        let (a, b) = if lvl < mid { (lvl, mid) } else { (mid, lvl + 1) };
        let col = lerp(t.lcd_fg, t.accent, (f - 0.5).abs() * 2.0);
        c.fill(R(r.0 + 6, a, 2, b - a), col);
    }
    for (r, pressed) in [(PRESETS, false), (PRESETS_DOWN, true)] {
        button(&mut c, t, r, pressed);
        let o = if pressed { 1 } else { 0 };
        c.text_center(R(r.0 + o, r.1 + o, r.2, r.3), "presets", t.ink);
    }
    // graph
    c.fill(GRAPH_BG, t.lcd_bg);
    c.bevel(GRAPH_BG, t.frame_lo, t.frame_hi);
    for x in (2..112).step_by(3) {
        c.px(GRAPH_BG.0 + x, GRAPH_BG.1 + 9, t.lcd_dim);
    }
    for y in 0..19 {
        let f = (y as f32 - 9.0).abs() / 9.0;
        c.px(GRAPH_COLORS.0, GRAPH_COLORS.1 + y, lerp(t.lcd_fg, t.accent, f));
    }
    c.fill(PREAMP_LINE, lerp(t.lcd_dim, t.lcd_fg, 0.4));
    c
}

fn pledit_bmp(t: &Theme) -> Canvas {
    use layout::pl::*;
    let mut c = Canvas::new(280, 186, t.frame);
    frame_fill(&mut c, t, R(0, 0, 280, 186));
    for active in [true, false] {
        let dy = if active { 0 } else { 21 };
        let (a, b) = if active { (t.title_a, t.title_b) } else { (lerp(t.title_a, t.frame, 0.7), lerp(t.title_b, t.frame, 0.7)) };
        let hi = lerp(a, [255, 255, 255], 0.3);
        let lo = shade(b, 0.55);
        for r in [TOP_LEFT, TITLE, TOP_TILE, TOP_RIGHT] {
            let r = R(r.0, r.1 + dy, r.2, r.3);
            frame_flat(&mut c, t, r);
            c.vgrad(R(r.0, r.1 + 3, r.2, 12), a, b);
            c.texture(R(r.0, r.1 + 3, r.2, 12), t.tex);
            c.hline(r.0, r.0 + r.2, r.1 + 3, hi);
            c.hline(r.0, r.0 + r.2, r.1 + 14, lo);
        }
        grooves(&mut c, t, TOP_LEFT.0 + 6, TOP_LEFT.0 + 25, dy + 6, 3, hi, lo);
        grooves(&mut c, t, TOP_TILE.0, TOP_TILE.0 + 25, dy + 6, 3, hi, lo);
        grooves(&mut c, t, TOP_RIGHT.0, TOP_RIGHT.0 + 12, dy + 6, 3, hi, lo);
        let tw = Canvas::text_w("playlist");
        let tx = TITLE.0 + (TITLE.2 - tw) / 2;
        grooves(&mut c, t, TITLE.0, tx - 5, dy + 6, 3, hi, lo);
        grooves(&mut c, t, tx + tw + 5, TITLE.0 + TITLE.2, dy + 6, 3, hi, lo);
        c.text_center(R(TITLE.0, dy + 3, TITLE.2, 12), "playlist", if active { t.title_ink } else { lerp(t.title_ink, t.frame, 0.5) });
        // close box in the top-right piece
        let cb = R(TOP_RIGHT.0 + 14, dy + 4, 9, 9);
        button(&mut c, t, cb, false);
        for i in 0..5 {
            c.px(cb.0 + 2 + i, cb.1 + 2 + i, t.ink);
            c.px(cb.0 + 6 - i, cb.1 + 2 + i, t.ink);
        }
        c.vline(TOP_LEFT.0, dy, dy + 20, t.frame_hi);
    }
    // side tiles
    frame_flat(&mut c, t, LEFT_TILE);
    c.vline(LEFT_TILE.0, LEFT_TILE.1, LEFT_TILE.1 + LEFT_TILE.3, t.frame_hi);
    c.vline(LEFT_TILE.0 + 11, LEFT_TILE.1, LEFT_TILE.1 + LEFT_TILE.3, t.frame_lo);
    frame_flat(&mut c, t, RIGHT_TILE);
    c.vline(RIGHT_TILE.0, RIGHT_TILE.1, RIGHT_TILE.1 + RIGHT_TILE.3, t.frame_hi);
    c.fill(R(RIGHT_TILE.0 + 5, RIGHT_TILE.1, 8, RIGHT_TILE.3), shade(t.frame, 0.65));
    c.vline(RIGHT_TILE.0 + 19, RIGHT_TILE.1, RIGHT_TILE.1 + RIGHT_TILE.3, t.frame_lo);
    for (r, pressed) in [(SCROLL, false), (SCROLL_DOWN, true)] {
        button(&mut c, t, r, pressed);
        for i in 0..3 {
            c.hline(r.0 + 2, r.0 + 6, r.1 + 7 + i * 2, if pressed { t.accent } else { lerp(t.ink, t.face, 0.3) });
        }
    }
    // bottom pieces
    for r in [BOTTOM_LEFT, BOTTOM_RIGHT, BOTTOM_TILE] {
        frame_flat(&mut c, t, r);
        c.hline(r.0, r.0 + r.2, r.1, t.frame_lo);
        c.hline(r.0, r.0 + r.2, r.1 + r.3 - 1, t.frame_lo);
    }
    c.vline(BOTTOM_LEFT.0, BOTTOM_LEFT.1, BOTTOM_LEFT.1 + BOTTOM_LEFT.3, t.frame_hi);
    c.vline(BOTTOM_RIGHT.0 + BOTTOM_RIGHT.2 - 1, BOTTOM_RIGHT.1, BOTTOM_RIGHT.1 + BOTTOM_RIGHT.3, t.frame_lo);
    for (b, label) in [(BTN_ADD, "add"), (BTN_REM, "rem"), (BTN_SEL, "sel"), (BTN_MISC, "misc")] {
        let r = R(BOTTOM_LEFT.0 + b.0, BOTTOM_LEFT.1 + b.1, b.2, b.3);
        button(&mut c, t, r, false);
        c.text_center(r, label, t.ink);
    }
    // engraving + resize grip on the right
    let br = BOTTOM_RIGHT;
    sunken(&mut c, t, R(br.0 + 6, br.1 + 8, 86, 10), t.lcd_bg);
    c.text(br.0 + 10, br.1 + 24, "rustyamp", lerp(t.label, t.frame, 0.4));
    for i in 0..4 {
        for j in 0..=i {
            c.px(br.0 + br.2 - 4 - (i - j) * 2, br.1 + br.3 - 10 + i * 2, t.frame_hi);
        }
    }
    c
}

fn viscolor(t: &Theme) -> String {
    let mut lines = Vec::new();
    let push = |lines: &mut Vec<String>, c: C, what: &str| lines.push(format!("{},{},{}, // {what}", c[0], c[1], c[2]));
    push(&mut lines, t.lcd_bg, "background");
    push(&mut lines, lerp(t.lcd_bg, t.lcd_dim, 0.8), "dots");
    for i in 0..16 {
        let f = i as f32 / 15.0;
        let c = if f < 0.35 { lerp(t.accent, lerp(t.accent, t.lcd_fg, 0.5), f / 0.35) } else { lerp(lerp(t.accent, t.lcd_fg, 0.5), shade(t.lcd_fg, 0.75), (f - 0.35) / 0.65) };
        push(&mut lines, c, &format!("spectrum {}", i + 1));
    }
    for i in 0..5 {
        push(&mut lines, lerp(lerp(t.lcd_fg, [255, 255, 255], 0.4), shade(t.lcd_fg, 0.6), i as f32 / 4.0), &format!("oscilloscope {}", i + 1));
    }
    push(&mut lines, lerp(t.lcd_fg, [255, 255, 255], 0.5), "peaks");
    lines.join("\r\n") + "\r\n"
}

fn hex(c: C) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

fn pledit_txt(t: &Theme) -> String {
    format!(
        "[Text]\r\nNormal={}\r\nCurrent={}\r\nNormalBG={}\r\nSelectedBG={}\r\nFont=Arial\r\n",
        hex(t.lcd_fg),
        hex(lerp(t.lcd_fg, [255, 255, 255], 0.75)),
        hex(t.lcd_bg),
        hex(lerp(t.lcd_bg, t.accent, 0.35))
    )
}

fn write_skin(t: &Theme, dir: &std::path::Path) {
    let sheets: Vec<(&str, Canvas)> = vec![
        ("main", main_bmp(t)),
        ("titlebar", titlebar_bmp(t)),
        ("cbuttons", cbuttons_bmp(t)),
        ("posbar", posbar_bmp(t)),
        ("volume", volume_bmp(t, false)),
        ("balance", volume_bmp(t, true)),
        ("numbers", numbers_bmp(t)),
        ("text", text_bmp(t)),
        ("monoster", monoster_bmp(t)),
        ("playpaus", playpaus_bmp(t)),
        ("shufrep", shufrep_bmp(t)),
        ("eqmain", eqmain_bmp(t)),
        ("pledit", pledit_bmp(t)),
    ];
    for (name, c) in &sheets {
        let want = layout::SHEETS.iter().find(|s| s.0 == *name).unwrap();
        assert_eq!((c.img.width() as i32, c.img.height() as i32), (want.1, want.2), "{name}");
    }
    let path = dir.join(format!("{}.wsz", t.name));
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::from_date_and_time(2026, 1, 1, 0, 0, 0).unwrap());
    for (name, c) in &sheets {
        zip.start_file(format!("{}.bmp", name.to_uppercase()), opts).unwrap();
        zip.write_all(&c.bmp()).unwrap();
    }
    zip.start_file("VISCOLOR.TXT", opts).unwrap();
    zip.write_all(viscolor(t).as_bytes()).unwrap();
    zip.start_file("PLEDIT.TXT", opts).unwrap();
    zip.write_all(pledit_txt(t).as_bytes()).unwrap();
    zip.start_file("readme.txt", opts).unwrap();
    zip.write_all(format!("{}\r\nAn original classic skin made for RustyAmp. MIT license.\r\n", t.name).as_bytes()).unwrap();
    zip.finish().unwrap();
    println!("wrote {}", path.display());
}

// ---- app icon ---------------------------------------------------------------------------------

fn icon(size: u32) -> RgbaImage {
    let s = size as f32;
    let mut img = RgbaImage::new(size, size);
    let radius = s * 0.2;
    let margin = s * 0.06;
    let bars = [0.42, 0.7, 0.92, 0.58, 0.8, 0.5, 0.66];
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // rounded square with 1px antialiasing
            let qx = (fx - s / 2.0).abs() - (s / 2.0 - margin - radius);
            let qy = (fy - s / 2.0).abs() - (s / 2.0 - margin - radius);
            let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius;
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let t = (fy - margin) / (s - 2.0 * margin);
            let mut c = lerp([0x2a, 0x32, 0x48], [0x0c, 0x0e, 0x16], t);
            // spectrum bars
            let inner0 = margin + s * 0.14;
            let inner1 = s - margin - s * 0.14;
            let bw = (inner1 - inner0) / bars.len() as f32;
            if fx > inner0 && fx < inner1 {
                let i = ((fx - inner0) / bw) as usize;
                let local = (fx - inner0) - i as f32 * bw;
                let top = inner1 - bars[i] * (inner1 - inner0);
                if local > bw * 0.14 && local < bw * 0.86 && fy > top && fy < inner1 {
                    let f = (inner1 - fy) / (inner1 - inner0);
                    c = lerp([0x4c, 0xe0, 0xff], [0xff, 0x9a, 0x3c], f * 1.1);
                    if ((fy - top) as i32 / ((s / 64.0).max(1.0) as i32 * 2)) % 2 == 1 && size >= 64 {
                        c = shade(c, 0.82);
                    }
                }
                if local > bw * 0.14 && local < bw * 0.86 && fy > top - s * 0.035 && fy <= top - s * 0.015 {
                    c = [0xf0, 0xf4, 0xff];
                }
            }
            img.put_pixel(x, y, image::Rgba([c[0], c[1], c[2], (cover * 255.0) as u8]));
        }
    }
    img
}

fn png(img: &RgbaImage) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

fn write_icons(dir: &std::path::Path) {
    let big = icon(1024);
    std::fs::write(dir.join("icon.png"), png(&icon(512))).unwrap();
    std::fs::write(dir.join("icon-256.png"), png(&icon(256))).unwrap();
    // ICO with PNG-compressed entries (Windows Vista and later)
    let sizes = [16u32, 32, 48, 256];
    let pngs: Vec<Vec<u8>> = sizes.iter().map(|&s| png(&icon(s))).collect();
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (s, p) in sizes.iter().zip(&pngs) {
        let b = if *s >= 256 { 0 } else { *s as u8 };
        ico.extend([b, b, 0, 0, 1, 0, 32, 0]);
        ico.extend((p.len() as u32).to_le_bytes());
        ico.extend(offset.to_le_bytes());
        offset += p.len() as u32;
    }
    for p in &pngs {
        ico.extend(p);
    }
    std::fs::write(dir.join("icon.ico"), ico).unwrap();
    // ICNS with PNG entries
    let mut body = Vec::new();
    for (tag, s) in [(b"ic07", 128u32), (b"ic08", 256), (b"ic09", 512), (b"ic10", 1024)] {
        let p = if s == 1024 { png(&big) } else { png(&icon(s)) };
        body.extend(tag);
        body.extend((p.len() as u32 + 8).to_be_bytes());
        body.extend(p);
    }
    let mut icns = b"icns".to_vec();
    icns.extend((body.len() as u32 + 8).to_be_bytes());
    icns.extend(body);
    std::fs::write(dir.join("icon.icns"), icns).unwrap();
    println!("wrote icons to {}", dir.display());
}

// ---- contrast check (WCAG 2.x) ------------------------------------------------------------------

fn luminance(c: C) -> f32 {
    let lin = |v: u8| {
        let s = v as f32 / 255.0;
        if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

fn contrast(a: C, b: C) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Every active text colour against the backgrounds it's drawn on (inactive and "off" states are
/// exempt under WCAG 1.4.3). Returns (what, ratio) for each pair.
fn contrast_pairs(t: &Theme) -> Vec<(&'static str, f32)> {
    let frame_top = lerp(t.frame, t.frame_hi, 0.18);
    let frame_bot = shade(t.frame, 0.9);
    let btn_top = lerp(t.face, t.frame_hi, 0.25);
    let btn_bot = shade(t.face, 0.88);
    let light_frame = t.frame.iter().map(|&v| v as u32).sum::<u32>() > 450;
    let mono_lit = if light_frame { t.ink } else { t.lcd_fg };
    let current = lerp(t.lcd_fg, [255, 255, 255], 0.75);
    let selected = lerp(t.lcd_bg, t.accent, 0.35);
    let worst = |fg: C, bgs: &[C]| bgs.iter().map(|&b| contrast(fg, b)).fold(f32::MAX, f32::min);
    vec![
        ("labels (kbps, EQ bands) on frame", worst(t.label, &[frame_top, frame_bot])),
        ("button text on button", worst(t.ink, &[btn_top, btn_bot])),
        ("display text (title, time, playlist)", worst(t.lcd_fg, &[t.lcd_bg])),
        ("playlist current row", worst(current, &[t.lcd_bg])),
        ("playlist selected row", worst(t.lcd_fg, &[selected]).min(worst(current, &[selected]))),
        ("stereo/mono lit on frame", worst(mono_lit, &[frame_top, frame_bot])),
        ("title bar text", worst(t.title_ink, &[t.title_a, t.title_b])),
    ]
}

fn main() {
    if std::env::args().any(|a| a == "--contrast") {
        let mut ok = true;
        for t in THEMES {
            println!("{}", t.name);
            for (what, r) in contrast_pairs(t) {
                let pass = r >= 4.5;
                ok &= pass;
                println!("  {:5.2}:1 {} {}", r, if pass { "ok  " } else { "FAIL" }, what);
            }
        }
        std::process::exit(if ok { 0 } else { 1 });
    }
    for t in THEMES {
        let bad: Vec<_> = contrast_pairs(t).into_iter().filter(|(_, r)| *r < 4.5).collect();
        assert!(bad.is_empty(), "{}: text below 4.5:1 contrast: {:?}", t.name, bad);
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let skins = root.join("skins");
    std::fs::create_dir_all(&skins).unwrap();
    for t in THEMES {
        write_skin(t, &skins);
    }
    write_icons(&root);
}
