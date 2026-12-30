//! CEA-608 ("line 21") closed-caption decoder: turns the caption byte pairs carried in
//! broadcast video into the text that should be on screen right now.
//!
//! Handles pop-on (captions built off screen, then swapped in), roll-up (live news: lines
//! scroll up from a base row) and paint-on (characters appear as they arrive) captions,
//! the special and extended character sets, and the doubled control codes broadcasters send.
//! Only one data channel (CC1 or CC2 of field 1) is decoded at a time.

const ROWS: usize = 15;
const COLS: usize = 32;
type Screen = [[char; COLS]; ROWS];
const EMPTY: char = '\0';

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    PopOn,
    RollUp(usize),
    PaintOn,
}

pub struct Decoder {
    /// Data channel to show: 1 (CC1) or 2 (CC2).
    channel: u8,
    /// Channel the stream is currently sending (set by every control code).
    current: u8,
    mode: Mode,
    displayed: Screen,
    hidden: Screen,
    row: usize,
    col: usize,
    /// Text/ITV service (TR/RTD) selected: ignore characters until a caption mode returns.
    text_service: bool,
    last_ctrl: Option<(u8, u8)>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new(1)
    }
}

impl Decoder {
    pub fn new(channel: u8) -> Self {
        Decoder {
            channel,
            current: 1,
            mode: Mode::PopOn,
            displayed: [[EMPTY; COLS]; ROWS],
            hidden: [[EMPTY; COLS]; ROWS],
            row: ROWS - 1,
            col: 0,
            text_service: false,
            last_ctrl: None,
        }
    }

    /// Feed one field-1 byte pair (parity bits included). Returns true when the text on
    /// screen changed.
    pub fn feed(&mut self, b1: u8, b2: u8) -> bool {
        let (a, b) = (b1 & 0x7f, b2 & 0x7f);
        if a == 0 && b == 0 {
            return false; // padding
        }
        if (0x10..=0x1f).contains(&a) {
            // Control codes are sent twice in a row for robustness: act on the first only.
            if self.last_ctrl == Some((a, b)) {
                self.last_ctrl = None;
                return false;
            }
            self.last_ctrl = Some((a, b));
            self.current = if a & 0x08 != 0 { 2 } else { 1 };
            if self.current != self.channel {
                return false;
            }
            return self.control(a & !0x08, b);
        }
        self.last_ctrl = None;
        if a < 0x20 || self.current != self.channel || self.text_service {
            return false;
        }
        let mut changed = self.put(basic_char(a));
        if b >= 0x20 {
            changed |= self.put(basic_char(b));
        }
        changed
    }

