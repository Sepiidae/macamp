//! Pulls ATSC A/53 closed-caption data out of MPEG-TS without decoding any video.
//!
//! US broadcasts carry captions inside the video stream: in MPEG-2 picture user data, or in
//! H.264/HEVC SEI messages ("GA94" user data). This reads the PAT/PMT to find the video PID,
//! reassembles its PES packets, finds the `cc_data` in each picture, and hands back the
//! field-1 byte pairs (CC1/CC2) in display order with their presentation time.

use crate::tv::{ts_payload, ts_pid, TsReader};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Codec {
    Mpeg2,
    H264,
    Hevc,
}

/// Pictures held back to undo B-frame reordering (captions are sent in decode order).
const REORDER: usize = 8;

#[derive(Default)]
pub struct CcExtractor {
    ts: TsReader,
    pmt_pid: Option<u16>,
    video: Option<(u16, Codec)>,
    pes: Vec<u8>,
    pes_pts: Option<u64>,
    /// pts (90 kHz) -> field-1 byte pairs of that picture
    pending: BTreeMap<u64, Vec<(u8, u8)>>,
    last_out: Option<u64>,
}

impl CcExtractor {
    /// Feed stream bytes; returns (presentation time in seconds, byte 1, byte 2) for each
    /// field-1 caption pair that is ready, in display order.
    pub fn feed(&mut self, data: &[u8]) -> Vec<(f64, u8, u8)> {
        let mut ts = std::mem::take(&mut self.ts);
        ts.push(data, |p| self.packet(p));
        self.ts = ts;
        let mut out = Vec::new();
        while self.pending.len() > REORDER {
            self.pop(&mut out);
        }
        out
    }

    /// Everything still held back (end of a file).
    pub fn flush(&mut self) -> Vec<(f64, u8, u8)> {
        self.finish_pes();
        let mut out = Vec::new();
        while !self.pending.is_empty() {
            self.pop(&mut out);
        }
        out
    }

    fn pop(&mut self, out: &mut Vec<(f64, u8, u8)>) {
        if let Some((pts, pairs)) = self.pending.pop_first() {
            self.last_out = Some(pts);
            out.extend(pairs.into_iter().map(|(a, b)| (pts as f64 / 90000.0, a, b)));
        }
    }

    fn packet(&mut self, p: &[u8]) {
        let pid = ts_pid(p);
        let pusi = p[1] & 0x40 != 0;
        let Some(off) = ts_payload(p) else { return };
        if pid == 0 && pusi {
            self.pat(&p[off..]);
            return;
        }
        if Some(pid) == self.pmt_pid && pusi {
            self.pmt(&p[off..]);
            return;
        }
        let Some((vpid, _)) = self.video else { return };
        if pid != vpid {
            return;
        }
        if pusi {
            self.finish_pes();
            let h = &p[off..];
            if h.len() < 9 || h[..3] != [0, 0, 1] {
                return;
            }
            self.pes_pts = (h[7] & 0x80 != 0 && h.len() >= 14).then(|| {
                (((h[9] as u64 >> 1) & 7) << 30) | ((h[10] as u64) << 22) | ((h[11] as u64 >> 1) << 15) | ((h[12] as u64) << 7) | (h[13] as u64 >> 1)
            });
            let start = 9 + h[8] as usize;
            if start < h.len() {
                self.pes.extend_from_slice(&h[start..]);
            }
        } else if self.pes_pts.is_some() {
            self.pes.extend_from_slice(&p[off..]);
            if self.pes.len() > 4 << 20 {
                self.pes.clear(); // runaway PES (no start seen): drop it
                self.pes_pts = None;
            }
        }
    }

    fn pat(&mut self, payload: &[u8]) {
        let s = 1 + *payload.first().unwrap_or(&0) as usize;
        let sec = payload.get(s..).unwrap_or(&[]);
        if sec.len() < 12 || sec[0] != 0x00 {
            return;
        }
        let len = (((sec[1] & 0x0f) as usize) << 8) | sec[2] as usize;
        let end = (3 + len).saturating_sub(4).min(sec.len());
        let mut i = 8;
        while i + 4 <= end {
            let prog = ((sec[i] as u16) << 8) | sec[i + 1] as u16;
            if prog != 0 {
                let pmt = (((sec[i + 2] & 0x1f) as u16) << 8) | sec[i + 3] as u16;
                if self.pmt_pid != Some(pmt) {
                    self.pmt_pid = Some(pmt);
                    self.video = None;
                }
                return;
            }
            i += 4;
        }
    }

