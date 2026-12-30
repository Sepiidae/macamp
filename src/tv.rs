//! Live TV from SiliconDust HDHomeRun network tuners, plus shared plumbing for live streams.
//!
//! * Discovery: HDHomeRun UDP broadcast protocol (port 65001), `hdhomerun.local`, or a manual IP.
//! * Channels: the device's `lineup.json`.
//! * Playback: one HTTP connection per channel (one tuner) is "teed" to the audio and video
//!   ffmpeg decoders so they stay on the same stream.

use anyhow::{anyhow, Context, Result};
use crossbeam_channel::{bounded, Receiver, Sender, TrySendError};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub model: String,
    pub base_url: String,
    pub lineup_url: String,
    pub tuners: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Channel {
    pub number: String,
    pub name: String,
    pub url: String,
    pub hd: bool,
    pub favorite: bool,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub device_id: String,
}

impl Channel {
    pub fn title(&self) -> String {
        format!("TV {} {}", self.number, self.name)
    }
}

// ---- minimal HTTP/1.0 client (LAN devices only) ----------------------------------------------

pub(crate) struct Url {
    pub host: String,
    pub port: u16,
    pub path: String,
}

pub(crate) fn parse_url(url: &str) -> Result<Url> {
    let rest = url.strip_prefix("http://").ok_or_else(|| anyhow!("only http:// URLs are supported: {url}"))?;
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse().unwrap_or(80)),
        None => (hostport.to_string(), 80),
    };
    Ok(Url { host, port, path: path.to_string() })
}

/// Name lookups are cached: `.local` (mDNS) names can take ~5 s per lookup on macOS when the
/// IPv6 query times out, which would otherwise delay every channel change.
pub(crate) fn resolve(host: &str, port: u16) -> Result<SocketAddr> {
    static CACHE: OnceLock<Mutex<HashMap<String, std::net::IpAddr>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return Ok(SocketAddr::new(ip, port));
    }
    if let Some(ip) = cache.lock().get(host) {
        return Ok(SocketAddr::new(*ip, port));
    }
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    let addr = addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or(addrs.first())
        .copied()
        .ok_or_else(|| anyhow!("cannot resolve {host}"))?;
    cache.lock().insert(host.to_string(), addr.ip());
    Ok(addr)
}

/// Replace the host of `url` with `ip` (keeping scheme, port and path).
fn with_host(url: &str, ip: &str) -> String {
    match parse_url(url) {
        Ok(u) => {
            let port = if u.port == 80 { String::new() } else { format!(":{}", u.port) };
            format!("http://{ip}{port}{}", u.path)
        }
        Err(_) => url.to_string(),
    }
}

fn host_of(url: &str) -> Option<String> {
    parse_url(url).ok().map(|u| u.host)
}

/// Open a GET request and return the stream positioned at the start of the body.
/// What to tell people when a tuner accepts the connection but never sends anything.
pub const NO_DATA: &str = "the tuner isn't sending anything. HDHomeRun tuners only stream to devices on their own network: check this device is on the same Wi-Fi as the tuner";

/// Last live stream that connected but sent no data (URL, message), for the player to report.
static STREAM_ERROR: Mutex<Option<(String, String)>> = Mutex::new(None);

/// Take the error recorded for `url` by a live stream that sent nothing, if any.
pub fn take_stream_error(url: &str) -> Option<String> {
    let mut e = STREAM_ERROR.lock();
    if e.as_ref().is_some_and(|(u, _)| u == url) {
        return e.take().map(|(_, m)| m);
    }
    None
}

fn http_open(url: &str, timeout: Duration) -> Result<TcpStream> {
    let u = parse_url(url)?;
    let addr = resolve(&u.host, u.port)?;
    let mut s = TcpStream::connect_timeout(&addr, timeout).with_context(|| format!("connecting to {url}"))?;
    s.set_read_timeout(Some(timeout))?;
    write!(s, "GET {} HTTP/1.0\r\nHost: {}\r\nUser-Agent: RustyAmp\r\nConnection: close\r\n\r\n", u.path, u.host)?;
    // Read the header byte-by-byte up to the blank line.
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match s.read(&mut b) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if head.is_empty() && matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                return Err(anyhow!(NO_DATA));
            }
            Err(e) => return Err(e.into()),
        }
        head.push(b[0]);
        if head.len() > 16384 {
            return Err(anyhow!("HTTP header too large"));
        }
    }
    let head = String::from_utf8_lossy(&head);
    let status = head.lines().next().unwrap_or("");
    let code: u16 = status.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    if code == 503 {
        return Err(anyhow!("no free tuner (the device returned 503)"));
    }
    if !(200..300).contains(&code) {
        return Err(anyhow!("HTTP error from {url}: {status}"));
    }
    Ok(s)
}

