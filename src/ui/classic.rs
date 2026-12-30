//! Classic skin mode: the main, equalizer and playlist windows drawn pixel-for-pixel from a
//! `.wsz` skin's sprite sheets, scaled up with nearest-neighbour filtering.

use super::{a11y, Action, App};
use crate::audio::dsp::eq_presets;
use crate::core::{Core, PlayState, Repeat};
use crate::skin::layout::{self, eq as leq, main as lm, pl as lpl, R};
use crate::skin::Skin;
use crate::util::fmt_time;
use crate::viz::{SPECTRUM_BANDS, WAVE_LEN};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Response, Sense, TextureHandle, TextureOptions, Ui};
use std::collections::HashMap;

pub struct ClassicSkin {
    tex: HashMap<String, (TextureHandle, [f32; 2])>,
    vis: [Color32; 24],
    graph: Vec<Color32>,
    pl_normal: Color32,
    pl_current: Color32,
    pl_bg: Color32,
    pl_sel: Color32,
}

/// WCAG relative luminance.
fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let s = v as f32 / 255.0;
        if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// WCAG contrast ratio, 1..21.
pub(super) fn contrast(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// `fg`, moved toward white or black (whichever side of `bg` has more room) just far enough to
/// reach 4.5:1 against `bg`.
pub(super) fn readable(fg: Color32, bg: Color32) -> Color32 {
    if contrast(fg, bg) >= 4.5 {
        return fg;
    }
    let to = if contrast(Color32::WHITE, bg) >= contrast(Color32::BLACK, bg) { Color32::WHITE } else { Color32::BLACK };
    for k in 1..=20 {
        let c = fg.lerp_to_gamma(to, k as f32 / 20.0);
        if contrast(c, bg) >= 4.5 {
            return c;
        }
    }
    to
}

fn c3(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

impl ClassicSkin {
    pub fn new(ctx: &egui::Context, skin: &Skin) -> Self {
        let mut tex = HashMap::new();
        for (name, sh) in &skin.sheets {
            let img = egui::ColorImage::from_rgba_unmultiplied([sh.w as usize, sh.h as usize], &sh.rgba);
            let h = ctx.load_texture(format!("skin-{}-{name}", skin.name), img, TextureOptions::NEAREST);
            tex.insert(name.clone(), (h, [sh.w as f32, sh.h as f32]));
        }
        // The EQ graph's line colour comes from a 1-pixel column of eqmain.bmp, one colour per row.
        let mut graph = Vec::new();
        if let Some(sh) = skin.sheets.get("eqmain") {
            let g = leq::GRAPH_COLORS;
            for y in 0..g.3 {
                let (x, y) = (g.0 as u32, (g.1 + y) as u32);
                if x < sh.w && y < sh.h {
                    let i = ((y * sh.w + x) * 4) as usize;
                    graph.push(Color32::from_rgb(sh.rgba[i], sh.rgba[i + 1], sh.rgba[i + 2]));
                }
            }
        }
        if graph.len() < 19 {
            graph = vec![c3(skin.viscolor[12]); 19];
        }
        let p = skin.pledit;
        ClassicSkin {
            tex,
            vis: skin.viscolor.map(c3),
            graph,
            pl_normal: c3(p.normal),
            pl_current: c3(p.current),
            pl_bg: c3(p.normal_bg),
            pl_sel: c3(p.selected_bg),
        }
    }
}

/// Maps skin pixels to screen points for one window.
#[derive(Clone, Copy)]
struct View {
    origin: Pos2,
    s: f32,
}

impl View {
    fn rect(&self, r: R) -> Rect {
        Rect::from_min_size(self.origin + vec2(r.0 as f32 * self.s, r.1 as f32 * self.s), vec2(r.2 as f32 * self.s, r.3 as f32 * self.s))
    }
    fn to_skin(&self, p: Pos2) -> (f32, f32) {
        ((p.x - self.origin.x) / self.s, (p.y - self.origin.y) / self.s)
    }
}

impl ClassicSkin {
    /// Draw `src` from `sheet` with its top-left at skin pixel (x, y), at its own size.
    fn sprite(&self, p: &Painter, v: View, sheet: &str, src: R, x: i32, y: i32) {
        self.sprite_to(p, v, sheet, src, R(x, y, src.2, src.3));
    }

    /// Draw `src` into `dst` (both in pixels); the source is clipped to the sheet, so skins
    /// with smaller sheets than usual simply show less.
    fn sprite_to(&self, p: &Painter, v: View, sheet: &str, src: R, dst: R) {
        let Some((t, [w, h])) = self.tex.get(sheet) else { return };
        let (sw, sh) = ((src.2 as f32).min(*w - src.0 as f32), (src.3 as f32).min(*h - src.1 as f32));
        if sw <= 0.0 || sh <= 0.0 {
            return;
        }
        let fx = sw / src.2 as f32;
        let fy = sh / src.3 as f32;
        let uv = Rect::from_min_size(pos2(src.0 as f32 / w, src.1 as f32 / h), vec2(sw / w, sh / h));
        let d = v.rect(dst);
        let d = Rect::from_min_size(d.min, vec2(d.width() * fx, d.height() * fy));
        p.image(t.id(), d, uv, Color32::WHITE);
    }

    /// Text from text.bmp, starting at skin pixel (x, y), clipped to `clip`.
    fn text(&self, p: &Painter, v: View, x: f32, y: i32, s: &str, clip: R) {
        let p = p.with_clip_rect(v.rect(clip));
        let Some((t, [w, h])) = self.tex.get("text") else { return };
        let mut cx = x;
        for ch in s.chars() {
            if cx > (clip.0 + clip.2) as f32 {
                break;
            }
            if cx + 5.0 >= clip.0 as f32 {
                let (row, col) = layout::glyph(ch);
                let uv = Rect::from_min_size(pos2(col as f32 * 5.0 / w, row as f32 * 6.0 / h), vec2(5.0 / w, 6.0 / h));
                let d = Rect::from_min_size(v.origin + vec2(cx * v.s, y as f32 * v.s), vec2(5.0 * v.s, 6.0 * v.s));
                p.image(t.id(), d, uv, Color32::WHITE);
            }
            cx += 5.0;
        }
    }
}

/// Which of the four states (normal, pressed, on, on+pressed) a toggle shows.
fn state4(on: bool, pressed: bool) -> usize {
    match (on, pressed) {
        (false, false) => 0,
        (false, true) => 1,
        (true, false) => 2,
        (true, true) => 3,
    }
}

impl App {
    fn hit(ui: &mut Ui, v: View, r: R, id: &str) -> Response {
        // Window backgrounds take clicks and drags (menus, moving) but aren't Tab stops.
        let bg = matches!(id, "main" | "eqwin" | "plwin");
        let sense = if bg { Sense::CLICK | Sense::DRAG } else { Sense::click_and_drag() };
        let resp = ui.interact(v.rect(r), ui.id().with("classic").with(id), sense);
        // The same names as the native look; toggles and sliders add their state where drawn.
        let name = match id {
            "opt" => "Options menu",
            "min" => "Minimize",
            "shade" => "Native look",
            "close" => "Quit",
            "prev" => "Previous track",
            "play" => "Play",
            "pause" => "Pause",
            "stop" => "Stop",
            "next" => "Next track",
            "eject" => "Open files",
            "eqclose" => "Hide equalizer",
            "eqpresets" => "Equalizer presets",
            "plclose" => "Hide playlist",
            "pladd" => "Add files or a folder",
            "plrem" => "Remove",
            "plsel" => "Select",
            "plmisc" => "Sort and save",
            _ => "",
        };
        if !name.is_empty() {
            a11y::button(&resp, name);
        }
        resp
    }

    /// Pick the largest of 2x / 1.5x / 1x at which the visible windows fit.
    /// Largest skin scale that fits the height and leaves most of the width (≥ 58%) for the
    /// views next to it, which matters on phones.
    pub(super) fn classic_scale(&self, avail_h: f32, screen_w: f32) -> f32 {
        let need = 116.0 + if self.show_eq { 116.0 } else { 0.0 } + if self.show_pl { 90.0 } else { 0.0 };
        [2.0, 1.75, 1.5, 1.25, 1.0]
            .into_iter()
            .find(|s| need * s <= avail_h && 275.0 * s + 12.0 <= screen_w * 0.42)
            .unwrap_or(1.0)
    }

    pub(super) fn classic_panel(&mut self, ui: &mut Ui, core: &mut Core, dt: f32) {
        let Some(sk) = self.classic.take() else { return };
        let full = ui.available_rect_before_wrap();
        let s = self.classic_scale(full.height(), ui.ctx().screen_rect().width());
        let mut y = full.top();
        let x = full.left();
        let mv = View { origin: pos2(x, y), s };
        self.classic_main(ui, core, &sk, mv, dt);
        y += 116.0 * s;
        if self.show_eq {
            self.classic_eq(ui, core, &sk, View { origin: pos2(x, y), s });
            y += 116.0 * s;
        }
        if self.show_pl {
            let rows = ((full.bottom() - y) / s).floor() as i32;
            if rows >= 58 {
                self.classic_playlist(ui, core, &sk, View { origin: pos2(x, y), s }, rows);
            }
        }
        ui.allocate_rect(full, Sense::hover());
        self.classic = Some(sk);
    }

    fn skin_menu(&mut self, ui: &mut Ui, core: &mut Core) {
        ui.label(egui::RichText::new("Skin").strong());
        if ui.button("RustyAmp (native look)").clicked() {
            let _ = core.execute("skin", &serde_json::json!({"name": "native"}));
            ui.close();
        }
        ui.separator();
        for e in crate::skin::list() {
            let cur = core.skin.as_deref() == Some(e.name.as_str());
            if ui.selectable_label(cur, &e.name).clicked() {
                if let Err(err) = core.execute("skin", &serde_json::json!({"name": e.name})) {
                    self.toast(format!("Skin failed: {err}"));
                }
                ui.close();
            }
        }
        ui.separator();
        if ui
            .checkbox(&mut core.classic_readable, "Readable text")
            .on_hover_text("Show the song title in the regular font, and raise the skin's text colours to at least 4.5:1 contrast")
            .changed()
        {
            core.save_settings();
        }
        if ui.button("Skins…").clicked() {
            self.show_skins = true;
            ui.close();
        }
    }

    fn classic_main(&mut self, ui: &mut Ui, core: &mut Core, sk: &ClassicSkin, v: View, dt: f32) {
        let p = ui.painter().clone();
        let info = core.engine.info();
        let pos = core.engine.position();
        let dur = info.duration.unwrap_or(0.0);
        let active = core.state != PlayState::Stopped;

        let bg = Self::hit(ui, v, R(0, 0, 275, 116), "main");
        bg.context_menu(|ui| self.skin_menu(ui, core));
        sk.sprite(&p, v, "main", lm::BG, 0, 0);
        sk.sprite(&p, v, "titlebar", lm::TITLE_ACTIVE, 0, 0);

        // title bar buttons
        let opt = Self::hit(ui, v, lm::OPTIONS.at(lm::AT_OPTIONS.0, lm::AT_OPTIONS.1), "opt");
        sk.sprite(&p, v, "titlebar", if opt.is_pointer_button_down_on() { lm::OPTIONS_DOWN } else { lm::OPTIONS }, lm::AT_OPTIONS.0, lm::AT_OPTIONS.1);
        egui::Popup::menu(&opt).show(|ui| self.skin_menu(ui, core));
        let min = Self::hit(ui, v, lm::MINIMIZE.at(lm::AT_MINIMIZE.0, lm::AT_MINIMIZE.1), "min").on_hover_text("Minimize");
        sk.sprite(&p, v, "titlebar", if min.is_pointer_button_down_on() { lm::MINIMIZE_DOWN } else { lm::MINIMIZE }, lm::AT_MINIMIZE.0, lm::AT_MINIMIZE.1);
        if min.clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        let shade = Self::hit(ui, v, lm::SHADE.at(lm::AT_SHADE.0, lm::AT_SHADE.1), "shade").on_hover_text("Native look");
        sk.sprite(&p, v, "titlebar", if shade.is_pointer_button_down_on() { lm::SHADE_DOWN } else { lm::SHADE }, lm::AT_SHADE.0, lm::AT_SHADE.1);
        if shade.clicked() {
            let _ = core.execute("skin", &serde_json::json!({"name": "native"}));
        }
        let close = Self::hit(ui, v, lm::CLOSE.at(lm::AT_CLOSE.0, lm::AT_CLOSE.1), "close").on_hover_text("Quit");
        sk.sprite(&p, v, "titlebar", if close.is_pointer_button_down_on() { lm::CLOSE_DOWN } else { lm::CLOSE }, lm::AT_CLOSE.0, lm::AT_CLOSE.1);
        if close.clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        sk.sprite(&p, v, "titlebar", lm::CLUTTER, lm::AT_CLUTTER.0, lm::AT_CLUTTER.1);

        // play state + time
        let state = match core.state {
            PlayState::Playing => lm::PLAYING,
            PlayState::Paused => lm::PAUSED,
            PlayState::Stopped => lm::STOPPED,
        };
        sk.sprite(&p, v, "playpaus", state, lm::AT_STATE.0, lm::AT_STATE.1);
        if core.state == PlayState::Playing {
            sk.sprite(&p, v, "playpaus", lm::WORKING, lm::AT_WORK.0, lm::AT_WORK.1);
        }
        let blink_off = core.state == PlayState::Paused && (self.analyzer.a.time * 2.0) as i64 % 2 == 0;
        if active && !blink_off {
            let shown = if self.remaining && dur > 0.0 { (dur - pos).max(0.0) } else { pos };
            let secs = shown as u64;
            let m = (secs / 60).min(99);
            let digits = [m / 10, m % 10, (secs % 60) / 10, secs % 10];
            for (i, d) in digits.iter().enumerate() {
                sk.sprite(&p, v, "numbers", R(*d as i32 * lm::DIGIT_W, 0, lm::DIGIT_W, lm::DIGIT_H), lm::AT_DIGITS[i], lm::DIGITS_Y);
            }
            if self.remaining {
                sk.sprite(&p, v, "numbers", R(20, 6, 5, 1), lm::AT_MINUS.0, lm::AT_MINUS.1);
            }
        }
        let tr = Self::hit(ui, v, lm::AT_TIME, "time");
        a11y::button(&tr, &if active {
            format!("{} {} of {}; press to show {}", if self.remaining { "Remaining" } else { "Elapsed" }, fmt_time(if self.remaining { (dur - pos).max(0.0) } else { pos }), fmt_time(dur), if self.remaining { "elapsed" } else { "remaining" })
        } else {
            "Time, stopped".to_string()
        });
        if tr.on_hover_text("Elapsed / remaining").clicked() {
            self.remaining = !self.remaining;
        }

        // visualizer
        self.classic_vis(&p, sk, v, core.viz.mini_mode(), dt);
        let visr = Self::hit(ui, v, lm::AT_VIS, "vis");
        a11y::button(&visr, match core.viz.mini_mode() { 0 => "Spectrum display; press to change", 1 => "Oscilloscope display; press to change", _ => "Display off; press to change" });
        if visr.on_hover_text("Click to change display").clicked() {
            core.viz.mini_mode = (core.viz.mini_mode + 1) % 3;
        }

        // marquee
        let err = core.engine.error();
        let title = match (&err, core.current.and_then(|c| core.playlist.get(c))) {
            (Some(e), _) => format!("error: {e}"),
            (None, Some(e)) => format!(
                "{}. {}{}",
                core.current.unwrap_or(0) + 1,
                e.display(),
                if dur > 0.0 { format!(" ({})", fmt_time(dur)) } else { String::new() }
            ),
            (None, None) => "RustyAmp - drop files here".to_string(),
        };
        let mr = lm::AT_MARQUEE;
        let text_w = title.chars().count() as f32 * 5.0;
        if core.classic_readable {
            // Regular font on the skin's playlist colours (contrast-checked), over the display.
            let box_r = v.rect(R(mr.0 - 1, mr.1 - 3, mr.2 + 2, 12));
            let col = readable(sk.pl_normal, sk.pl_bg);
            p.rect_filled(box_r, 0.0, sk.pl_bg);
            let clip = p.with_clip_rect(box_r);
            let font = FontId::proportional(9.0 * v.s);
            let g = p.layout_no_wrap(title.clone(), font.clone(), col);
            let gw = g.size().x;
            if gw > box_r.width() - 2.0 {
                let gap = 30.0 * v.s;
                self.marquee = (self.marquee + dt * 28.0 * v.s) % (gw + gap);
                for dx in [0.0, gw + gap] {
                    clip.text(pos2(box_r.left() + 1.0 - self.marquee + dx, box_r.center().y), Align2::LEFT_CENTER, &title, font.clone(), col);
                }
            } else {
                self.marquee = 0.0;
                clip.galley(pos2(box_r.left() + 1.0, box_r.center().y - g.size().y / 2.0), g, col);
            }
        } else if text_w > mr.2 as f32 {
            let looped = format!("{title}  ***  ");
            let lw = looped.chars().count() as f32 * 5.0;
            self.marquee = (self.marquee + dt * 28.0) % lw;
            let off = self.marquee.floor();
            sk.text(&p, v, mr.0 as f32 - off, mr.1, &looped, mr);
            sk.text(&p, v, mr.0 as f32 - off + lw, mr.1, &looped, mr);
        } else {
            self.marquee = 0.0;
            sk.text(&p, v, mr.0 as f32, mr.1, &title, mr);
        }

        // kbps / khz / mono / stereo
        if active {
            let kbps = if info.bitrate_kbps > 0 { format!("{:>3}", info.bitrate_kbps.min(999)) } else { String::new() };
            sk.text(&p, v, lm::AT_KBPS.0 as f32, lm::AT_KBPS.1, &kbps, R(lm::AT_KBPS.0, lm::AT_KBPS.1, 15, 6));
            let khz = if info.sample_rate > 0 { format!("{:>2}", (info.sample_rate / 1000).min(99)) } else { String::new() };
            sk.text(&p, v, lm::AT_KHZ.0 as f32, lm::AT_KHZ.1, &khz, R(lm::AT_KHZ.0, lm::AT_KHZ.1, 10, 6));
        }
        let mono = active && info.channels == 1;
        let stereo = active && info.channels >= 2;
        sk.sprite(&p, v, "monoster", if mono { lm::MONO_ON } else { lm::MONO_OFF }, lm::AT_MONO.0, lm::AT_MONO.1);
        sk.sprite(&p, v, "monoster", if stereo { lm::STEREO_ON } else { lm::STEREO_OFF }, lm::AT_STEREO.0, lm::AT_STEREO.1);

        // volume
        let vr = Self::hit(ui, v, lm::AT_VOL, "vol");
        let mut vol = core.engine.volume();
        if vr.is_pointer_button_down_on() || vr.dragged() {
            if let Some(pp) = vr.interact_pointer_pos() {
                let (sx, _) = v.to_skin(pp);
                vol = ((sx - lm::AT_VOL.0 as f32 - 7.0) / (lm::AT_VOL.2 - 14) as f32).clamp(0.0, 1.0);
                core.engine.set_volume(vol);
            }
        }
        if let Some(k) = super::skin::arrow_step(ui, &vr, vol, 0.0, 1.0, 0.05, false) {
            vol = k;
            core.engine.set_volume(vol);
        }
        a11y::slider(&vr, "Volume", vol as f64, &format!("{:.0}%", vol * 100.0));
        let vf = (vol * 27.0).round() as i32;
        sk.sprite(&p, v, "volume", R(0, vf * 15, lm::VOL_FRAME.0, lm::VOL_FRAME.1), lm::AT_VOL.0, lm::AT_VOL.1);
        let vx = lm::AT_VOL.0 + (vol * (lm::AT_VOL.2 - 14) as f32).round() as i32;
        sk.sprite(&p, v, "volume", if vr.is_pointer_button_down_on() { lm::VOL_THUMB_DOWN } else { lm::VOL_THUMB }, vx, lm::AT_VOL.1 + 1);
        vr.on_hover_text(format!("Volume {:.0}%", vol * 100.0));

        // balance
        let br = Self::hit(ui, v, lm::AT_BAL, "bal");
        let mut bal = core.engine.balance();
        if br.double_clicked() {
            bal = 0.0;
            core.engine.set_balance(0.0);
        } else if br.is_pointer_button_down_on() || br.dragged() {
            if let Some(pp) = br.interact_pointer_pos() {
                let (sx, _) = v.to_skin(pp);
                bal = (((sx - lm::AT_BAL.0 as f32 - 7.0) / (lm::AT_BAL.2 - 14) as f32) * 2.0 - 1.0).clamp(-1.0, 1.0);
                if bal.abs() < 0.08 {
                    bal = 0.0;
                }
                core.engine.set_balance(bal);
            }
        }
        if let Some(k) = super::skin::arrow_step(ui, &br, bal, -1.0, 1.0, 0.1, false) {
            bal = if k.abs() < 0.01 { 0.0 } else { k };
            core.engine.set_balance(bal);
        }
        a11y::slider(&br, "Balance", bal as f64, &if bal.abs() < 0.01 { "centre".to_string() } else { format!("{:.0}% {}", bal.abs() * 100.0, if bal < 0.0 { "left" } else { "right" }) });
        let bf = (bal.abs() * 27.0).round() as i32;
        sk.sprite(&p, v, "balance", R(lm::BAL_FRAME_X, bf * 15, lm::BAL_FRAME_W, 13), lm::AT_BAL.0, lm::AT_BAL.1);
        let bx = lm::AT_BAL.0 + ((bal + 1.0) / 2.0 * (lm::AT_BAL.2 - 14) as f32).round() as i32;
        sk.sprite(&p, v, "balance", if br.is_pointer_button_down_on() { lm::VOL_THUMB_DOWN } else { lm::VOL_THUMB }, bx, lm::AT_BAL.1 + 1);
        br.on_hover_text(if bal.abs() < 0.01 { "Balance: centre".to_string() } else { format!("Balance {:+.0}%", bal * 100.0) });

        // EQ / PL toggles
        let eqb = Self::hit(ui, v, lm::EQ_BTN[0].at(lm::AT_EQ.0, lm::AT_EQ.1), "eqbtn").on_hover_text("Equalizer");
        a11y::toggle(&eqb, "Equalizer", self.show_eq);
        sk.sprite(&p, v, "shufrep", lm::EQ_BTN[state4(self.show_eq, eqb.is_pointer_button_down_on())], lm::AT_EQ.0, lm::AT_EQ.1);
        if eqb.clicked() {
            self.show_eq = !self.show_eq;
        }
        let plb = Self::hit(ui, v, lm::PL_BTN[0].at(lm::AT_PL.0, lm::AT_PL.1), "plbtn").on_hover_text("Playlist");
        a11y::toggle(&plb, "Playlist", self.show_pl);
        sk.sprite(&p, v, "shufrep", lm::PL_BTN[state4(self.show_pl, plb.is_pointer_button_down_on())], lm::AT_PL.0, lm::AT_PL.1);
        if plb.clicked() {
            self.show_pl = !self.show_pl;
        }

        // seek bar
        let can_seek = active && dur > 0.0;
        sk.sprite(&p, v, "posbar", lm::POS_BG, lm::AT_POS.0, lm::AT_POS.1);
        let pr = Self::hit(ui, v, R(lm::AT_POS.0, lm::AT_POS.1, 248, 10), "pos");
        let travel = (248 - 29) as f32;
        a11y::slider(&pr, "Position", pos, &if dur > 0.0 { format!("{} of {}", fmt_time(pos), fmt_time(dur)) } else { "not seekable".to_string() });
        if can_seek {
            if pr.is_pointer_button_down_on() || pr.dragged() {
                if let Some(pp) = pr.interact_pointer_pos() {
                    let (sx, _) = v.to_skin(pp);
                    self.seek_drag = Some(((sx - lm::AT_POS.0 as f32 - 14.5) / travel).clamp(0.0, 1.0));
                }
            }
            if pr.drag_stopped() || pr.clicked() {
                if let Some(f) = self.seek_drag.take() {
                    core.seek(f as f64 * dur);
                }
            }
            let frac = self.seek_drag.unwrap_or((pos / dur) as f32).clamp(0.0, 1.0);
            let tx = lm::AT_POS.0 + (frac * travel).round() as i32;
            let down = pr.is_pointer_button_down_on();
            sk.sprite(&p, v, "posbar", if down { lm::POS_THUMB_DOWN } else { lm::POS_THUMB }, tx, lm::AT_POS.1);
            pr.on_hover_text(format!("Seek to {}", fmt_time(frac as f64 * dur)));
        } else {
            self.seek_drag = None;
        }

        // transport
        let buttons = [(lm::PREV, "prev", "Previous (Z)"), (lm::PLAY, "play", "Play (X)"), (lm::PAUSE, "pause", "Pause (C)"), (lm::STOP, "stop", "Stop (V)"), (lm::NEXT, "next", "Next (B)"), (lm::EJECT, "eject", "Open files")];
        for ((n, d, at), id, tip) in buttons {
            let r = Self::hit(ui, v, n.at(at.0, at.1), id).on_hover_text(tip);
            sk.sprite(&p, v, "cbuttons", if r.is_pointer_button_down_on() { d } else { n }, at.0, at.1);
            if r.clicked() {
                match id {
                    "prev" => core.previous(),
                    "play" => core.play(),
                    "pause" => core.pause(),
                    "stop" => core.stop(),
                    "next" => core.next(),
                    _ => self.pending.push(Action::OpenFiles),
                }
            }
        }

        // shuffle / repeat
        let sh = Self::hit(ui, v, lm::SHUFFLE[0].at(lm::AT_SHUFFLE.0, lm::AT_SHUFFLE.1), "shuf").on_hover_text("Shuffle");
        a11y::toggle(&sh, "Shuffle", core.shuffle);
        sk.sprite(&p, v, "shufrep", lm::SHUFFLE[state4(core.shuffle, sh.is_pointer_button_down_on())], lm::AT_SHUFFLE.0, lm::AT_SHUFFLE.1);
        if sh.clicked() {
            core.shuffle = !core.shuffle;
        }
        let rp = Self::hit(ui, v, lm::REPEAT[0].at(lm::AT_REPEAT.0, lm::AT_REPEAT.1), "rep").on_hover_text(match core.repeat {
            Repeat::Off => "Repeat: off",
            Repeat::All => "Repeat: all",
            Repeat::One => "Repeat: one track",
        });
        a11y::toggle(&rp, match core.repeat { Repeat::Off => "Repeat", Repeat::All => "Repeat all", Repeat::One => "Repeat one track" }, core.repeat != Repeat::Off);
        sk.sprite(&p, v, "shufrep", lm::REPEAT[state4(core.repeat != Repeat::Off, rp.is_pointer_button_down_on())], lm::AT_REPEAT.0, lm::AT_REPEAT.1);
        if core.repeat == Repeat::One {
            sk.text(&p, v, (lm::AT_REPEAT.0 + 22) as f32, lm::AT_REPEAT.1 + 1, "1", R(lm::AT_REPEAT.0 + 22, lm::AT_REPEAT.1 + 1, 5, 6));
        }
        if rp.clicked() {
            core.repeat = match core.repeat {
                Repeat::Off => Repeat::All,
                Repeat::All => Repeat::One,
                Repeat::One => Repeat::Off,
            };
        }
    }

    fn classic_vis(&mut self, p: &Painter, sk: &ClassicSkin, v: View, mode: u8, dt: f32) {
        let r = lm::AT_VIS;
        let px = |x: i32, y: i32, w: i32, h: i32, c: Color32| p.rect_filled(v.rect(R(r.0 + x, r.1 + y, w, h)), 0.0, c);
        px(0, 0, r.2, r.3, sk.vis[0]);
        for y in (1..r.3).step_by(2) {
            for x in (1..r.2).step_by(2) {
                px(x, y, 1, 1, sk.vis[1]);
            }
        }
        let a = &self.analyzer.a;
        match mode {
            0 => {
                // 19 bars, 3 px wide with a 1 px gap; colour 2 at the top down to 17 at the bottom
                let n = 19usize;
                for i in 0..n {
                    let b0 = i * SPECTRUM_BANDS * 15 / 16 / n;
                    let b1 = ((i + 1) * SPECTRUM_BANDS * 15 / 16 / n).max(b0 + 1);
                    let m = a.spectrum[b0..b1].iter().cloned().fold(0.0f32, f32::max);
                    let bar = &mut self.mini_bars[i];
                    *bar = if m > *bar { m } else { (*bar - dt * 1.6).max(m) };
                    if *bar >= self.mini_peaks[i] {
                        self.mini_peaks[i] = *bar;
                        self.mini_peak_v[i] = 0.0;
                    } else {
                        self.mini_peak_v[i] += dt * 1.2;
                        self.mini_peaks[i] = (self.mini_peaks[i] - self.mini_peak_v[i] * dt).max(0.0);
                    }
                    let h = (*bar * 16.0).round().clamp(0.0, 16.0) as i32;
                    let x = i as i32 * 4;
                    for row in 0..h {
                        let y = 15 - row;
                        px(x, y, 3, 1, sk.vis[(2 + y) as usize]);
                    }
                    let pk = (self.mini_peaks[i] * 16.0).round().clamp(0.0, 16.0) as i32;
                    if pk > 0 {
                        px(x, 16 - pk, 3, 1, sk.vis[23]);
                    }
                }
            }
            1 => {
                let mut prev: Option<i32> = None;
                for x in 0..r.2 {
                    let idx = x as usize * WAVE_LEN / r.2 as usize;
                    let s = (a.wave_l[idx] + a.wave_r[idx]) * 0.5;
                    let y = (8.0 - s * 8.0).round().clamp(0.0, 15.0) as i32;
                    let (y0, y1) = match prev {
                        Some(py) => (py.min(y), py.max(y)),
                        None => (y, y),
                    };
                    let c = sk.vis[18 + ((y - 8).unsigned_abs() as usize * 5 / 9).min(4)];
                    px(x, y0, 1, y1 - y0 + 1, c);
                    prev = Some(y);
                }
            }
            _ => {}
        }
    }

    fn classic_eq(&mut self, ui: &mut Ui, core: &mut Core, sk: &ClassicSkin, v: View) {
        let p = ui.painter().clone();
        let bg = Self::hit(ui, v, R(0, 0, 275, 116), "eqwin");
        bg.context_menu(|ui| self.skin_menu(ui, core));
        sk.sprite(&p, v, "eqmain", leq::BG, 0, 0);
        sk.sprite(&p, v, "eqmain", leq::TITLE_ACTIVE, 0, 0);
        let mut eq = core.engine.eq();
        let mut changed = false;

        let close = Self::hit(ui, v, leq::CLOSE.at(leq::AT_CLOSE.0, leq::AT_CLOSE.1), "eqclose").on_hover_text("Hide equalizer");
        sk.sprite(&p, v, "eqmain", if close.is_pointer_button_down_on() { leq::CLOSE_DOWN } else { leq::CLOSE }, leq::AT_CLOSE.0, leq::AT_CLOSE.1);
        if close.clicked() {
            self.show_eq = false;
        }

        let on = Self::hit(ui, v, leq::ON[0].at(leq::AT_ON.0, leq::AT_ON.1), "eqon").on_hover_text("Equalizer on/off");
        a11y::toggle(&on, "Equalizer on", eq.enabled);
        let k = match (eq.enabled, on.is_pointer_button_down_on()) {
            (false, false) => 0,
            (true, false) => 1,
            (false, true) => 2,
            (true, true) => 3,
        };
        sk.sprite(&p, v, "eqmain", leq::ON[k], leq::AT_ON.0, leq::AT_ON.1);
        if on.clicked() {
            eq.enabled = !eq.enabled;
            changed = true;
        }
        sk.sprite(&p, v, "eqmain", leq::AUTO[0], leq::AT_AUTO.0, leq::AT_AUTO.1);

        let pr = Self::hit(ui, v, leq::PRESETS.at(leq::AT_PRESETS.0, leq::AT_PRESETS.1), "eqpresets");
        sk.sprite(&p, v, "eqmain", if pr.is_pointer_button_down_on() { leq::PRESETS_DOWN } else { leq::PRESETS }, leq::AT_PRESETS.0, leq::AT_PRESETS.1);
        egui::Popup::menu(&pr).show(|ui| {
            for (name, g) in eq_presets() {
                if ui.button(*name).clicked() {
                    eq.gains = *g;
                    eq.enabled = true;
                    changed = true;
                }
            }
            ui.separator();
            if ui.button("Reset").clicked() {
                eq.gains = [0.0; 10];
                eq.preamp = 0.0;
                changed = true;
            }
        });

        // sliders: preamp then ten bands
        let travel = (leq::SLIDER_H - 11) as f32;
        for i in 0..11 {
            let (sx, sy) = if i == 0 { leq::AT_PREAMP } else { leq::band_at(i - 1) };
            let val = if i == 0 { &mut eq.preamp } else { &mut eq.gains[i - 1] };
            let r = Self::hit(ui, v, R(sx, sy, leq::SLIDER_W, leq::SLIDER_H), &format!("eqs{i}"));
            if r.double_clicked() {
                *val = 0.0;
                changed = true;
            } else if r.is_pointer_button_down_on() || r.dragged() {
                if let Some(pp) = r.interact_pointer_pos() {
                    let (_, py) = v.to_skin(pp);
                    let f = 1.0 - ((py - sy as f32 - 5.5) / travel).clamp(0.0, 1.0);
                    let mut g = f * 24.0 - 12.0;
                    if g.abs() < 0.6 {
                        g = 0.0;
                    }
                    if (g - *val).abs() > 0.01 {
                        *val = g;
                        changed = true;
                    }
                }
            }
            if let Some(k) = super::skin::arrow_step(ui, &r, *val, -12.0, 12.0, 0.5, true) {
                *val = k;
                changed = true;
            }
            let name = if i == 0 { "Preamp".to_string() } else { format!("{} Hz", crate::audio::dsp::EQ_LABELS[i - 1]) };
            a11y::slider(&r, &name, *val as f64, &format!("{:+.1} dB", *val));
            let f = (*val + 12.0) / 24.0;
            sk.sprite(&p, v, "eqmain", leq::slider_frame((f * 27.0).round() as i32), sx, sy);
            let ty = sy + ((1.0 - f) * travel).round() as i32;
            sk.sprite(&p, v, "eqmain", if r.is_pointer_button_down_on() { leq::THUMB_DOWN } else { leq::THUMB }, sx + 1, ty);
            let label = if i == 0 { "Preamp".to_string() } else { format!("{} Hz", crate::audio::dsp::EQ_LABELS[i - 1]) };
            r.on_hover_text(format!("{label}: {:+.1} dB (double-click to reset)", *val));
        }

        // response graph
        let (gx, gy) = leq::AT_GRAPH;
        sk.sprite(&p, v, "eqmain", leq::GRAPH_BG, gx, gy);
        let py = gy + 9 - (eq.preamp / 12.0 * 9.0).round() as i32;
        sk.sprite(&p, v, "eqmain", leq::PREAMP_LINE, gx, py.clamp(gy, gy + 18));
        let mut prev: Option<i32> = None;
        for x in 0..109 {
            let t = x as f32 / 108.0 * 9.0;
            let i = (t.floor() as usize).min(8);
            let fr = t - i as f32;
            // smoothstep between neighbouring bands
            let fr = fr * fr * (3.0 - 2.0 * fr);
            let g = eq.gains[i] * (1.0 - fr) + eq.gains[i + 1] * fr;
            let y = (9.0 - g / 12.0 * 9.0).round().clamp(0.0, 18.0) as i32;
            let (y0, y1) = match prev {
                Some(p) => (p.min(y), p.max(y)),
                None => (y, y),
            };
            for yy in y0..=y1 {
                p.rect_filled(v.rect(R(gx + 2 + x, gy + yy, 1, 1)), 0.0, sk.graph[yy as usize]);
            }
            prev = Some(y);
        }
        if changed {
            core.engine.set_eq(eq);
        }
    }

    fn classic_playlist(&mut self, ui: &mut Ui, core: &mut Core, sk: &ClassicSkin, v: View, h: i32) {
        let p = ui.painter().clone();
        let w = 275;
        let bg = Self::hit(ui, v, R(0, 0, w, h), "plwin");
        bg.context_menu(|ui| self.skin_menu(ui, core));

        // frame
        sk.sprite(&p, v, "pledit", lpl::TOP_LEFT, 0, 0);
        let title_x = (w - 100) / 2;
        let mut x = 25;
        while x < w - 25 {
            sk.sprite_to(&p, v, "pledit", lpl::TOP_TILE, R(x, 0, 25.min(w - 25 - x), 20));
            x += 25;
        }
        sk.sprite(&p, v, "pledit", lpl::TITLE, title_x, 0);
        sk.sprite(&p, v, "pledit", lpl::TOP_RIGHT, w - 25, 0);
        let mut y = 20;
        while y < h - 38 {
            let th = 29.min(h - 38 - y);
            sk.sprite_to(&p, v, "pledit", R(lpl::LEFT_TILE.0, lpl::LEFT_TILE.1, 12, th), R(0, y, 12, th));
            sk.sprite_to(&p, v, "pledit", R(lpl::RIGHT_TILE.0, lpl::RIGHT_TILE.1, 20, th), R(w - 20, y, 20, th));
            y += 29;
        }
        sk.sprite(&p, v, "pledit", lpl::BOTTOM_LEFT, 0, h - 38);
        sk.sprite(&p, v, "pledit", lpl::BOTTOM_RIGHT, w - 150, h - 38);

        let close = Self::hit(ui, v, R(w - 11, 3, 9, 9), "plclose").on_hover_text("Hide playlist");
        if close.clicked() {
            self.show_pl = false;
        }

        // list
        let list = R(12, 20, w - 32, h - 58);
        let lr = v.rect(list);
        p.rect_filled(lr, 0.0, sk.pl_bg);
        // Rows grow with the text size setting.
        let ts = core.text_scale.max(1.0);
        let row_h = lpl::ROW_H as f32 * ts;
        let visible = ((list.3 as f32 / row_h).floor() as usize).max(1);
        let n = core.playlist.len();
        let max_top = n.saturating_sub(visible);
        if core.current != self.last_current {
            self.last_current = core.current;
            self.pl_scroll_to = core.current;
            self.track_shown_at = std::time::Instant::now();
        }
        if let Some(i) = self.pl_scroll_to.take() {
            if i < self.cl_pl_top || i >= self.cl_pl_top + visible {
                self.cl_pl_top = i.saturating_sub(visible / 2);
            }
        }
        let lresp = Self::hit(ui, v, list, "pllist");
        if lresp.hovered() {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            if dy != 0.0 {
                self.cl_pl_scroll -= dy / (row_h * v.s);
                let steps = self.cl_pl_scroll.trunc();
                self.cl_pl_scroll -= steps;
                self.cl_pl_top = (self.cl_pl_top as i64 + steps as i64).clamp(0, max_top as i64) as usize;
            }
        }
        // Keyboard: the list is one Tab stop; arrows / Page / Home / End move, Enter plays.
        if lresp.clicked() || lresp.secondary_clicked() {
            ui.memory_mut(|m| m.request_focus(lresp.id));
        }
        let nav = super::list_keys(ui, lresp.id, n, self.pl_anchor.filter(|a| self.pl_sel.contains(a)), visible);
        {
            let cur = nav.moved_to.or(self.pl_anchor.filter(|a| self.pl_sel.contains(a))).and_then(|i| core.playlist.get(i).map(|e| (i, e)));
            let text = cur.map(|(i, e)| format!("Track {} of {n}, {}{}", i + 1, e.display(), if Some(i) == core.current { ", current" } else { "" }));
            a11y::list(&lresp, &format!("Playlist, {n} items"), text.as_deref());
        }
        if let Some(i) = nav.moved_to {
            self.pl_sel = [i].into_iter().collect();
            self.pl_anchor = Some(i);
            if i < self.cl_pl_top {
                self.cl_pl_top = i;
            } else if i >= self.cl_pl_top + visible {
                self.cl_pl_top = i + 1 - visible;
            }
        }
        if nav.activate {
            if let Some(i) = self.pl_anchor {
                core.play_index(i);
            }
        }
        self.cl_pl_top = self.cl_pl_top.min(max_top);
        let font = FontId::proportional(9.5 * v.s * ts);
        let clip = p.with_clip_rect(lr);
        let (normal, current) = if core.classic_readable {
            // Must read on both the list background and the selection.
            let pick = |c: Color32| {
                let c = readable(c, sk.pl_bg);
                if contrast(c, sk.pl_sel) >= 4.5 { c } else { readable(c, sk.pl_sel) }
            };
            (pick(sk.pl_normal), pick(sk.pl_current))
        } else {
            (sk.pl_normal, sk.pl_current)
        };
        for (k, i) in (self.cl_pl_top..n.min(self.cl_pl_top + visible + 1)).enumerate() {
            let e = &core.playlist[i];
            let rr = Rect::from_min_size(lr.min + vec2(0.0, k as f32 * row_h * v.s), vec2(lr.width(), row_h * v.s));
            if self.pl_sel.contains(&i) {
                clip.rect_filled(rr, 0.0, sk.pl_sel);
            }
            let col = if Some(i) == core.current { current } else { normal };
            let dur = e.duration.map(fmt_time).unwrap_or_default();
            let dr = clip.text(pos2(rr.right() - 3.0 * v.s, rr.center().y), Align2::RIGHT_CENTER, &dur, font.clone(), col);
            clip.with_clip_rect(Rect::from_x_y_ranges(rr.left()..=dr.left() - 4.0 * v.s, rr.y_range()).intersect(lr)).text(
                pos2(rr.left() + 2.0 * v.s, rr.center().y),
                Align2::LEFT_CENTER,
                format!("{}. {}", i + 1, e.display()),
                font.clone(),
                col,
            );
        }
        let row_at = |pp: Pos2| -> Option<usize> {
            let (_, sy) = v.to_skin(pp);
            let k = ((sy - list.1 as f32) / row_h).floor();
            let i = self.cl_pl_top + k.max(0.0) as usize;
            (k >= 0.0 && i < n).then_some(i)
        };
        if super::activated(&lresp) {
            if let Some(i) = lresp.interact_pointer_pos().and_then(row_at) {
                core.play_index(i);
            }
        } else if lresp.clicked() {
            match lresp.interact_pointer_pos().and_then(row_at) {
                Some(i) => {
                    let m = ui.input(|i| i.modifiers);
                    if m.shift {
                        let a = self.pl_anchor.unwrap_or(i);
                        self.pl_sel = (a.min(i)..=a.max(i)).collect();
                    } else if m.command {
                        if !self.pl_sel.remove(&i) {
                            self.pl_sel.insert(i);
                        }
                        self.pl_anchor = Some(i);
                    } else {
                        self.pl_sel = [i].into_iter().collect();
                        self.pl_anchor = Some(i);
                    }
                }
                None => self.pl_sel.clear(),
            }
        }

        // scrollbar
        let track = R(w - 15, 20, 8, list.3);
        let sr = Self::hit(ui, v, track, "plscroll");
        if (sr.is_pointer_button_down_on() || sr.dragged()) && max_top > 0 {
            if let Some(pp) = sr.interact_pointer_pos() {
                let (_, sy) = v.to_skin(pp);
                let f = ((sy - track.1 as f32 - 9.0) / (track.3 - 18).max(1) as f32).clamp(0.0, 1.0);
                self.cl_pl_top = (f * max_top as f32).round() as usize;
            }
        }
        let f = if max_top > 0 { self.cl_pl_top as f32 / max_top as f32 } else { 0.0 };
        let hy = track.1 + (f * (track.3 - 18).max(0) as f32).round() as i32;
        sk.sprite(&p, v, "pledit", if sr.is_pointer_button_down_on() { lpl::SCROLL_DOWN } else { lpl::SCROLL }, track.0, hy);

        // bottom buttons
        let by = h - 38;
        let add = Self::hit(ui, v, R(lpl::BTN_ADD.0, by + lpl::BTN_ADD.1, lpl::BTN_ADD.2, lpl::BTN_ADD.3), "pladd").on_hover_text("Add files or a folder");
        egui::Popup::menu(&add).show(|ui| {
            if ui.button("Add files…").clicked() {
                self.pending.push(Action::OpenFiles);
            }
            if ui.button("Add folder…").clicked() {
                self.pending.push(Action::OpenFolder);
            }
            if ui.button("Load playlist…").clicked() {
                self.pending.push(Action::LoadM3u);
            }
        });
        let rem = Self::hit(ui, v, R(lpl::BTN_REM.0, by + lpl::BTN_REM.1, lpl::BTN_REM.2, lpl::BTN_REM.3), "plrem").on_hover_text("Remove");
        egui::Popup::menu(&rem).show(|ui| {
            if ui.button("Remove selected").clicked() {
                let sel: Vec<usize> = self.pl_sel.iter().cloned().collect();
                core.remove_indices(sel);
                self.pl_sel.clear();
            }
            if ui.button("Clear playlist").clicked() {
                core.clear();
                self.pl_sel.clear();
            }
        });
        let sel = Self::hit(ui, v, R(lpl::BTN_SEL.0, by + lpl::BTN_SEL.1, lpl::BTN_SEL.2, lpl::BTN_SEL.3), "plsel").on_hover_text("Select");
        egui::Popup::menu(&sel).show(|ui| {
            if ui.button("Select all").clicked() {
                self.pl_sel = (0..n).collect();
            }
            if ui.button("Select none").clicked() {
                self.pl_sel.clear();
            }
        });
        let misc = Self::hit(ui, v, R(lpl::BTN_MISC.0, by + lpl::BTN_MISC.1, lpl::BTN_MISC.2, lpl::BTN_MISC.3), "plmisc").on_hover_text("Sort and save");
        egui::Popup::menu(&misc).show(|ui| {
            for (label, key) in [("Sort by artist / album", "artist"), ("Sort by title", "title"), ("Sort by file path", "path"), ("Reverse", "reverse")] {
                if ui.button(label).clicked() {
                    core.sort_list(key);
                }
            }
            if ui.button("Shuffle order").clicked() {
                core.shuffle_list();
            }
            ui.separator();
            if ui.button("Save playlist…").clicked() {
                self.pending.push(Action::SaveM3u);
            }
        });

        // total time in the bottom-right piece
        let total: f64 = core.playlist.iter().filter_map(|e| e.duration).sum();
        let info = format!("{}/{}", n, fmt_time(total));
        let ix = w - 150 + 8;
        sk.text(&p, v, ix as f32, by + 10, &info, R(ix, by + 10, 80, 6));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_matches_wcag() {
        assert!((contrast(Color32::WHITE, Color32::BLACK) - 21.0).abs() < 0.01);
        assert!((contrast(Color32::from_rgb(0x77, 0x77, 0x77), Color32::WHITE) - 4.48).abs() < 0.02);
    }

    #[test]
    fn readable_reaches_4_5() {
        for (fg, bg) in [
            (Color32::from_rgb(0x30, 0x30, 0x60), Color32::from_rgb(0x10, 0x10, 0x20)),
            (Color32::from_rgb(0xc0, 0xd0, 0xc0), Color32::from_rgb(0xe0, 0xf0, 0xe0)),
            (Color32::from_rgb(0x80, 0x80, 0x80), Color32::from_rgb(0x70, 0x70, 0x70)),
        ] {
            assert!(contrast(readable(fg, bg), bg) >= 4.5, "{fg:?} on {bg:?}");
        }
        let ok = Color32::from_rgb(0x00, 0xff, 0x00);
        assert_eq!(readable(ok, Color32::BLACK), ok);
    }
}