    fn pmt(&mut self, payload: &[u8]) {
        let s = 1 + *payload.first().unwrap_or(&0) as usize;
        let sec = payload.get(s..).unwrap_or(&[]);
        if sec.len() < 12 || sec[0] != 0x02 {
            return;
        }
        let len = (((sec[1] & 0x0f) as usize) << 8) | sec[2] as usize;
        let end = (3 + len).saturating_sub(4).min(sec.len());
        let pinfo = (((sec[10] & 0x0f) as usize) << 8) | sec[11] as usize;
        let mut i = 12 + pinfo;
        while i + 5 <= end {
            let pid = (((sec[i + 1] & 0x1f) as u16) << 8) | sec[i + 2] as u16;
            let codec = match sec[i] {
                0x01 | 0x02 | 0x80 => Some(Codec::Mpeg2),
                0x1b => Some(Codec::H264),
                0x24 => Some(Codec::Hevc),
                _ => None,
            };
            if let Some(c) = codec {
                if self.video.map(|v| v.0) != Some(pid) {
                    self.video = Some((pid, c));
                    self.pes.clear();
                    self.pes_pts = None;
                }
                return;
            }
            i += 5 + ((((sec[i + 3] & 0x0f) as usize) << 8) | sec[i + 4] as usize);
        }
    }

    fn finish_pes(&mut self) {
        let pes = std::mem::take(&mut self.pes);
        let (Some(pts), Some((_, codec))) = (self.pes_pts.take(), self.video) else { return };
        let mut pairs = Vec::new();
        match codec {
            Codec::Mpeg2 => mpeg2_user_data(&pes, &mut pairs),
            Codec::H264 | Codec::Hevc => sei_nals(&pes, codec == Codec::Hevc, &mut pairs),
        }
        if pairs.is_empty() {
            return;
        }
        // the 33-bit clock wrapped, or the stream jumped back: release what's held first
        if self.last_out.is_some_and(|l| pts + 90000 * 10 < l) {
            let mut sink = Vec::new();
            while !self.pending.is_empty() {
                self.pop(&mut sink);
            }
            self.last_out = None;
        }
        self.pending.entry(pts).or_default().extend(pairs);
    }
}

/// Positions just after each 00 00 01 start code.
fn start_codes(d: &[u8]) -> Vec<usize> {
    let mut v = Vec::new();
    let mut i = 0;
    while i + 3 <= d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            v.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    v
}

fn mpeg2_user_data(pes: &[u8], out: &mut Vec<(u8, u8)>) {
    for s in start_codes(pes) {
        if pes.get(s) == Some(&0xb2) {
            let ud = &pes[s + 1..];
            if ud.len() > 5 && &ud[..4] == b"GA94" && ud[4] == 0x03 {
                cc_data(&ud[5..], out);
            }
        }
    }
}

fn sei_nals(pes: &[u8], hevc: bool, out: &mut Vec<(u8, u8)>) {
    let starts = start_codes(pes);
    for (k, &s) in starts.iter().enumerate() {
        let end = starts.get(k + 1).map(|&n| n - 3).unwrap_or(pes.len());
        let Some(&h) = pes.get(s) else { continue };
        let (is_sei, hdr) = if hevc { ((h >> 1) & 0x3f == 39, 2) } else { (h & 0x1f == 6, 1) };
        if !is_sei || s + hdr >= end {
            continue;
        }
        let rbsp = unescape(&pes[s + hdr..end]);
        sei_messages(&rbsp, out);
    }
}

/// Remove emulation-prevention bytes (00 00 03 -> 00 00).
fn unescape(d: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(d.len());
    let mut zeros = 0;
    for &b in d {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        v.push(b);
    }
    v
}

fn sei_messages(d: &[u8], out: &mut Vec<(u8, u8)>) {
    let mut i = 0;
    while i < d.len() && d[i] != 0x80 {
        let mut ty = 0usize;
        while i < d.len() && d[i] == 0xff {
            ty += 255;
            i += 1;
        }
        ty += *d.get(i).unwrap_or(&0) as usize;
        i += 1;
        let mut size = 0usize;
        while i < d.len() && d[i] == 0xff {
            size += 255;
            i += 1;
        }
        size += *d.get(i).unwrap_or(&0) as usize;
        i += 1;
        let Some(msg) = d.get(i..i + size) else { return };
        // user_data_registered_itu_t_t35: USA (0xB5), ATSC (0x0031), "GA94", cc_data (0x03)
        if ty == 4 && msg.len() > 8 && msg[0] == 0xb5 && msg[1..3] == [0x00, 0x31] && &msg[3..7] == b"GA94" && msg[7] == 0x03 {
            cc_data(&msg[8..], out);
        }
        i += size;
    }
}