pub fn http_get(url: &str) -> Result<String> {
    let mut s = http_open(url, Duration::from_secs(5))?;
    let mut body = String::new();
    s.read_to_string(&mut body)?;
    Ok(body)
}

// ---- discovery ---------------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn discover_packet() -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&[0x01, 0x04, 0x00, 0x00, 0x00, 0x01]); // device type: tuner
    payload.extend_from_slice(&[0x02, 0x04, 0xFF, 0xFF, 0xFF, 0xFF]); // device id: wildcard
    let mut pkt = Vec::new();
    pkt.extend_from_slice(&0x0002u16.to_be_bytes());
    pkt.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    pkt.extend_from_slice(&payload);
    let crc = crc32(&pkt);
    pkt.extend_from_slice(&crc.to_le_bytes());
    pkt
}

/// Parse a discovery reply; returns the base URL if the device included one.
fn parse_reply(buf: &[u8]) -> Option<Option<String>> {
    if buf.len() < 8 || u16::from_be_bytes([buf[0], buf[1]]) != 0x0003 {
        return None;
    }
    let len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
    let payload = buf.get(4..4 + len)?;
    let mut i = 0;
    let mut base = None;
    while i + 2 <= payload.len() {
        let tag = payload[i];
        let mut l = payload[i + 1] as usize;
        i += 2;
        if l & 0x80 != 0 {
            l = (l & 0x7F) | ((*payload.get(i)? as usize) << 7);
            i += 1;
        }
        let v = payload.get(i..i + l)?;
        if tag == 0x2A {
            base = Some(String::from_utf8_lossy(v).trim_end_matches('\0').to_string());
        }
        i += l;
    }
    Some(base)
}

fn device_from_base(base: &str) -> Result<Device> {
    let base = base.trim_end_matches('/');
    let v: serde_json::Value = serde_json::from_str(&http_get(&format!("{base}/discover.json"))?)?;
    let ip = host_of(base).and_then(|h| resolve(&h, 80).ok()).map(|a| a.ip().to_string());
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let base_url = Some(s("BaseURL")).filter(|b| !b.is_empty()).unwrap_or_else(|| base.to_string());
    // Address the device by IP so later requests never wait on name resolution.
    let (base_url, lineup_url) = match &ip {
        Some(ip) => {
            let lineup = Some(s("LineupURL")).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("{base_url}/lineup.json"));
            (with_host(&base_url, ip), with_host(&lineup, ip))
        }
        None => {
            let lineup = Some(s("LineupURL")).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("{base_url}/lineup.json"));
            (base_url, lineup)
        }
    };
    Ok(Device {
        id: s("DeviceID"),
        name: Some(s("FriendlyName")).filter(|n| !n.is_empty()).unwrap_or_else(|| "HDHomeRun".into()),
        model: s("ModelNumber"),
        lineup_url,
        base_url,
        tuners: v["TunerCount"].as_u64().unwrap_or(0) as u32,
    })
}

