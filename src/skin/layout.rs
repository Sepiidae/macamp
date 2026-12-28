//! Geometry of the classic skin format: sheet sizes, sprite rectangles inside each sheet and
//! where each element sits in the 275x116 main / equalizer windows. Shared by the renderer
//! and by `examples/gen_skins.rs`, which draws RustyAmp's own skins to the same layout.
#![allow(dead_code)]

/// A rectangle in pixels: x, y, width, height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct R(pub i32, pub i32, pub i32, pub i32);

impl R {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.0 as f32 && y >= self.1 as f32 && x < (self.0 + self.2) as f32 && y < (self.1 + self.3) as f32
    }
    pub fn at(&self, x: i32, y: i32) -> R {
        R(x, y, self.2, self.3)
    }
}

pub const WIN_W: i32 = 275;
pub const WIN_H: i32 = 116;

/// Sheets and the size RustyAmp's generator draws them at (third-party skins may differ a bit).
pub const SHEETS: &[(&str, i32, i32)] = &[
    ("main", 275, 116),
    ("titlebar", 344, 87),
    ("cbuttons", 136, 36),
    ("posbar", 307, 10),
    ("volume", 68, 433),
    ("balance", 68, 433),
    ("numbers", 99, 13),
    ("text", 155, 18),
    ("monoster", 56, 24),
    ("playpaus", 42, 9),
    ("shufrep", 92, 85),
    ("eqmain", 275, 315),
    ("pledit", 280, 186),
];

pub mod main {
    use super::R;
    pub const BG: R = R(0, 0, 275, 116);
    // titlebar.bmp
    pub const TITLE_ACTIVE: R = R(27, 0, 275, 14);
    pub const TITLE_INACTIVE: R = R(27, 15, 275, 14);
    pub const OPTIONS: R = R(0, 0, 9, 9);
    pub const OPTIONS_DOWN: R = R(0, 9, 9, 9);
    pub const MINIMIZE: R = R(9, 0, 9, 9);
    pub const MINIMIZE_DOWN: R = R(9, 9, 9, 9);
    pub const CLOSE: R = R(18, 0, 9, 9);
    pub const CLOSE_DOWN: R = R(18, 9, 9, 9);
    pub const SHADE: R = R(0, 18, 9, 9);
    pub const SHADE_DOWN: R = R(9, 18, 9, 9);
    pub const CLUTTER: R = R(304, 0, 8, 43);
    pub const CLUTTER_OFF: R = R(312, 0, 8, 43);
    pub const SHADE_BG_ACTIVE: R = R(27, 29, 275, 14);
    pub const SHADE_BG: R = R(27, 42, 275, 14);
    // positions on the main window
    pub const AT_OPTIONS: (i32, i32) = (6, 3);
    pub const AT_MINIMIZE: (i32, i32) = (244, 3);
    pub const AT_SHADE: (i32, i32) = (254, 3);
    pub const AT_CLOSE: (i32, i32) = (264, 3);
    pub const AT_CLUTTER: (i32, i32) = (10, 22);

    // cbuttons.bmp: (normal, pressed, position)
    pub const PREV: (R, R, (i32, i32)) = (R(0, 0, 23, 18), R(0, 18, 23, 18), (16, 88));
    pub const PLAY: (R, R, (i32, i32)) = (R(23, 0, 23, 18), R(23, 18, 23, 18), (39, 88));
    pub const PAUSE: (R, R, (i32, i32)) = (R(46, 0, 23, 18), R(46, 18, 23, 18), (62, 88));
    pub const STOP: (R, R, (i32, i32)) = (R(69, 0, 23, 18), R(69, 18, 23, 18), (85, 88));
    pub const NEXT: (R, R, (i32, i32)) = (R(92, 0, 22, 18), R(92, 18, 22, 18), (108, 88));
    pub const EJECT: (R, R, (i32, i32)) = (R(114, 0, 22, 16), R(114, 16, 22, 16), (136, 89));

    // posbar.bmp
    pub const POS_BG: R = R(0, 0, 248, 10);
    pub const POS_THUMB: R = R(248, 0, 29, 10);
    pub const POS_THUMB_DOWN: R = R(278, 0, 29, 10);
    pub const AT_POS: (i32, i32) = (16, 72);