/// ATSC A/53 cc_data(): keep valid field-1 (NTSC line 21, field 1) pairs.
fn cc_data(d: &[u8], out: &mut Vec<(u8, u8)>) {
    let Some(&flags) = d.first() else { return };
    if flags & 0x40 == 0 {
        return; // process_cc_data_flag off
    }
    let count = (flags & 0x1f) as usize;
    for k in 0..count {
        let Some(t) = d.get(2 + k * 3..5 + k * 3) else { return };
        let valid = t[0] & 0x04 != 0;
        if valid && t[0] & 0x03 == 0 {
            out.push((t[1], t[2]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts_packet(pid: u16, pusi: bool, payload: &[u8]) -> Vec<u8> {
        let mut p = vec![0x47, (if pusi { 0x40 } else { 0 }) | (pid >> 8) as u8, pid as u8, 0x10];
        p.extend_from_slice(payload);
        p.resize(188, 0xff);
        p
    }

    fn section(table: u8, body: &[u8]) -> Vec<u8> {
        let len = body.len() + 5 + 4; // header after length + CRC
        let mut s = vec![0x00, table, 0xb0 | (len >> 8) as u8, len as u8, 0, 1, 0xc1, 0, 0];
        s.extend_from_slice(body);
        s.extend_from_slice(&[0, 0, 0, 0]);
        s
    }

    fn pes(pts: u64, es: &[u8]) -> Vec<u8> {
        let mut h = vec![0, 0, 1, 0xe0, 0, 0, 0x80, 0x80, 5];
        h.push(0x21 | (((pts >> 30) as u8 & 7) << 1));
        h.push((pts >> 22) as u8);
        h.push(((pts >> 14) as u8 & 0xfe) | 1);
        h.push((pts >> 7) as u8);
        h.push(((pts << 1) as u8) | 1);
        h.extend_from_slice(es);
        h
    }

    fn h264_sei(pairs: &[(u8, u8)]) -> Vec<u8> {
        let mut cc = vec![0x40 | pairs.len() as u8, 0xff];
        for &(a, b) in pairs {
            cc.extend_from_slice(&[0xfc, a, b]);
        }
        let mut msg = vec![0xb5, 0x00, 0x31];
        msg.extend_from_slice(b"GA94");
        msg.push(0x03);
        msg.extend_from_slice(&cc);
        msg.push(0xff);
        let mut nal = vec![0, 0, 0, 1, 0x06, 0x04, msg.len() as u8];
        nal.extend_from_slice(&msg);
        nal.push(0x80);
        nal
    }

    #[test]
    fn extracts_h264_captions_in_display_order() {
        let mut stream = Vec::new();
        stream.extend(ts_packet(0, true, &section(0x00, &[0, 1, 0xe0 | 0x10, 0x00])));
        stream.extend(ts_packet(0x1000, true, &section(0x02, &[0xe1, 0x00, 0xf0, 0x00, 0x1b, 0xe1, 0x00, 0xf0, 0x00])));
        // decode order I(t=3) B(t=1) B(t=2): captions must come out 1, 2, 3
        for (pts, pair) in [(3000u64, (b'C', b'3')), (1000, (b'A', b'1')), (2000, (b'B', b'2'))] {
            stream.extend(ts_packet(0x100, true, &pes(pts, &h264_sei(&[pair]))));
        }
        let mut ex = CcExtractor::default();
        let mut got = ex.feed(&stream);
        got.extend(ex.flush());
        let pairs: Vec<(u8, u8)> = got.iter().map(|g| (g.1, g.2)).collect();
        assert_eq!(pairs, vec![(b'A', b'1'), (b'B', b'2'), (b'C', b'3')]);
        assert!((got[0].0 - 1000.0 / 90000.0).abs() < 1e-9);
    }

    #[test]
    fn extracts_mpeg2_user_data() {
        let mut es = vec![0, 0, 1, 0x00, 0, 0, 0, 0, 1, 0xb2];
        es.extend_from_slice(b"GA94");
        es.extend_from_slice(&[0x03, 0x42, 0xff, 0xfc, 0x94, 0x2c, 0xfd, 0x80, 0x80]);
        let mut out = Vec::new();
        mpeg2_user_data(&es, &mut out);
        assert_eq!(out, vec![(0x94, 0x2c)]); // the field-2 triplet is skipped
    }

    #[test]
    fn unescapes_emulation_prevention() {
        assert_eq!(unescape(&[1, 0, 0, 3, 1, 0, 0, 3, 0]), vec![1, 0, 0, 1, 0, 0, 0]);
    }

    /// Compare against a real recording: RUSTYAMP_CC_SAMPLE=/path/to/capture.ts cargo test -- --ignored
    #[test]
    #[ignore]
    fn decodes_sample_recording() {
        let Some(path) = std::env::var_os("RUSTYAMP_CC_SAMPLE") else { return };
        let data = std::fs::read(path).unwrap();
        let mut ex = CcExtractor::default();
        let mut dec = super::super::cea608::Decoder::new(1);
        let mut pairs = ex.feed(&data);
        pairs.extend(ex.flush());
        println!("{} field-1 pairs", pairs.len());
        let mut last = String::new();
        for (t, a, b) in pairs {
            if dec.feed(a, b) {
                let txt = dec.text();
                if txt != last {
                    println!("{t:.3}  {}", txt.replace('\n', " | "));
                    last = txt;
                }
            }
        }
    }
}