/// Find HDHomeRun devices on the local network. `extra` may contain hosts/IPs to try directly.
pub fn discover(extra: &[String]) -> Vec<Device> {
    if crate::dlna::lan_off() && extra.is_empty() {
        return known_devices();
    }
    let mut bases: Vec<String> = Vec::new();
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        let _ = sock.set_broadcast(true);
        let _ = sock.set_read_timeout(Some(Duration::from_millis(250)));
        let pkt = discover_packet();
        for _ in 0..2 {
            let _ = sock.send_to(&pkt, "255.255.255.255:65001");
        }
        let deadline = Instant::now() + Duration::from_millis(1500);
        let mut buf = [0u8; 2048];
        while Instant::now() < deadline {
            if let Ok((n, from)) = sock.recv_from(&mut buf) {
                if parse_reply(&buf[..n]).is_some() {
                    // Use the sender's IP rather than the advertised (often .local) base URL.
                    let b = format!("http://{}", from.ip());
                    if !bases.contains(&b) {
                        bases.push(b);
                    }
                }
            }
        }
    }
    if bases.is_empty() {
        bases.push("http://hdhomerun.local".into());
    }
    for e in extra {
        let e = e.trim();
        if !e.is_empty() {
            bases.push(if e.starts_with("http://") { e.to_string() } else { format!("http://{e}") });
        }
    }
    let mut out: Vec<Device> = Vec::new();
    for b in bases {
        if let Ok(d) = device_from_base(&b) {
            if !out.iter().any(|x| x.id == d.id) {
                out.push(d);
            }
        }
    }
    save_devices(&out);
    out
}

pub fn lineup(dev: &Device) -> Result<Vec<Channel>> {
    let v: serde_json::Value = serde_json::from_str(&http_get(&dev.lineup_url)?)?;
    let arr = v.as_array().ok_or_else(|| anyhow!("unexpected lineup format"))?;
    Ok(arr
        .iter()
        .filter(|c| c["DRM"].as_u64().unwrap_or(0) == 0)
        .map(|c| Channel {
            number: c["GuideNumber"].as_str().unwrap_or("").to_string(),
            name: c["GuideName"].as_str().unwrap_or("").to_string(),
            url: match host_of(&dev.base_url) {
                Some(h) if h.parse::<std::net::IpAddr>().is_ok() => with_host(c["URL"].as_str().unwrap_or(""), &h),
                _ => c["URL"].as_str().unwrap_or("").to_string(),
            },
            hd: c["HD"].as_u64().unwrap_or(0) == 1,
            favorite: c["Favorite"].as_u64().unwrap_or(0) == 1,
            video_codec: c["VideoCodec"].as_str().map(String::from),
            audio_codec: c["AudioCodec"].as_str().map(String::from),
            device_id: dev.id.clone(),
        })
        .filter(|c| !c.url.is_empty())
        .collect())
}

fn devices_path() -> std::path::PathBuf {
    crate::util::data_dir().join("tv_devices.json")
}

fn save_devices(d: &[Device]) {
    if d.is_empty() {
        return;
    }
    if let Ok(t) = serde_json::to_string_pretty(d) {
        let _ = std::fs::write(devices_path(), t);
    }
}

/// Devices remembered from the last discovery.
pub fn known_devices() -> Vec<Device> {
    let devs: Vec<Device> = std::fs::read_to_string(devices_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    // Entries saved by older versions used hostnames; rediscover those.
    devs.into_iter()
        .filter(|d| host_of(&d.base_url).map(|h| h.parse::<std::net::IpAddr>().is_ok()).unwrap_or(false))
        .collect()
}

/// All channels across devices (known ones, or a fresh discovery when none are known).
pub fn all_channels() -> Result<Vec<Channel>> {
    let mut devs = known_devices();
    if devs.is_empty() {
        devs = discover(&[]);
    }
    if devs.is_empty() {
        return Err(anyhow!("no HDHomeRun devices found on the network"));
    }
    let mut out = Vec::new();
    let mut last_err = None;
    for d in &devs {
        match lineup(d) {
            Ok(c) => out.extend(c),
            Err(e) => last_err = Some(e),
        }
    }
    if out.is_empty() {
        if let Some(e) = last_err {
            return Err(e);
        }
    }
    Ok(out)
}

/// Find a channel by number ("5.1") or name (case-insensitive, partial).
pub fn find_channel<'a>(chs: &'a [Channel], q: &str) -> Option<&'a Channel> {
    let ql = q.trim().to_lowercase();
    chs.iter()
        .find(|c| c.number == q.trim())
        .or_else(|| chs.iter().find(|c| c.name.to_lowercase() == ql))
        .or_else(|| chs.iter().find(|c| c.name.to_lowercase().contains(&ql)))
}

// ---- live stream tee -------------------------------------------------------------------------

type Chunk = Arc<Vec<u8>>;

struct Tee {
    subs: Arc<Mutex<Vec<Sender<Chunk>>>>,
    /// The stream's latest PAT + PMT packets, sent first to anyone who joins later.
    psi: Arc<Mutex<Option<Chunk>>>,
}

