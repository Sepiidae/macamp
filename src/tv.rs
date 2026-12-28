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

struct Url {
    host: String,
    port: u16,
    path: String,
}

fn parse_url(url: &str) -> Result<Url> {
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

/// Open a GET request and return the stream positioned at the start of the body.
fn http_open(url: &str, timeout: Duration) -> Result<TcpStream> {
    let u = parse_url(url)?;
    let addr: SocketAddr = (u.host.as_str(), u.port)
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| anyhow!("cannot resolve {}", u.host))?;
    let mut s = TcpStream::connect_timeout(&addr, timeout).with_context(|| format!("connecting to {url}"))?;
    s.set_read_timeout(Some(timeout))?;
    write!(s, "GET {} HTTP/1.0\r\nHost: {}\r\nUser-Agent: MacAmp\r\nConnection: close\r\n\r\n", u.path, u.host)?;
    // Read the header byte-by-byte up to the blank line.
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut b)? == 0 {
            break;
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
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let base_url = Some(s("BaseURL")).filter(|b| !b.is_empty()).unwrap_or_else(|| base.to_string());
    Ok(Device {
        id: s("DeviceID"),
        name: Some(s("FriendlyName")).filter(|n| !n.is_empty()).unwrap_or_else(|| "HDHomeRun".into()),
        model: s("ModelNumber"),
        lineup_url: Some(s("LineupURL")).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("{base_url}/lineup.json")),
        base_url,
        tuners: v["TunerCount"].as_u64().unwrap_or(0) as u32,
    })
}

/// Find HDHomeRun devices on the local network. `extra` may contain hosts/IPs to try directly.
pub fn discover(extra: &[String]) -> Vec<Device> {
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
                if let Some(base) = parse_reply(&buf[..n]) {
                    bases.push(base.unwrap_or_else(|| format!("http://{}", from.ip())));
                }
            }
        }
    }
    bases.push("http://hdhomerun.local".into());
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
            url: c["URL"].as_str().unwrap_or("").to_string(),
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
    std::fs::read_to_string(devices_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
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
            subs.push(tx);
            return Ok(rx);
        }
    }
    let mut stream = http_open(url, Duration::from_secs(8))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let subs = Arc::new(Mutex::new(vec![tx]));
    map.insert(url.to_string(), Tee { subs: subs.clone() });
    drop(map);
    let key = url.to_string();
    std::thread::Builder::new().name("live-tee".into()).spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = match stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let chunk: Chunk = Arc::new(buf[..n].to_vec());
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