    // volume.bmp / balance.bmp: 28 frames, 15 px apart; thumbs at y 422
    pub const VOL_FRAME: (i32, i32) = (68, 13);
    pub const BAL_FRAME_X: i32 = 9;
    pub const BAL_FRAME_W: i32 = 38;
    pub const VOL_THUMB: R = R(15, 422, 14, 11);
    pub const VOL_THUMB_DOWN: R = R(0, 422, 14, 11);
    pub const AT_VOL: R = R(107, 57, 68, 13);
    pub const AT_BAL: R = R(177, 57, 38, 13);

    // numbers.bmp: digit n at x 9n, 9x13; blank at 90
    pub const DIGIT_W: i32 = 9;
    pub const DIGIT_H: i32 = 13;
    pub const AT_DIGITS: [i32; 4] = [48, 60, 78, 90];
    pub const DIGITS_Y: i32 = 26;
    pub const AT_MINUS: (i32, i32) = (36, 32);

    // playpaus.bmp
    pub const PLAYING: R = R(0, 0, 9, 9);
    pub const PAUSED: R = R(9, 0, 9, 9);
    pub const STOPPED: R = R(18, 0, 9, 9);
    pub const WORKING: R = R(39, 0, 3, 9);
    pub const NOT_WORKING: R = R(36, 0, 3, 9);
    pub const AT_STATE: (i32, i32) = (26, 28);
    pub const AT_WORK: (i32, i32) = (24, 28);

    // monoster.bmp
    pub const STEREO_ON: R = R(0, 0, 29, 12);
    pub const STEREO_OFF: R = R(0, 12, 29, 12);
    pub const MONO_ON: R = R(29, 0, 27, 12);
    pub const MONO_OFF: R = R(29, 12, 27, 12);
    pub const AT_MONO: (i32, i32) = (212, 41);
    pub const AT_STEREO: (i32, i32) = (239, 41);

    // shufrep.bmp: [normal, pressed, on, on+pressed]
    pub const REPEAT: [R; 4] = [R(0, 0, 28, 15), R(0, 15, 28, 15), R(0, 30, 28, 15), R(0, 45, 28, 15)];
    pub const SHUFFLE: [R; 4] = [R(28, 0, 47, 15), R(28, 15, 47, 15), R(28, 30, 47, 15), R(28, 45, 47, 15)];
    pub const EQ_BTN: [R; 4] = [R(0, 61, 23, 12), R(46, 61, 23, 12), R(0, 73, 23, 12), R(46, 73, 23, 12)];
    pub const PL_BTN: [R; 4] = [R(23, 61, 23, 12), R(69, 61, 23, 12), R(23, 73, 23, 12), R(69, 73, 23, 12)];
    pub const AT_SHUFFLE: (i32, i32) = (164, 89);
    pub const AT_REPEAT: (i32, i32) = (210, 89);
    pub const AT_EQ: (i32, i32) = (219, 58);
    pub const AT_PL: (i32, i32) = (242, 58);

    // text.bmp and the text fields on the main window
    pub const AT_MARQUEE: R = R(111, 27, 154, 6);
    pub const AT_KBPS: (i32, i32) = (111, 43);
    pub const AT_KHZ: (i32, i32) = (156, 43);
    pub const AT_VIS: R = R(24, 43, 76, 16);
    pub const AT_TIME: R = R(36, 26, 63, 13);
}

pub mod eq {
    use super::R;
    pub const BG: R = R(0, 0, 275, 116);
    pub const TITLE_ACTIVE: R = R(0, 134, 275, 14);
    pub const TITLE_INACTIVE: R = R(0, 149, 275, 14);
    pub const CLOSE: R = R(0, 116, 9, 9);
    pub const CLOSE_DOWN: R = R(0, 125, 9, 9);
    pub const AT_CLOSE: (i32, i32) = (264, 3);
    /// [normal, on, pressed, on+pressed]
    pub const ON: [R; 4] = [R(10, 119, 26, 12), R(69, 119, 26, 12), R(128, 119, 26, 12), R(187, 119, 26, 12)];
    pub const AUTO: [R; 4] = [R(36, 119, 32, 12), R(95, 119, 32, 12), R(154, 119, 32, 12), R(213, 119, 32, 12)];
    pub const AT_ON: (i32, i32) = (14, 18);
    pub const AT_AUTO: (i32, i32) = (40, 18);
    pub const PRESETS: R = R(224, 164, 44, 12);
    pub const PRESETS_DOWN: R = R(224, 176, 44, 12);
    pub const AT_PRESETS: (i32, i32) = (217, 18);
    pub const THUMB: R = R(0, 164, 11, 11);
    pub const THUMB_DOWN: R = R(0, 176, 11, 11);
    pub const SLIDER_W: i32 = 14;
    pub const SLIDER_H: i32 = 63;
    pub const AT_PREAMP: (i32, i32) = (21, 38);
    pub const BAND_X0: i32 = 78;
    pub const BAND_STEP: i32 = 18;
    pub const SLIDERS_Y: i32 = 38;
    pub const GRAPH_BG: R = R(0, 294, 113, 19);
    pub const GRAPH_COLORS: R = R(115, 294, 1, 19);
    pub const PREAMP_LINE: R = R(0, 314, 113, 1);
    pub const AT_GRAPH: (i32, i32) = (86, 17);