/// Splits a byte stream into 188-byte MPEG-TS packets, resyncing on the 0x47 sync byte.
#[derive(Default)]
pub(crate) struct TsReader {
    carry: Vec<u8>,
    synced: bool,
}

impl TsReader {
    pub(crate) fn push(&mut self, data: &[u8], mut f: impl FnMut(&[u8])) {
        self.carry.extend_from_slice(data);
        if !self.synced {
            let Some(start) = (0..self.carry.len().saturating_sub(188)).find(|&i| self.carry[i] == 0x47 && self.carry[i + 188] == 0x47) else {
                return;
            };
            self.carry.drain(..start);
            self.synced = true;
        }
        let mut off = 0;
        while off + 188 <= self.carry.len() {
            if self.carry[off] != 0x47 {
                self.synced = false;
                break;
            }
            f(&self.carry[off..off + 188]);
            off += 188;
        }
        self.carry.drain(..off);
    }
}

/// PID of a TS packet.
pub(crate) fn ts_pid(p: &[u8]) -> u16 {
    (((p[1] & 0x1f) as u16) << 8) | p[2] as u16
}

/// Offset of a TS packet's payload, if it has one.
pub(crate) fn ts_payload(p: &[u8]) -> Option<usize> {
    let off = match (p[3] >> 4) & 0x3 {
        1 => 4,
        3 => 5 + p[4] as usize,
        _ => return None,
    };
    (off < 188).then_some(off)
}

/// The first audio stream in the PMT carried by `psi` (PAT + PMT packets, as the tee sends
/// them first): its PID and the ffmpeg demuxer for its elementary stream.
pub fn first_audio_stream(psi: &[u8]) -> Option<(u16, &'static str)> {
    // reassemble the PMT section from its packets
    let mut section: Vec<u8> = Vec::new();
    for p in psi.chunks_exact(188) {
        if p[0] != 0x47 || ts_pid(p) == 0 {
            continue;
        }
        let off = ts_payload(p)?;
        if p[1] & 0x40 != 0 {
            let s = off + 1 + p[off] as usize;
            if s >= 188 {
                return None;
            }
            section = p[s..].to_vec();
        } else if !section.is_empty() {
            section.extend_from_slice(&p[off..]);
        }
    }
    if section.len() < 12 || section[0] != 0x02 {
        return None;
    }
    let len = (((section[1] & 0x0f) as usize) << 8) | section[2] as usize;
    let end = (3 + len).saturating_sub(4).min(section.len());
    let pinfo = (((section[10] & 0x0f) as usize) << 8) | section[11] as usize;
    let mut i = 12 + pinfo;
    while i + 5 <= end {
        let stype = section[i];
        let pid = (((section[i + 1] & 0x1f) as u16) << 8) | section[i + 2] as u16;
        let ilen = (((section[i + 3] & 0x0f) as usize) << 8) | section[i + 4] as usize;
        let desc = &section[(i + 5).min(end)..(i + 5 + ilen).min(end)];
        let has = |tag: u8| {
            let mut j = 0;
            while j + 2 <= desc.len() {
                if desc[j] == tag {
                    return true;
                }
                j += 2 + desc[j + 1] as usize;
            }
            false
        };
        let fmt = match stype {
            0x81 => Some("ac3"),
            0x87 => Some("eac3"),
            0x0f => Some("aac"),
            0x03 | 0x04 => Some("mp3"),
            0x06 if has(0x6a) || has(0x81) => Some("ac3"),
            0x06 if has(0x7a) || has(0xcc) => Some("eac3"),
            _ => None,
        };
        let is_audio = fmt.is_some() || matches!(stype, 0x11);
        if is_audio {
            // LATM AAC (0x11) has no raw demuxer: let ffmpeg read the TS instead
            return fmt.map(|f| (pid, f));
        }
        i += 5 + ilen;
    }
    None
}

/// Pulls one elementary stream out of MPEG-TS as its packets arrive, starting at the first
/// PES header (whose timestamp it records). ffmpeg's TS demuxer only hands audio on once a
/// whole PES has arrived (about 0.25 s of broadcast AC-3); this lets decoding start at once.
pub struct EsExtractor {
    pid: u16,
    ts: TsReader,
    started: bool,
    /// Presentation time of the first byte emitted, in seconds (90 kHz clock).
    pub first_pts: Option<f64>,
}