    /// The caption text on screen: one line per non-empty row, top to bottom.
    pub fn text(&self) -> String {
        self.displayed
            .iter()
            .map(|r| r.iter().map(|&c| if c == EMPTY { ' ' } else { c }).collect::<String>().trim().to_string())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn writes_displayed(&self) -> bool {
        self.mode != Mode::PopOn
    }

    fn target(&mut self) -> &mut Screen {
        if self.writes_displayed() {
            &mut self.displayed
        } else {
            &mut self.hidden
        }
    }

    fn put(&mut self, c: char) -> bool {
        let (row, col) = (self.row, self.col.min(COLS - 1));
        self.target()[row][col] = c;
        self.col = (col + 1).min(COLS);
        self.writes_displayed()
    }

    fn backspace(&mut self) -> bool {
        if self.col == 0 {
            return false;
        }
        self.col -= 1;
        let (row, col) = (self.row, self.col.min(COLS - 1));
        self.target()[row][col] = EMPTY;
        self.writes_displayed()
    }

    fn control(&mut self, a: u8, b: u8) -> bool {
        match (a, b) {
            // miscellaneous control codes (0x15 is the field-2 form some encoders also use)
            (0x14 | 0x15, 0x20..=0x2f) => self.misc(b),
            // tab offsets 1-3
            (0x17, 0x21..=0x23) => {
                self.col = (self.col + (b - 0x20) as usize).min(COLS - 1);
                false
            }
            // mid-row style change: shows as a space
            (0x11, 0x20..=0x2f) => self.put(' '),
            // special characters
            (0x11, 0x30..=0x3f) => self.put(SPECIAL[(b - 0x30) as usize]),
            // extended characters replace the standard character sent just before them
            (0x12, 0x20..=0x3f) => {
                let c = EXT_12[(b - 0x20) as usize];
                self.backspace() | self.put(c)
            }
            (0x13, 0x20..=0x3f) => {
                let c = EXT_13[(b - 0x20) as usize];
                self.backspace() | self.put(c)
            }
            // preamble address code: row and indent
            (0x10..=0x17, 0x40..=0x7f) => {
                self.pac(a, b);
                false
            }
            _ => false,
        }
    }

    fn misc(&mut self, b: u8) -> bool {
        match b {
            0x20 => {
                // RCL: resume caption loading (pop-on)
                self.mode = Mode::PopOn;
                self.text_service = false;
                false
            }
            0x21 => self.backspace(),
            0x24 => {
                // DER: delete to end of row
                let (row, col) = (self.row, self.col.min(COLS));
                let t = self.target();
                t[row][col..].iter_mut().for_each(|c| *c = EMPTY);
                self.writes_displayed()
            }
            0x25..=0x27 => {
                // RU2-RU4: roll-up with 2-4 rows
                let rows = (b - 0x23) as usize;
                let changed = if !matches!(self.mode, Mode::RollUp(_)) {
                    self.displayed = [[EMPTY; COLS]; ROWS];
                    self.hidden = [[EMPTY; COLS]; ROWS];
                    self.row = ROWS - 1;
                    true
                } else {
                    false
                };
                self.mode = Mode::RollUp(rows);
                self.row = self.row.max(rows - 1);
                self.col = 0;
                self.text_service = false;
                changed
            }
            0x29 => {
                // RDC: resume direct captioning (paint-on)
                self.mode = Mode::PaintOn;
                self.text_service = false;
                false
            }
            0x2a | 0x2b => {
                // TR/RTD: text service, not captions
                self.text_service = true;
                false
            }
            0x2c => {
                // EDM: erase displayed memory
                let had = self.displayed.iter().flatten().any(|&c| c != EMPTY);
                self.displayed = [[EMPTY; COLS]; ROWS];
                had
            }
            0x2d => {
                // CR: carriage return (scrolls roll-up captions)
                self.col = 0;
                if let Mode::RollUp(n) = self.mode {
                    let top = self.row + 1 - n.min(self.row + 1);
                    for r in top..self.row {
                        self.displayed[r] = self.displayed[r + 1];
                    }
                    self.displayed[self.row] = [EMPTY; COLS];
                    self.displayed[..top].iter_mut().for_each(|r| *r = [EMPTY; COLS]);
                    return true;
                }
                false
            }
            0x2e => {
                // ENM: erase non-displayed memory
                self.hidden = [[EMPTY; COLS]; ROWS];
                false
            }
            0x2f => {
                // EOC: end of caption, swap memories (pop-on)
                std::mem::swap(&mut self.displayed, &mut self.hidden);
                self.mode = Mode::PopOn;
                self.text_service = false;
                true
            }
            _ => false, // AOF/AON/FON and reserved codes
        }
    }

    fn pac(&mut self, a: u8, b: u8) {
        let low = b >= 0x60;
        let row1 = match a {
            0x11 => 1,
            0x12 => 3,
            0x15 => 5,
            0x16 => 7,
            0x17 => 9,
            0x10 => 11,
            0x13 => 12,
            0x14 => 14,
            _ => 15,
        } + usize::from(low && a != 0x10);
        let mut row = row1.min(ROWS) - 1;
        if let Mode::RollUp(n) = self.mode {
            row = row.max(n - 1);
            if row != self.row {
                // move the roll-up window to its new base row
                let old = self.displayed;
                self.displayed = [[EMPTY; COLS]; ROWS];
                for k in 0..n {
                    if let (Some(from), Some(to)) = (self.row.checked_sub(k), row.checked_sub(k)) {
                        self.displayed[to] = old[from];
                    }
                }
            }
        }
        self.row = row;
        self.col = if b & 0x10 != 0 { ((b & 0x0e) >> 1) as usize * 4 } else { 0 };
    }
}

/// The standard character set: ASCII with a few substitutions.
fn basic_char(c: u8) -> char {
    match c {
        0x27 => '’',
        0x2a => 'á',
        0x5c => 'é',
        0x5e => 'í',
        0x5f => 'ó',
        0x60 => 'ú',
        0x7b => 'ç',
        0x7c => '÷',
        0x7d => 'Ñ',
        0x7e => 'ñ',
        0x7f => '█',
        c => c as char,
    }
}

const SPECIAL: [char; 16] = ['®', '°', '½', '¿', '™', '¢', '£', '♪', 'à', ' ', 'è', 'â', 'ê', 'î', 'ô', 'û'];
const EXT_12: [char; 32] = [
    'Á', 'É', 'Ó', 'Ú', 'Ü', 'ü', '‘', '¡', '*', '’', '—', '©', '℠', '•', '“', '”', 'À', 'Â', 'Ç', 'È', 'Ê', 'Ë', 'ë', 'Î', 'Ï', 'ï', 'Ô', 'Ù', 'ù', 'Û', '«',
    '»',
];
const EXT_13: [char; 32] = [
    'Ã', 'ã', 'Í', 'Ì', 'ì', 'Ò', 'ò', 'Õ', 'õ', '{', '}', '\\', '^', '_', '|', '~', 'Ä', 'ä', 'Ö', 'ö', 'ß', '¥', '¤', '│', 'Å', 'å', 'Ø', 'ø', '┌', '┐', '└',
    '┘',
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Add odd parity like a real stream.
    fn par(b: u8) -> u8 {
        if b.count_ones() % 2 == 0 {
            b | 0x80
        } else {
            b
        }
    }

    fn send(d: &mut Decoder, pairs: &[(u8, u8)]) -> bool {
        let mut changed = false;
        for &(a, b) in pairs {
            changed |= d.feed(par(a), par(b));
        }
        changed
    }

    fn text_pairs(s: &str) -> Vec<(u8, u8)> {
        s.as_bytes().chunks(2).map(|c| (c[0], *c.get(1).unwrap_or(&0))).collect()
    }

    fn ctrl(d: &mut Decoder, a: u8, b: u8) -> bool {
        // sent twice, as broadcasters do
        send(d, &[(a, b), (a, b)])
    }

    #[test]
    fn pop_on_appears_only_at_end_of_caption() {
        let mut d = Decoder::new(1);
        ctrl(&mut d, 0x14, 0x20); // RCL
        ctrl(&mut d, 0x14, 0x2e); // ENM
        ctrl(&mut d, 0x14, 0x70); // PAC row 15
        assert!(!send(&mut d, &text_pairs("HELLO THERE")));
        assert_eq!(d.text(), "");
        assert!(ctrl(&mut d, 0x14, 0x2f)); // EOC
        assert_eq!(d.text(), "HELLO THERE");
        // next caption replaces it
        ctrl(&mut d, 0x14, 0x20);
        ctrl(&mut d, 0x14, 0x2e);
        ctrl(&mut d, 0x13, 0x50); // row 12
        send(&mut d, &text_pairs("ONE"));
        ctrl(&mut d, 0x14, 0x70); // row 15
        send(&mut d, &text_pairs("TWO"));
        ctrl(&mut d, 0x14, 0x2f);
        assert_eq!(d.text(), "ONE\nTWO");
        assert!(ctrl(&mut d, 0x14, 0x2c)); // EDM
        assert_eq!(d.text(), "");
    }

    #[test]
    fn doubled_control_codes_act_once() {
        let mut d = Decoder::new(1);
        ctrl(&mut d, 0x14, 0x29); // RDC paint-on
        send(&mut d, &text_pairs("AB"));
        ctrl(&mut d, 0x14, 0x21); // one backspace, sent twice
        assert_eq!(d.text(), "A");
    }

    #[test]
    fn roll_up_scrolls_lines() {
        let mut d = Decoder::new(1);
        ctrl(&mut d, 0x14, 0x25); // RU2
        ctrl(&mut d, 0x14, 0x70); // base row 15
        assert!(send(&mut d, &text_pairs("FIRST")));
        assert_eq!(d.text(), "FIRST");
        ctrl(&mut d, 0x14, 0x2d); // CR
        send(&mut d, &text_pairs("SECOND"));
        assert_eq!(d.text(), "FIRST\nSECOND");
        ctrl(&mut d, 0x14, 0x2d);
        send(&mut d, &text_pairs("THIRD"));
        assert_eq!(d.text(), "SECOND\nTHIRD"); // only two rows kept
    }

    #[test]
    fn special_and_extended_characters() {
        let mut d = Decoder::new(1);
        ctrl(&mut d, 0x14, 0x29);
        ctrl(&mut d, 0x11, 0x37); // ♪
        send(&mut d, &text_pairs(" CAF"));
        send(&mut d, &[(b'e', 0)]);
        ctrl(&mut d, 0x12, 0x21); // É replaces the e
        send(&mut d, &[(0x27, b's')]); // ’s
        assert_eq!(d.text(), "♪ CAFÉ’s");
    }

    #[test]
    fn other_channel_is_ignored() {
        let mut d = Decoder::new(1);
        ctrl(&mut d, 0x1c, 0x29); // RDC on CC2
        assert!(!send(&mut d, &text_pairs("CC2 TEXT")));
        ctrl(&mut d, 0x14, 0x29); // back to CC1
        send(&mut d, &text_pairs("CC1"));
        assert_eq!(d.text(), "CC1");
    }

    #[test]
    fn pac_indent() {
        let mut d = Decoder::new(1);
        ctrl(&mut d, 0x14, 0x29);
        ctrl(&mut d, 0x14, 0x54); // row 14, indent 8
        send(&mut d, &text_pairs("X"));
        assert_eq!(d.displayed[13][8], 'X');
    }
}
