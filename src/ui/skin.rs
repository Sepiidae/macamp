//! Hand-painted retro widgets: beveled buttons, LCD panels, 7-segment digits, grooved sliders.

use super::a11y;
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui,
    Vec2,
};

pub const BG: Color32 = Color32::from_rgb(0x15, 0x16, 0x1c);
pub const PANEL: Color32 = Color32::from_rgb(0x26, 0x28, 0x33);
pub const PANEL_HI: Color32 = Color32::from_rgb(0x44, 0x48, 0x58);
pub const PANEL_LO: Color32 = Color32::from_rgb(0x0b, 0x0c, 0x10);
pub const LCD_BG: Color32 = Color32::from_rgb(0x03, 0x07, 0x05);
pub const LCD_ON: Color32 = Color32::from_rgb(0x2b, 0xf0, 0x7a);
pub const LCD_DIM: Color32 = Color32::from_rgb(0x0b, 0x24, 0x15);
pub const LCD_TEXT: Color32 = Color32::from_rgb(0x34, 0xe0, 0x78);
pub const ACCENT: Color32 = Color32::from_rgb(0xf2, 0xa1, 0x2c);
pub const TEXT: Color32 = Color32::from_rgb(0xc8, 0xcc, 0xd8);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x7c, 0x82, 0x94);
pub const SELECT: Color32 = Color32::from_rgb(0x1d, 0x3a, 0x8a);

pub fn rgb(c: [f32; 3]) -> Color32 {
    Color32::from_rgb((c[0].clamp(0.0, 1.0) * 255.0) as u8, (c[1].clamp(0.0, 1.0) * 255.0) as u8, (c[2].clamp(0.0, 1.0) * 255.0) as u8)
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Raised (or pressed) bevel.
pub fn bevel(p: &Painter, r: Rect, pressed: bool, face: Color32) {
    p.rect_filled(r, CornerRadius::same(2), face);
    let (hi, lo) = if pressed { (PANEL_LO, PANEL_HI) } else { (PANEL_HI, PANEL_LO) };
    p.line_segment([r.left_top(), r.right_top()], Stroke::new(1.0f32, hi));
    p.line_segment([r.left_top(), r.left_bottom()], Stroke::new(1.0f32, hi));
    p.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0f32, lo));
    p.line_segment([r.right_top(), r.right_bottom()], Stroke::new(1.0f32, lo));
}

/// Sunken LCD well.
pub fn lcd(p: &Painter, r: Rect) {
    p.rect_filled(r, CornerRadius::same(2), LCD_BG);
    p.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.0f32, PANEL_LO), StrokeKind::Outside);
    p.line_segment([r.left_bottom() + vec2(0.0, 1.5), r.right_bottom() + vec2(0.0, 1.5)], Stroke::new(1.0f32, PANEL_HI));
}

/// Title strip with decorative grip lines, like old-school window bars.
pub fn title_strip(ui: &mut Ui, title: &str, right_text: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, CornerRadius::same(2), Color32::from_rgb(0x1c, 0x1e, 0x27));
    let font = FontId::monospace(10.0);
    let galley = p.layout_no_wrap(title.to_string(), font.clone(), ACCENT);
    let tw = galley.size().x + 12.0;
    let tx = r.center().x - tw / 2.0;
    for i in 0..3 {
        let y = r.top() + 4.0 + i as f32 * 3.0;
        p.line_segment([pos2(r.left() + 4.0, y), pos2(tx - 2.0, y)], Stroke::new(1.0f32, PANEL_HI));
        p.line_segment([pos2(tx + tw + 2.0, y), pos2(r.right() - 4.0, y)], Stroke::new(1.0f32, PANEL_HI));
    }
    p.galley(pos2(tx + 6.0, r.center().y - galley.size().y / 2.0), galley, ACCENT);
    if !right_text.is_empty() {
        p.text(pos2(r.right() - 6.0, r.center().y), Align2::RIGHT_CENTER, right_text, FontId::monospace(9.0), TEXT_DIM);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Prev,
    Play,
    Pause,
    Stop,
    Next,
    Eject,
}