impl EsExtractor {
    pub fn new(pid: u16) -> Self {
        EsExtractor { pid, ts: TsReader::default(), started: false, first_pts: None }
    }

    pub fn feed(&mut self, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let (pid, started, first_pts) = (self.pid, &mut self.started, &mut self.first_pts);
        self.ts.push(data, |p| {
            if ts_pid(p) != pid {
                return;
            }
            let Some(mut off) = ts_payload(p) else { return };
            if p[1] & 0x40 != 0 {
                // PES header: 00 00 01 id len(2) flags(2) header_len, optional PTS
                let h = &p[off..];
                if h.len() < 9 || h[..3] != [0, 0, 1] {
                    return;
                }
                if !*started {
                    if h[7] & 0x80 == 0 || h.len() < 14 {
                        return; // wait for a PES with a timestamp
                    }
                    let pts = (((h[9] as u64 >> 1) & 7) << 30) | ((h[10] as u64) << 22) | ((h[11] as u64 >> 1) << 15) | ((h[12] as u64) << 7) | (h[13] as u64 >> 1);
                    *first_pts = Some(pts as f64 / 90000.0);
                    *started = true;
                }
                off += 9 + h[8] as usize;
                if off >= 188 {
                    return;
                }
            } else if !*started {
                return;
            }
            out.extend_from_slice(&p[off..]);
        });
        out
    }
}

/// Watches MPEG-TS packets for the PAT and the PMT it points to (the stream's table of
/// contents). ffmpeg can't use any audio or video until it has seen them, and broadcasters
/// repeat them only every few hundred ms; handing them over first lets ffmpeg start on the
/// bytes already received instead of waiting (and probing) for the next copy.
#[derive(Default)]
struct PsiScanner {
    ts: TsReader,
    pat: Option<Vec<u8>>,
    pmt_pid: Option<u16>,
    pmt: Vec<u8>,
    pmt_need: usize,
    pmt_have: usize,
}

impl PsiScanner {
    /// Feed stream bytes; returns PAT + PMT packets once both have been seen in full.
    fn feed(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let mut ts = std::mem::take(&mut self.ts);
        let mut found = None;
        ts.push(data, |p| {
            if let Some(psi) = self.packet(p) {
                found = Some(psi);
            }
        });
        self.ts = ts;
        found
    }

    fn packet(&mut self, p: &[u8]) -> Option<Vec<u8>> {
        let pid = ts_pid(p);
        let pusi = p[1] & 0x40 != 0;
        let payload = ts_payload(p)?;
        if pid == 0 && pusi {
            let s = payload + 1 + p[payload] as usize; // skip pointer field
            if s + 12 > 188 {
                return None;
            }
            let len = (((p[s + 1] & 0x0f) as usize) << 8) | p[s + 2] as usize;
            let end = (s + 3 + len).saturating_sub(4).min(188);
            let mut i = s + 8;
            while i + 4 <= end {
                let prog = ((p[i] as u16) << 8) | p[i + 1] as u16;
                if prog != 0 {
                    let pmt = (((p[i + 2] & 0x1f) as u16) << 8) | p[i + 3] as u16;
                    if self.pmt_pid != Some(pmt) {
                        self.pmt_pid = Some(pmt);
                        self.pmt.clear();
                        self.pmt_need = 0;
                    }
                    break;
                }
                i += 4;
            }
            self.pat = Some(p.to_vec());
            return None;
        }
        if Some(pid) != self.pmt_pid {
            return None;
        }
        if pusi {
            let s = payload + 1 + p[payload] as usize;
            if s + 3 > 188 {
                return None;
            }
            let len = (((p[s + 1] & 0x0f) as usize) << 8) | p[s + 2] as usize;
            self.pmt = p.to_vec();
            self.pmt_need = 3 + len;
            self.pmt_have = 188 - s;
        } else if self.pmt_need > 0 && self.pmt_have < self.pmt_need {
            self.pmt.extend_from_slice(p);
            self.pmt_have += 188 - payload;
        } else {
            return None;
        }
        if self.pmt_need > 0 && self.pmt_have >= self.pmt_need {
            let mut out = self.pat.clone()?;
            out.extend_from_slice(&self.pmt);
            return Some(out);
        }
        None
    }
}