    /// Slider background frame `n` (0..28): 0 is the lowest gain, 27 the highest.
    pub fn slider_frame(n: i32) -> R {
        let n = n.clamp(0, 27);
        R(13 + (n % 14) * 15, 164 + (n / 14) * 65, 14, 63)
    }
    pub fn band_at(i: usize) -> (i32, i32) {
        (BAND_X0 + BAND_STEP * i as i32, SLIDERS_Y)
    }
}

pub mod pl {
    use super::R;
    pub const TOP_LEFT: R = R(0, 0, 25, 20);
    pub const TOP_LEFT_OFF: R = R(0, 21, 25, 20);
    pub const TITLE: R = R(26, 0, 100, 20);
    pub const TITLE_OFF: R = R(26, 21, 100, 20);
    pub const TOP_TILE: R = R(127, 0, 25, 20);
    pub const TOP_TILE_OFF: R = R(127, 21, 25, 20);
    pub const TOP_RIGHT: R = R(153, 0, 25, 20);
    pub const TOP_RIGHT_OFF: R = R(153, 21, 25, 20);
    pub const LEFT_TILE: R = R(0, 42, 12, 29);
    pub const RIGHT_TILE: R = R(31, 42, 20, 29);
    pub const SCROLL: R = R(52, 53, 8, 18);
    pub const SCROLL_DOWN: R = R(61, 53, 8, 18);
    pub const BOTTOM_LEFT: R = R(0, 72, 125, 38);
    pub const BOTTOM_RIGHT: R = R(126, 72, 150, 38);
    pub const BOTTOM_TILE: R = R(179, 0, 25, 38);
    /// Buttons drawn into the bottom-left piece, relative to its top-left corner.
    pub const BTN_ADD: R = R(14, 10, 22, 18);
    pub const BTN_REM: R = R(43, 10, 22, 18);
    pub const BTN_SEL: R = R(72, 10, 22, 18);
    pub const BTN_MISC: R = R(101, 10, 22, 18);
    pub const ROW_H: i32 = 13;
}

/// Position of a character in text.bmp as (row, column); glyphs are 5x6.
pub fn glyph(c: char) -> (i32, i32) {
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'a'..='z' => (0, c as i32 - 'a' as i32),
        '"' => (0, 26),
        '@' => (0, 27),
        '0'..='9' => (1, c as i32 - '0' as i32),
        '…' => (1, 10),
        '.' => (1, 11),
        ':' => (1, 12),
        '(' | '<' | '{' => (1, 13),
        ')' | '>' | '}' => (1, 14),
        '-' | '–' | '—' | '~' => (1, 15),
        '\'' | '`' | '’' | '‘' => (1, 16),
        '!' => (1, 17),
        '_' => (1, 18),
        '+' => (1, 19),
        '\\' | '|' => (1, 20),
        '/' => (1, 21),
        '[' => (1, 22),
        ']' => (1, 23),
        '^' => (1, 24),
        '&' => (1, 25),
        '%' => (1, 26),
        ',' | ';' => (1, 27),
        '=' => (1, 28),
        '$' => (1, 29),
        '#' => (1, 30),
        'å' => (2, 0),
        'ö' => (2, 1),
        'ä' => (2, 2),
        '?' => (2, 3),
        '*' => (2, 4),
        _ => (0, 30), // space
    }
}

pub const GLYPH_W: i32 = 5;
pub const GLYPH_H: i32 = 6;