fn tri(p: &Painter, pts: [Pos2; 3], c: Color32) {
    p.add(Shape::convex_polygon(pts.to_vec(), c, Stroke::NONE));
}

pub fn icon_button(ui: &mut Ui, icon: Icon, size: Vec2) -> Response {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    a11y::button(&resp, match icon {
        Icon::Play => "Play",
        Icon::Pause => "Pause",
        Icon::Stop => "Stop",
        Icon::Prev => "Previous track",
        Icon::Next => "Next track",
        Icon::Eject => "Open files",
    });
    let p = ui.painter();
    let pressed = resp.is_pointer_button_down_on();
    let face = if resp.hovered() { Color32::from_rgb(0x34, 0x37, 0x45) } else { Color32::from_rgb(0x2c, 0x2f, 0x3b) };
    bevel(p, r, pressed, face);
    let c = r.center() + if pressed { vec2(1.0, 1.0) } else { Vec2::ZERO };
    let col = if resp.hovered() { Color32::WHITE } else { TEXT };
    let s = size.y * 0.22;
    match icon {
        Icon::Play => tri(p, [c + vec2(-s, -s * 1.2), c + vec2(-s, s * 1.2), c + vec2(s * 1.3, 0.0)], col),
        Icon::Pause => {
            p.rect_filled(Rect::from_center_size(c - vec2(s * 0.6, 0.0), vec2(s * 0.7, s * 2.4)), 0.0, col);
            p.rect_filled(Rect::from_center_size(c + vec2(s * 0.6, 0.0), vec2(s * 0.7, s * 2.4)), 0.0, col);
        }
        Icon::Stop => {
            p.rect_filled(Rect::from_center_size(c, vec2(s * 2.2, s * 2.2)), 0.0, col);
        }
        Icon::Prev => {
            p.rect_filled(Rect::from_center_size(c - vec2(s * 1.4, 0.0), vec2(s * 0.45, s * 2.2)), 0.0, col);
            tri(p, [c + vec2(0.0, -s * 1.1), c + vec2(0.0, s * 1.1), c + vec2(-s * 1.15, 0.0)], col);
            tri(p, [c + vec2(s * 1.15, -s * 1.1), c + vec2(s * 1.15, s * 1.1), c + vec2(0.0, 0.0)], col);
        }
        Icon::Next => {
            tri(p, [c + vec2(-s * 1.15, -s * 1.1), c + vec2(-s * 1.15, s * 1.1), c + vec2(0.0, 0.0)], col);
            tri(p, [c + vec2(0.0, -s * 1.1), c + vec2(0.0, s * 1.1), c + vec2(s * 1.15, 0.0)], col);
            p.rect_filled(Rect::from_center_size(c + vec2(s * 1.4, 0.0), vec2(s * 0.45, s * 2.2)), 0.0, col);
        }
        Icon::Eject => {
            tri(p, [c + vec2(-s * 1.2, s * 0.2), c + vec2(s * 1.2, s * 0.2), c + vec2(0.0, -s * 1.2)], col);
            p.rect_filled(Rect::from_center_size(c + vec2(0.0, s * 0.85), vec2(s * 2.4, s * 0.45)), 0.0, col);
        }
    }
    resp
}

/// Small beveled text button with an LED that lights when `active`.
pub fn led_button(ui: &mut Ui, label: &str, active: bool, width: f32) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(width, 18.0), Sense::click());
    a11y::toggle(&resp, a11y::spoken(label), active);
    let p = ui.painter();
    let pressed = resp.is_pointer_button_down_on();
    let face = if resp.hovered() { Color32::from_rgb(0x34, 0x37, 0x45) } else { Color32::from_rgb(0x2a, 0x2d, 0x38) };
    bevel(p, r, pressed, face);
    let led = Rect::from_min_size(r.left_center() + vec2(5.0, -2.5), vec2(5.0, 5.0));
    p.rect_filled(led, 1.0, if active { LCD_ON } else { LCD_DIM });
    p.text(
        r.center() + vec2(4.0, 0.0),
        Align2::CENTER_CENTER,
        label,
        FontId::monospace(10.0),
        if active { Color32::WHITE } else { TEXT },
    );
    resp
}