fn tees() -> &'static Mutex<HashMap<String, Tee>> {
    static T: OnceLock<Mutex<HashMap<String, Tee>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Subscribe to a live HTTP stream. The first subscriber opens the connection; it closes
/// (freeing the tuner) once every subscriber has gone away.
pub fn subscribe(url: &str) -> Result<Receiver<Chunk>> {
    let (tx, rx) = bounded::<Chunk>(4096);
    let mut map = tees().lock();
    if let Some(t) = map.get(url) {
        let mut subs = t.subs.lock();
        if !subs.is_empty() {
            // A late joiner gets the stream's tables first so ffmpeg can start right away.
            if let Some(psi) = t.psi.lock().clone() {
                let _ = tx.try_send(psi);
            }
            subs.push(tx);
            return Ok(rx);
        }
    }
    trace("tune");
    let mut stream = http_open(url, Duration::from_secs(8))?;
    trace("tuner connected");
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let subs = Arc::new(Mutex::new(vec![tx]));
    let psi_slot = Arc::new(Mutex::new(None));
    map.insert(url.to_string(), Tee { subs: subs.clone(), psi: psi_slot.clone() });
    drop(map);
    let key = url.to_string();
    std::thread::Builder::new().name("live-tee".into()).spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        let mut first = true;
        let mut scanner = PsiScanner::default();
        // Until the tables have been seen, hold the bytes back (then send tables + backlog).
        let mut backlog: Option<Vec<u8>> = Some(Vec::new());
        let started = Instant::now();
        loop {
            let n = match stream.read(&mut buf) {
                Ok(0) | Err(_) => {
                    if first {
                        *STREAM_ERROR.lock() = Some((key.clone(), NO_DATA.to_string()));
                    }
                    break;
                }
                Ok(n) => n,
            };
            if first {
                first = false;
                trace("first stream bytes");
            }
            let found = scanner.feed(&buf[..n]);
            if let Some(psi) = &found {
                *psi_slot.lock() = Some(Arc::new(psi.clone()));
            }
            let chunk: Chunk = match backlog.take() {
                Some(mut held) => {
                    held.extend_from_slice(&buf[..n]);
                    match found {
                        Some(mut psi) => {
                            trace("stream tables found");
                            psi.extend_from_slice(&held);
                            Arc::new(psi)
                        }
                        // not a TS we understand, or tables never came: pass it through
                        None if started.elapsed() > Duration::from_millis(1500) || held.len() > 4 << 20 => Arc::new(held),
                        None => {
                            backlog = Some(held);
                            continue;
                        }
                    }
                }
                None => Arc::new(buf[..n].to_vec()),
            };
            let mut s = subs.lock();
            s.retain(|tx| match tx.try_send(chunk.clone()) {
                Ok(()) | Err(TrySendError::Full(_)) => true, // slow consumer: drop this chunk
                Err(TrySendError::Disconnected(_)) => false,
            });
            if s.is_empty() {
                break;
            }
        }
        subs.lock().clear();
        let mut map = tees().lock();
        if map.get(&key).map(|t| Arc::ptr_eq(&t.subs, &subs)).unwrap_or(false) {
            map.remove(&key);
        }
    })?;
    Ok(rx)
}

/// Pump a subscription into a child process's stdin until either side closes.
pub fn feed_child(rx: Receiver<Chunk>, mut stdin: std::process::ChildStdin) {
    std::thread::spawn(move || {
        while let Ok(c) = rx.recv() {
            if stdin.write_all(&c).is_err() {
                break;
            }
        }
    });
}

/// Like `feed_child`, writing `first` (already taken from the subscription) before the rest.
pub fn feed_child_after(first: Chunk, rx: Receiver<Chunk>, mut stdin: std::process::ChildStdin) {
    std::thread::spawn(move || {
        if stdin.write_all(&first).is_err() {
            return;
        }
        while let Ok(c) = rx.recv() {
            if stdin.write_all(&c).is_err() {
                break;
            }
        }
    });
}

/// Pump one elementary stream (see `EsExtractor`) out of a subscription into a child's stdin.
/// `first_pts` receives the stream time of the first byte written.
pub fn feed_child_es(first: Chunk, rx: Receiver<Chunk>, pid: u16, first_pts: Arc<Mutex<Option<f64>>>, mut stdin: std::process::ChildStdin) {
    std::thread::spawn(move || {
        let mut ex = EsExtractor::new(pid);
        let mut chunk = first;
        loop {
            let es = ex.feed(&chunk);
            if !es.is_empty() {
                if first_pts.lock().is_none() {
                    *first_pts.lock() = ex.first_pts;
                }
                if stdin.write_all(&es).is_err() {
                    break;
                }
            }
            match rx.recv() {
                Ok(c) => chunk = c,
                Err(_) => break,
            }
        }
    });
}

/// Like `feed_child`, but connects to the stream on a background thread (never blocks the caller).
pub fn feed_child_url(url: String, stdin: std::process::ChildStdin) {
    std::thread::spawn(move || match subscribe(&url) {
        Ok(rx) => {
            let mut stdin = stdin;
            while let Ok(c) = rx.recv() {
                if stdin.write_all(&c).is_err() {
                    break;
                }
            }
        }
        Err(e) => eprintln!("rustyamp: live stream: {e}"),
    });
}

/// ffmpeg input options for live MPEG-TS: probe just enough to find the streams.
/// The tee sends the stream tables first, so a small probe is enough; pick streams with
/// explicit `-map`s, since ffmpeg may not know their parameters yet when it opens the input.
/// (At SD bit rates, 2 Mbit/s, every 100 KB of probing costs 0.4 s.)
pub const LIVE_INPUT_ARGS: &[&str] = &["-probesize", "16384", "-analyzeduration", "100000", "-fflags", "+nobuffer+discardcorrupt", "-f", "mpegts"];

/// Debug timing (RUSTYAMP_AV_DEBUG): seconds since the last tune started.
pub fn trace(what: &str) {
    static T0: OnceLock<Mutex<Instant>> = OnceLock::new();
    let t0 = T0.get_or_init(|| Mutex::new(Instant::now()));
    if what == "tune" {
        *t0.lock() = Instant::now();
    }
    if std::env::var_os("RUSTYAMP_AV_DEBUG").is_some() {
        eprintln!("trace {:6.3}s {what}", t0.lock().elapsed().as_secs_f64());
    }
}