/// Plain beveled text button.
pub fn text_button(ui: &mut Ui, label: &str, width: f32) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(width, 18.0), Sense::click());
    a11y::button(&resp, a11y::spoken(label));
    let p = ui.painter();
    let pressed = resp.is_pointer_button_down_on();
    let face = if resp.hovered() { Color32::from_rgb(0x34, 0x37, 0x45) } else { Color32::from_rgb(0x2a, 0x2d, 0x38) };
    bevel(p, r, pressed, face);
    p.text(r.center(), Align2::CENTER_CENTER, label, FontId::monospace(10.0), if resp.hovered() { Color32::WHITE } else { TEXT });
    resp
}

/// Tab-style toggle.
pub fn tab_button(ui: &mut Ui, label: &str, active: bool) -> Response {
    let font = FontId::monospace(11.0);
    let w = ui.painter().layout_no_wrap(label.to_string(), font.clone(), TEXT).size().x + 22.0;
    let (r, resp) = ui.allocate_exact_size(vec2(w, 22.0), Sense::click());
    a11y::choice(&resp, a11y::spoken(label), active);
    let p = ui.painter();
    let face = if active { Color32::from_rgb(0x30, 0x33, 0x42) } else if resp.hovered() { Color32::from_rgb(0x24, 0x26, 0x31) } else { BG };
    p.rect_filled(r, CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, face);
    if active {
        p.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(2.0f32, ACCENT));
    }
    p.text(r.center(), Align2::CENTER_CENTER, label, font, if active { Color32::WHITE } else { TEXT_DIM });
    resp
}

// ---- 7-segment display ---------------------------------------------------------------------

const SEGS: [u8; 10] = [
    0b0111111, // 0: a b c d e f
    0b0000110, // 1
    0b1011011, // 2
    0b1001111, // 3
    0b1100110, // 4
    0b1101101, // 5
    0b1111101, // 6
    0b0000111, // 7
    0b1111111, // 8
    0b1101111, // 9
];

fn seg_rects(o: Pos2, w: f32, h: f32, t: f32) -> [Rect; 7] {
    let hh = h / 2.0;
    [
        Rect::from_min_size(o + vec2(t, 0.0), vec2(w - 2.0 * t, t)),          // a
        Rect::from_min_size(o + vec2(w - t, t), vec2(t, hh - 1.5 * t)),       // b
        Rect::from_min_size(o + vec2(w - t, hh + 0.5 * t), vec2(t, hh - 1.5 * t)), // c
        Rect::from_min_size(o + vec2(t, h - t), vec2(w - 2.0 * t, t)),        // d
        Rect::from_min_size(o + vec2(0.0, hh + 0.5 * t), vec2(t, hh - 1.5 * t)), // e
        Rect::from_min_size(o + vec2(0.0, t), vec2(t, hh - 1.5 * t)),         // f
        Rect::from_min_size(o + vec2(t, hh - t / 2.0), vec2(w - 2.0 * t, t)), // g
    ]
}

/// Draw a string of digits, ':' and '-' as 7-segment glyphs. Returns the width used.
pub fn seven_seg(p: &Painter, origin: Pos2, text: &str, w: f32, h: f32, on: Color32, off: Color32) -> f32 {
    let t = (w * 0.2).max(1.5);
    let mut x = origin.x;
    for ch in text.chars() {
        match ch {
            ':' => {
                let r = t * 0.9;
                p.rect_filled(Rect::from_center_size(pos2(x + t, origin.y + h * 0.3), vec2(r, r)), 0.0, on);
                p.rect_filled(Rect::from_center_size(pos2(x + t, origin.y + h * 0.72), vec2(r, r)), 0.0, on);
                x += t * 2.2;
            }
            '-' | '0'..='9' => {
                let mask = if ch == '-' { 0b1000000 } else { SEGS[ch as usize - '0' as usize] };
                for (i, r) in seg_rects(pos2(x, origin.y), w, h, t).iter().enumerate() {
                    p.rect_filled(*r, 0.0, if mask & (1 << i) != 0 { on } else { off });
                }
                x += w + t * 1.2;
            }
            _ => x += w * 0.6,
        }
    }
    x - origin.x
}

// ---- sliders ---------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
pub enum SliderKind {
    Seek,
    Volume,
    Balance,
}

pub fn h_slider(ui: &mut Ui, value: &mut f32, min: f32, max: f32, size: Vec2, kind: SliderKind, enabled: bool) -> Response {
    let (r, mut resp) = ui.allocate_exact_size(size, if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let thumb_w = if kind == SliderKind::Seek { 22.0 } else { 12.0 };
    if enabled {
        if let Some(pp) = resp.interact_pointer_pos() {
            let t = ((pp.x - r.left() - thumb_w / 2.0) / (r.width() - thumb_w)).clamp(0.0, 1.0);
            let mut v = min + t * (max - min);
            if kind == SliderKind::Balance && v.abs() < (max - min) * 0.04 {
                v = 0.0; // snap to centre
            }
            if v != *value {
                *value = v;
                resp.mark_changed();
            }
        }
        // Keyboard: ← / → when focused (5% steps; 2% for seeking).
        let step = (max - min) * if kind == SliderKind::Seek { 0.02 } else { 0.05 };
        if let Some(v) = arrow_step(ui, &resp, *value, min, max, step, false) {
            *value = v;
            resp.mark_changed();
        }
    }
    let (name, text) = match kind {
        SliderKind::Volume => ("Volume", format!("{:.0}%", *value * 100.0)),
        SliderKind::Balance if value.abs() < 0.01 => ("Balance", "centre".to_string()),
        SliderKind::Balance => ("Balance", format!("{:.0}% {}", value.abs() * 100.0, if *value < 0.0 { "left" } else { "right" })),
        SliderKind::Seek => ("Position", format!("{:.0}%", *value * 100.0)),
    };
    a11y::slider(&resp, name, *value as f64, &text);
    let p = ui.painter();
    let t = ((*value - min) / (max - min)).clamp(0.0, 1.0);
    let groove = Rect::from_center_size(r.center(), vec2(r.width(), (size.y * 0.42).max(4.0)));
    p.rect_filled(groove, 2.0, PANEL_LO);
    let fill_col = match kind {
        SliderKind::Seek => ACCENT.gamma_multiply(0.55),
        SliderKind::Volume => lerp_color(Color32::from_rgb(0x20, 0xb0, 0x40), Color32::from_rgb(0xe0, 0x30, 0x20), t),
        SliderKind::Balance => lerp_color(Color32::from_rgb(0x20, 0xb0, 0x40), Color32::from_rgb(0xe0, 0x30, 0x20), (t - 0.5).abs() * 2.0),
    };
    let tx = r.left() + thumb_w / 2.0 + t * (r.width() - thumb_w);
    let fill = match kind {
        SliderKind::Balance => Rect::from_x_y_ranges(tx.min(groove.center().x)..=tx.max(groove.center().x), groove.y_range()),
        _ => Rect::from_x_y_ranges(groove.left()..=tx, groove.y_range()),
    };
    if enabled {
        p.rect_filled(fill.shrink(1.0), 1.0, fill_col);
    }
    let thumb = Rect::from_center_size(pos2(tx, r.center().y), vec2(thumb_w, size.y));
    let face = if resp.dragged() { Color32::from_rgb(0x55, 0x5a, 0x6e) } else if resp.hovered() { Color32::from_rgb(0x48, 0x4c, 0x5e) } else { Color32::from_rgb(0x3a, 0x3e, 0x4d) };
    if enabled || kind != SliderKind::Seek {
        bevel(p, thumb, false, face);
        p.line_segment([thumb.center_top() + vec2(0.0, 3.0), thumb.center_bottom() - vec2(0.0, 3.0)], Stroke::new(1.0f32, PANEL_LO));
    }
    resp
}

pub fn v_slider(ui: &mut Ui, value: &mut f32, min: f32, max: f32, size: Vec2) -> Response {
    let (r, mut resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let thumb_h = 10.0;
    if resp.double_clicked() {
        *value = (min + max) / 2.0;
        resp.mark_changed();
    } else if let Some(pp) = resp.interact_pointer_pos() {
        let t = 1.0 - ((pp.y - r.top() - thumb_h / 2.0) / (r.height() - thumb_h)).clamp(0.0, 1.0);
        let v = min + t * (max - min);
        if v != *value {
            *value = v;
            resp.mark_changed();
        }
    }
    // Keyboard: ↑ / ↓ when focused, 0.5 dB steps on the ±12 dB EQ.
    if let Some(v) = arrow_step(ui, &resp, *value, min, max, (max - min) / 48.0, true) {
        *value = v;
        resp.mark_changed();
    }
    let p = ui.painter();
    let t = ((*value - min) / (max - min)).clamp(0.0, 1.0);
    let groove = Rect::from_center_size(r.center(), vec2(5.0, r.height()));
    p.rect_filled(groove, 2.0, PANEL_LO);
    let ty = r.bottom() - thumb_h / 2.0 - t * (r.height() - thumb_h);
    let mid = r.center().y;
    let col = lerp_color(Color32::from_rgb(0x20, 0xb0, 0x40), Color32::from_rgb(0xe0, 0x30, 0x20), t);
    let fill = Rect::from_x_y_ranges(groove.x_range(), ty.min(mid)..=ty.max(mid));
    p.rect_filled(fill.shrink(1.0), 1.0, col);
    let thumb = Rect::from_center_size(pos2(r.center().x, ty), vec2(size.x.min(16.0), thumb_h));
    let face = if resp.dragged() { Color32::from_rgb(0x55, 0x5a, 0x6e) } else if resp.hovered() { Color32::from_rgb(0x48, 0x4c, 0x5e) } else { Color32::from_rgb(0x3a, 0x3e, 0x4d) };
    bevel(p, thumb, false, face);
    p.line_segment([thumb.left_center() + vec2(3.0, 0.0), thumb.right_center() - vec2(3.0, 0.0)], Stroke::new(1.0f32, PANEL_LO));
    resp
}

/// Arrow-key adjustment for a focused slider: ←/→ (or ↑/↓ when `vertical`) by `step`, Home/End
/// to the ends. Keeps those arrows from moving focus elsewhere while the slider has it.
pub(crate) fn arrow_step(ui: &Ui, resp: &Response, value: f32, min: f32, max: f32, step: f32, vertical: bool) -> Option<f32> {
    if !ui.memory(|m| m.has_focus(resp.id)) {
        return None;
    }
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: !vertical, vertical_arrows: vertical, tab: false, escape: false })
    });
    use egui::{Key, Modifiers as M};
    let (dec, inc) = if vertical { (Key::ArrowDown, Key::ArrowUp) } else { (Key::ArrowLeft, Key::ArrowRight) };
    let (d, i, home, end) = ui.input_mut(|inp| {
        (inp.count_and_consume_key(M::NONE, dec), inp.count_and_consume_key(M::NONE, inc), inp.consume_key(M::NONE, Key::Home), inp.consume_key(M::NONE, Key::End))
    });
    let v = if home {
        min
    } else if end {
        max
    } else if d + i > 0 {
        (value + (i as f32 - d as f32) * step).clamp(min, max)
    } else {
        return None;
    };
    (v != value).then_some(v)
}

pub fn setup_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = LCD_BG;
    v.faint_bg_color = Color32::from_rgb(0x1b, 0x1c, 0x24);
    v.selection.bg_fill = SELECT;
    v.hyperlink_color = ACCENT;
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.inactive.bg_fill = Color32::from_rgb(0x2a, 0x2d, 0x38);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x2a, 0x2d, 0x38);
    v.widgets.hovered.bg_fill = Color32::from_rgb(0x34, 0x37, 0x45);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x34, 0x37, 0x45);
    v.widgets.active.bg_fill = Color32::from_rgb(0x40, 0x44, 0x55);
    v.widgets.noninteractive.fg_stroke.color = TEXT;
    v.widgets.inactive.fg_stroke.color = TEXT;
    style.visuals = v;
    style.spacing.item_spacing = vec2(4.0, 4.0);
    style.spacing.button_padding = vec2(6.0, 2.0);
    ctx.set_style(style);
}