pub fn is_stream(p: &str) -> bool {
    p.starts_with("http://") || p.starts_with("https://") || p.starts_with("rtsp://") || p.starts_with("udp://")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_zlib() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn discover_packet_layout() {
        let p = discover_packet();
        assert_eq!(&p[..4], &[0x00, 0x02, 0x00, 0x0C]);
        assert_eq!(p.len(), 4 + 12 + 4);
        let crc = crc32(&p[..p.len() - 4]);
        assert_eq!(&p[p.len() - 4..], &crc.to_le_bytes());
    }

    #[test]
    fn parses_reply_base_url() {
        let url = b"http://10.0.0.5:80";
        let mut payload = vec![0x01, 0x04, 0, 0, 0, 1, 0x2A, url.len() as u8];
        payload.extend_from_slice(url);
        let mut pkt = vec![0x00, 0x03];
        pkt.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&payload);
        pkt.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(parse_reply(&pkt), Some(Some("http://10.0.0.5:80".to_string())));
    }

    fn ts_packet(pid: u16, pusi: bool, payload: &[u8]) -> Vec<u8> {
        let mut p = vec![0x47, ((pid >> 8) as u8 & 0x1f) | if pusi { 0x40 } else { 0 }, pid as u8, 0x10];
        p.extend_from_slice(payload);
        p.resize(188, 0xff);
        p
    }

    #[test]
    fn psi_scanner_finds_tables_mid_stream() {
        // PAT: program 1 -> PMT on PID 0x100
        let pat = ts_packet(0, true, &[0, 0x00, 0xb0, 13, 0, 1, 0xc1, 0, 0, 0, 1, 0xe1, 0x00, 0, 0, 0, 0]);
        // PMT: section_length 18 (one video stream)
        let pmt = ts_packet(0x100, true, &[0, 0x02, 0xb0, 18, 0, 1, 0xc1, 0, 0, 0xe1, 0x01, 0xf0, 0, 0x02, 0xe1, 0x01, 0xf0, 0, 0, 0, 0, 0]);
        let video = ts_packet(0x101, true, &[0, 0, 1, 0xe0]);
        let mut stream = vec![0x12, 0x34, 0x56]; // joined mid-packet
        stream.extend(video.clone());
        stream.extend(video.clone());
        stream.extend(pat.clone());
        stream.extend(video.clone());
        stream.extend(pmt.clone());
        stream.extend(video);
        let mut sc = PsiScanner::default();
        let mut found = None;
        for chunk in stream.chunks(100) {
            if let Some(f) = sc.feed(chunk) {
                found = Some(f);
            }
        }
        let f = found.expect("tables found");
        assert_eq!(f.len(), 376);
        assert_eq!(&f[..188], &pat[..]);
        assert_eq!(&f[188..], &pmt[..]);
    }

    #[test]
    fn finds_first_audio_and_extracts_it() {
        let pat = ts_packet(0, true, &[0, 0x00, 0xb0, 13, 0, 1, 0xc1, 0, 0, 0, 1, 0xe1, 0x00, 0, 0, 0, 0]);
        // PMT: video 0x101 (MPEG-2), audio 0x102 (ATSC AC-3, type 0x81), audio 0x103
        let pmt = ts_packet(
            0x100,
            true,
            &[0, 0x02, 0xb0, 28, 0, 1, 0xc1, 0, 0, 0xe1, 0x01, 0xf0, 0, 0x02, 0xe1, 0x01, 0xf0, 0, 0x81, 0xe1, 0x02, 0xf0, 0, 0x81, 0xe1, 0x03, 0xf0, 0, 0, 0, 0, 0],
        );
        let mut psi = pat.clone();
        psi.extend(pmt);
        assert_eq!(first_audio_stream(&psi), Some((0x102, "ac3")));

        // a continuation packet before the first PES header is skipped
        let mut stream = ts_packet(0x102, false, &[9, 9, 9]);
        // PES with PTS = 90000 * 2 (2.0 s): 0x21 0x00 0x0b 0x5f 0x91 -> fields per spec
        let pts: u64 = 180000;
        let pes_hdr = [
            0, 0, 1, 0xbd, 0, 0, 0x80, 0x80, 5,
            0x21 | (((pts >> 30) as u8 & 7) << 1),
            (pts >> 22) as u8,
            (((pts >> 15) as u8) << 1) | 1,
            (pts >> 7) as u8,
            ((pts as u8) << 1) | 1,
            0x0b, 0x77, 0xaa,
        ];
        stream.extend(ts_packet(0x102, true, &pes_hdr));
        stream.extend(ts_packet(0x101, true, &[0, 0, 1, 0xe0]));
        stream.extend(ts_packet(0x102, false, &[0x55; 184]));
        let mut ex = EsExtractor::new(0x102);
        let mut out = Vec::new();
        for c in stream.chunks(77) {
            out.extend(ex.feed(c));
        }
        assert_eq!(ex.first_pts, Some(2.0));
        assert_eq!(&out[..3], &[0x0b, 0x77, 0xaa]);
        // rest of the first payload (padding) + the whole continuation payload
        assert_eq!(out.len(), (188 - 4 - 14) + 184);
    }

    #[test]
    fn finds_channels() {
        let mk = |n: &str, name: &str| Channel { number: n.into(), name: name.into(), ..Default::default() };
        let chs = vec![mk("3", "WPTV"), mk("5.1", "PBS Kids"), mk("12", "QVC")];
        assert_eq!(find_channel(&chs, "5.1").unwrap().name, "PBS Kids");
        assert_eq!(find_channel(&chs, "qvc").unwrap().number, "12");
        assert_eq!(find_channel(&chs, "kids").unwrap().number, "5.1");
        assert!(find_channel(&chs, "nope").is_none());
    }

    #[test]
    fn parses_urls() {
        let u = parse_url("http://hdhr.local:5004/auto/v3").unwrap();
        assert_eq!((u.host.as_str(), u.port, u.path.as_str()), ("hdhr.local", 5004, "/auto/v3"));
    }
}
