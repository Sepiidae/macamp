//! Media shared by other devices on the local network.
//!
//! * **DLNA / UPnP AV media servers** (NAS boxes, smart TVs, Plex, Jellyfin, Emby, MiniDLNA,
//!   Windows media sharing): found with SSDP (multicast M-SEARCH to 239.255.255.250:1900),
//!   described by their device description XML, and browsed with the ContentDirectory
//!   `Browse` SOAP action, which returns DIDL-Lite. Items carry plain HTTP URLs that ffmpeg plays.
//! * **File shares** (SMB, NFS, AFP) announced over mDNS / DNS-SD (Bonjour): listed so they can be
//!   mounted by the operating system and then added to the library like any folder.
//!
//! Queue entries for server items are stored as `dlna+http://…` so they are told apart from live
//! streams: they are on-demand files, with a length, and can be seeked.

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const PREFIX: &str = "dlna+";

/// The HTTP URL of a `dlna+http://…` queue path, or `None` for anything else.
pub fn remote_url(p: &str) -> Option<&str> {
    p.strip_prefix(PREFIX).filter(|u| u.starts_with("http://") || u.starts_with("https://"))
}

pub fn is_remote(p: &Path) -> bool {
    remote_url(&p.to_string_lossy()).is_some()
}

/// What ffmpeg/ffprobe should open for a queue path: the HTTP URL for server items.
pub fn target(p: &Path) -> PathBuf {
    match remote_url(&p.to_string_lossy()) {
        Some(u) => PathBuf::from(u),
        None => p.to_path_buf(),
    }
}

pub fn queue_path(url: &str) -> PathBuf {
    PathBuf::from(format!("{PREFIX}{url}"))
}

// ---- data ------------------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct Server {
    /// UPnP UDN (`uuid:…`), stable across restarts.
    pub id: String,
    pub name: String,
    pub manufacturer: String,
    pub model: String,
    /// Device description URL from SSDP.
    pub location: String,
    /// ContentDirectory control URL (absolute).
    pub control_url: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Folder,
    Audio,
    Video,
    Image,
    #[default]
    Other,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct Item {
    pub id: String,
    pub parent_id: String,
    pub title: String,
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mime: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub artist: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub album: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// A live broadcast (TV channel, radio station) rather than a file: played like live TV.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live: bool,
}

impl Item {
    pub fn playable(&self) -> bool {
        self.url.is_some() && matches!(self.kind, Kind::Audio | Kind::Video)
    }

    /// A play-queue entry for this item (`None` for folders and non-media).
    pub fn entry(&self) -> Option<crate::playlist::Entry> {
        if !self.playable() {
            return None;
        }
        let url = self.url.as_deref()?;
        Some(crate::playlist::Entry {
            // Live items use the plain URL, which takes the live-stream path (shared tuner, no seeking).
            path: if self.live { PathBuf::from(url) } else { queue_path(url) },
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            duration: self.duration,
            is_video: self.kind == Kind::Video,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct Share {
    /// Service instance name, e.g. "Family NAS".
    pub name: String,
    /// smb, nfs or afp.
    pub kind: String,
    pub host: String,
    pub hostname: String,
    pub port: u16,
    pub url: String,
}

// ---- small HTTP/1.1 client (LAN only) --------------------------------------------------------

fn http(method: &str, url: &str, headers: &[(&str, &str)], body: &[u8], timeout: Duration) -> Result<(u16, Vec<u8>)> {
    let u = crate::tv::parse_url(url)?;
    let addr = crate::tv::resolve(&u.host, u.port)?;
    let mut s = TcpStream::connect_timeout(&addr, timeout).with_context(|| format!("connecting to {url}"))?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    let mut req = format!(
        "{method} {} HTTP/1.1\r\nHost: {}:{}\r\nUser-Agent: RustyAmp/{} UPnP/1.0 DLNADOC/1.50\r\nConnection: close\r\n",
        u.path,
        u.host,
        u.port,
        env!("CARGO_PKG_VERSION")
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if method != "GET" {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes())?;
    s.write_all(body)?;

    let mut data = Vec::new();
    let mut buf = [0u8; 16384];
    let mut head_end = None;
    let mut content_len: Option<usize> = None;
    let mut chunked = false;
    loop {
        let n = match s.read(&mut buf) {
            Ok(n) => n,
            // Some servers ignore "Connection: close"; stop if we already have a whole body.
            Err(e) if head_end.is_some() && matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => break,
            Err(e) => return Err(e.into()),
        };
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        if data.len() > 64 << 20 {
            return Err(anyhow!("response from {url} is too large"));
        }
        if head_end.is_none() {
            if let Some(i) = find(&data, b"\r\n\r\n") {
                head_end = Some(i + 4);
                let head = String::from_utf8_lossy(&data[..i]).to_ascii_lowercase();
                for l in head.lines() {
                    if let Some(v) = l.strip_prefix("content-length:") {
                        content_len = v.trim().parse().ok();
                    }
                    if l.starts_with("transfer-encoding:") && l.contains("chunked") {
                        chunked = true;
                    }
                }
            }
        }
        if let Some(h) = head_end {
            let body = &data[h..];
            if !chunked && content_len.is_some_and(|cl| body.len() >= cl) {
                break;
            }
            if chunked && (body.ends_with(b"\r\n0\r\n\r\n") || body == b"0\r\n\r\n") {
                break;
            }
        }
    }
    let h = head_end.ok_or_else(|| anyhow!("no HTTP response from {url}"))?;
    let status = String::from_utf8_lossy(&data[..h]);
    let code: u16 = status.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let mut body = data[h..].to_vec();
    if chunked {
        body = dechunk(&body);
    } else if let Some(cl) = content_len {
        body.truncate(cl);
    }
    Ok((code, body))
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn dechunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(i) = find(b, b"\r\n") {
        let size_str = String::from_utf8_lossy(&b[..i]);
        let size = usize::from_str_radix(size_str.split(';').next().unwrap_or("").trim(), 16).unwrap_or(0);
        if size == 0 {
            break;
        }
        let start = i + 2;
        let end = (start + size).min(b.len());
        out.extend_from_slice(&b[start..end]);
        b = &b[(end + 2).min(b.len())..];
    }
    out
}

fn http_get(url: &str) -> Result<String> {
    let (code, body) = http("GET", url, &[], &[], Duration::from_secs(4))?;
    if !(200..300).contains(&code) {
        return Err(anyhow!("HTTP {code} from {url}"));
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// Resolve a possibly relative URL from a device description against `base`.
pub fn join_url(base: &str, rel: &str) -> String {
    let rel = rel.trim();
    if rel.starts_with("http://") || rel.starts_with("https://") {
        return rel.to_string();
    }
    let (scheme, rest) = base.split_once("://").unwrap_or(("http", base));
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if rel.starts_with('/') {
        format!("{scheme}://{hostport}{rel}")
    } else {
        let dir = &path[..path.rfind('/').map(|i| i + 1).unwrap_or(path.len())];
        format!("{scheme}://{hostport}{dir}{rel}")
    }
}

// ---- SSDP discovery --------------------------------------------------------------------------

const SSDP_ADDR: &str = "239.255.255.250:1900";
const MEDIA_SERVER: &str = "urn:schemas-upnp-org:device:MediaServer:1";

fn msearch(st: &str) -> String {
    format!("M-SEARCH * HTTP/1.1\r\nHOST: {SSDP_ADDR}\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {st}\r\nUSER-AGENT: RustyAmp/{} UPnP/1.1\r\n\r\n", env!("CARGO_PKG_VERSION"))
}

/// The LOCATION header of an SSDP reply or NOTIFY.
fn parse_ssdp(msg: &str) -> Option<String> {
    let mut lines = msg.lines();
    let first = lines.next()?;
    if !(first.starts_with("HTTP/1.1 200") || first.starts_with("NOTIFY")) {
        return None;
    }
    lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("location"))
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| v.starts_with("http://"))
}

/// One UDP socket per IPv4 network interface, each sending multicast out of its own interface.
/// Binding to an address isn't enough: multicast follows the default route (often a VPN tunnel)
/// unless IP_MULTICAST_IF names the interface.
fn multicast_sockets() -> Vec<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let mut ips: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
            _ => None,
        })
        .collect();
    ips.dedup();
    let mut out = Vec::new();
    for ip in ips {
        let Ok(s) = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)) else { continue };
        let ok = s.bind(&SocketAddr::new(IpAddr::V4(ip), 0).into()).is_ok() && s.set_multicast_if_v4(&ip).is_ok();
        if !ok {
            continue;
        }
        let _ = s.set_multicast_ttl_v4(4);
        let _ = s.set_read_timeout(Some(Duration::from_millis(20)));
        out.push(UdpSocket::from(s));
    }
    if out.is_empty() {
        if let Ok(s) = UdpSocket::bind("0.0.0.0:0") {
            let _ = s.set_multicast_ttl_v4(4);
            let _ = s.set_read_timeout(Some(Duration::from_millis(20)));
            out.push(s);
        }
    }
    out
}

/// `RUSTYAMP_LAN=off` turns off searching the network (SSDP, mDNS, HDHomeRun broadcasts):
/// only devices saved from earlier searches are used. For tests, demos and screenshots.
pub fn lan_off() -> bool {
    std::env::var("RUSTYAMP_LAN").is_ok_and(|v| v.eq_ignore_ascii_case("off") || v == "0")
}

/// Find UPnP media servers. Takes about `wait` (2.5 s is plenty for most networks).
pub fn discover(wait: Duration) -> Vec<Server> {
    if lan_off() {
        return known_servers();
    }
    let mut locations: Vec<String> = Vec::new();
    let sockets = multicast_sockets();
    for round in 0..2 {
        for s in &sockets {
            for st in [MEDIA_SERVER, "urn:schemas-upnp-org:service:ContentDirectory:1", "upnp:rootdevice"] {
                let _ = s.send_to(msearch(st).as_bytes(), SSDP_ADDR);
            }
        }
        let deadline = Instant::now() + if round == 0 { Duration::from_millis(400) } else { wait };
        let mut buf = [0u8; 4096];
        while Instant::now() < deadline {
            for s in &sockets {
                while let Ok((n, _)) = s.recv_from(&mut buf) {
                    if let Some(loc) = parse_ssdp(&String::from_utf8_lossy(&buf[..n])) {
                        if !locations.contains(&loc) {
                            locations.push(loc);
                        }
                    }
                }
            }
        }
    }
    // Fetch the descriptions in parallel; keep devices that have a ContentDirectory.
    let found: Vec<Server> = std::thread::scope(|sc| {
        let hs: Vec<_> = locations.iter().map(|l| sc.spawn(move || describe(l).ok().flatten())).collect();
        hs.into_iter().filter_map(|h| h.join().ok().flatten()).collect()
    });
    let mut out: Vec<Server> = Vec::new();
    for s in found {
        if !out.iter().any(|x| x.id == s.id) {
            out.push(s);
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    save_servers(&out);
    out
}

/// Fetch a device description; `Ok(None)` if the device has no media server in it.
pub fn describe(location: &str) -> Result<Option<Server>> {
    Ok(parse_description(&http_get(location)?, location))
}

fn child_text<'a>(n: roxmltree::Node<'a, '_>, name: &str) -> &'a str {
    n.children().find(|c| c.tag_name().name() == name).and_then(|c| c.text()).unwrap_or("").trim()
}

pub fn parse_description(xml: &str, location: &str) -> Option<Server> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let root = doc.root_element();
    let base = match child_text(root, "URLBase") {
        "" => location.to_string(),
        b => b.to_string(),
    };
    // Prefer a MediaServer device; otherwise any device with a ContentDirectory service.
    let devices: Vec<_> = root.descendants().filter(|n| n.tag_name().name() == "device").collect();
    let cd_of = |d: &roxmltree::Node| -> Option<String> {
        let list = d.children().find(|c| c.tag_name().name() == "serviceList")?;
        list.children()
            .filter(|s| s.tag_name().name() == "service")
            .find(|s| child_text(*s, "serviceType").contains(":service:ContentDirectory:"))
            .map(|s| child_text(s, "controlURL").to_string())
            .filter(|c| !c.is_empty())
    };
    let pick = devices
        .iter()
        .filter(|d| child_text(**d, "deviceType").contains(":device:MediaServer:"))
        .find_map(|d| cd_of(d).map(|c| (*d, c)))
        .or_else(|| devices.iter().find_map(|d| cd_of(d).map(|c| (*d, c))))?;
    let (d, control) = pick;
    let name = match child_text(d, "friendlyName") {
        "" => crate::tv::parse_url(location).map(|u| u.host).unwrap_or_default(),
        n => n.to_string(),
    };
    Some(Server {
        id: match child_text(d, "UDN") {
            "" => location.to_string(),
            u => u.to_string(),
        },
        name,
        manufacturer: child_text(d, "manufacturer").to_string(),
        model: child_text(d, "modelName").to_string(),
        location: location.to_string(),
        control_url: join_url(&base, &control),
    })
}

fn servers_path() -> PathBuf {
    crate::util::data_dir().join("media_servers.json")
}

fn save_servers(s: &[Server]) {
    if !s.is_empty() {
        if let Ok(j) = serde_json::to_string_pretty(s) {
            let _ = std::fs::write(servers_path(), j);
        }
    }
}

/// Servers found by the last discovery (shown at once while a new search runs).
pub fn known_servers() -> Vec<Server> {
    std::fs::read_to_string(servers_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Find a server by name (case-insensitive, substring) or id among the known ones,
/// discovering again if needed.
pub fn find_server(q: &str) -> Result<Server> {
    let ql = q.to_lowercase();
    let pick = |list: &[Server]| {
        list.iter()
            .find(|s| s.id == q || s.name.to_lowercase() == ql)
            .or_else(|| list.iter().find(|s| s.name.to_lowercase().contains(&ql)))
            .cloned()
    };
    if let Some(s) = pick(&known_servers()) {
        return Ok(s);
    }
    pick(&discover(Duration::from_millis(2500))).ok_or_else(|| anyhow!("no media server matching '{q}'"))
}

// ---- ContentDirectory browsing ---------------------------------------------------------------

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn soap_browse(server: &Server, id: &str, flag: &str, start: u32, count: u32) -> Result<(String, u32)> {
    let body = format!(
        concat!(
            r#"<?xml version="1.0" encoding="utf-8"?>"#,
            r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/">"#,
            r#"<s:Body><u:Browse xmlns:u="urn:schemas-upnp-org:service:ContentDirectory:1">"#,
            "<ObjectID>{}</ObjectID><BrowseFlag>{}</BrowseFlag><Filter>*</Filter>",
            "<StartingIndex>{}</StartingIndex><RequestedCount>{}</RequestedCount><SortCriteria></SortCriteria>",
            "</u:Browse></s:Body></s:Envelope>"
        ),
        xml_escape(id),
        flag,
        start,
        count
    );
    let (code, resp) = http(
        "POST",
        &server.control_url,
        &[
            ("Content-Type", "text/xml; charset=\"utf-8\""),
            ("SOAPAction", "\"urn:schemas-upnp-org:service:ContentDirectory:1#Browse\""),
        ],
        body.as_bytes(),
        Duration::from_secs(15),
    )?;
    let text = String::from_utf8_lossy(&resp);
    let doc = roxmltree::Document::parse(&text).map_err(|e| anyhow!("bad reply from {}: {e}", server.name))?;
    if code != 200 {
        let fault = doc
            .descendants()
            .find(|n| n.tag_name().name() == "errorDescription")
            .and_then(|n| n.text())
            .unwrap_or("request failed");
        return Err(anyhow!("{} says: {fault} (HTTP {code})", server.name));
    }
    let get = |name: &str| doc.descendants().find(|n| n.tag_name().name() == name).and_then(|n| n.text()).unwrap_or("").to_string();
    let total = get("TotalMatches").trim().parse().unwrap_or(0);
    Ok((get("Result"), total))
}

/// The children of a folder (`"0"` is the server's root). Fetches pages of 200, up to `limit`.
pub fn browse(server: &Server, id: &str, limit: usize) -> Result<Vec<Item>> {
    let mut out = Vec::new();
    loop {
        let (didl, total) = soap_browse(server, id, "BrowseDirectChildren", out.len() as u32, 200)?;
        let page = parse_didl(&didl, &server.control_url)?;
        let got = page.len();
        out.extend(page);
        if got == 0 || out.len() >= total as usize || out.len() >= limit {
            break;
        }
    }
    out.truncate(limit);
    Ok(out)
}

/// One object by id (a folder or an item).
pub fn metadata(server: &Server, id: &str) -> Result<Item> {
    let (didl, _) = soap_browse(server, id, "BrowseMetadata", 0, 1)?;
    parse_didl(&didl, &server.control_url)?.into_iter().next().ok_or_else(|| anyhow!("no object '{id}' on {}", server.name))
}

/// The playable items under a folder, descending into sub-folders up to `depth` levels.
pub fn collect(server: &Server, id: &str, depth: u32, limit: usize) -> Result<Vec<Item>> {
    let mut out = Vec::new();
    let mut stack = vec![(id.to_string(), 0u32)];
    while let Some((id, d)) = stack.pop() {
        let mut subfolders = Vec::new();
        for it in browse(server, &id, limit)? {
            if it.kind == Kind::Folder {
                if d < depth {
                    subfolders.push((it.id, d + 1));
                }
            } else if it.playable() {
                out.push(it);
                if out.len() >= limit {
                    return Ok(out);
                }
            }
        }
        // Visit sub-folders in listed order.
        stack.extend(subfolders.into_iter().rev());
    }
    Ok(out)
}

/// "H:MM:SS(.fff)" → seconds.
fn parse_duration(s: &str) -> Option<f64> {
    let mut secs = 0.0;
    for part in s.trim().split(':') {
        secs = secs * 60.0 + part.parse::<f64>().ok()?;
    }
    (secs > 0.0).then_some(secs)
}

/// Some servers use namespace prefixes without declaring them, which a strict XML parser rejects.
fn declare_namespaces(xml: &str) -> String {
    const NS: &[(&str, &str)] = &[
        ("dc", "http://purl.org/dc/elements/1.1/"),
        ("upnp", "urn:schemas-upnp-org:metadata-1-0/upnp/"),
        ("dlna", "urn:schemas-dlna-org:metadata-1-0/"),
        ("sec", "http://www.sec.co.kr/"),
        ("pv", "http://www.pv.com/pvns/"),
    ];
    let Some(i) = xml.find("<DIDL-Lite") else { return xml.to_string() };
    let end = i + "<DIDL-Lite".len();
    let tag_end = xml[end..].find('>').map(|j| end + j).unwrap_or(xml.len());
    let tag = &xml[end..tag_end];
    let mut add = String::new();
    for (p, u) in NS {
        if !tag.contains(&format!("xmlns:{p}=")) {
            add.push_str(&format!(" xmlns:{p}=\"{u}\""));
        }
    }
    format!("{}{add}{}", &xml[..end], &xml[end..])
}

pub fn parse_didl(xml: &str, base: &str) -> Result<Vec<Item>> {
    if xml.trim().is_empty() {
        return Ok(vec![]);
    }
    let fixed;
    let doc = match roxmltree::Document::parse(xml) {
        Ok(d) => d,
        Err(_) => {
            fixed = declare_namespaces(xml);
            roxmltree::Document::parse(&fixed).map_err(|e| anyhow!("unreadable folder listing: {e}"))?
        }
    };
    let mut out = Vec::new();
    for n in doc.root_element().children().filter(|n| n.is_element()) {
        let tag = n.tag_name().name();
        if tag != "container" && tag != "item" {
            continue;
        }
        let class = child_text(n, "class").to_string();
        let mut it = Item {
            id: n.attribute("id").unwrap_or("").to_string(),
            parent_id: n.attribute("parentID").unwrap_or("").to_string(),
            title: child_text(n, "title").to_string(),
            ..Default::default()
        };
        if tag == "container" {
            it.kind = Kind::Folder;
            it.children = n.attribute("childCount").and_then(|c| c.parse().ok());
            out.push(it);
            continue;
        }
        it.kind = if class.starts_with("object.item.audioItem") {
            Kind::Audio
        } else if class.starts_with("object.item.videoItem") {
            Kind::Video
        } else if class.starts_with("object.item.imageItem") {
            Kind::Image
        } else {
            Kind::Other
        };
        it.artist = ["artist", "creator", "albumArtist"]
            .iter()
            .map(|k| child_text(n, k))
            .find(|v| !v.is_empty())
            .unwrap_or("")
            .to_string();
        it.album = child_text(n, "album").to_string();
        it.live = class.contains("Broadcast");
        // The first HTTP resource of the item's own media type is the original file;
        // later ones are usually transcodes or thumbnails.
        let res: Vec<_> = n.children().filter(|c| c.tag_name().name() == "res").collect();
        let mime_of = |r: &roxmltree::Node| r.attribute("protocolInfo").unwrap_or("").split(':').nth(2).unwrap_or("").to_string();
        let want = match it.kind {
            Kind::Audio => "audio/",
            Kind::Video => "video/",
            Kind::Image => "image/",
            _ => "",
        };
        let http_res = |r: &&roxmltree::Node| r.attribute("protocolInfo").unwrap_or("http-get").starts_with("http-get") && r.text().is_some_and(|t| !t.trim().is_empty());
        let pick = res.iter().filter(http_res).find(|r| !want.is_empty() && mime_of(r).starts_with(want)).or_else(|| res.iter().find(http_res));
        if let Some(r) = pick {
            it.url = Some(join_url(base, r.text().unwrap_or("")));
            it.mime = mime_of(r);
            it.duration = r.attribute("duration").and_then(parse_duration);
            it.size = r.attribute("size").and_then(|s| s.parse().ok());
            // Items of class object.item with a media MIME type are still media.
            if it.kind == Kind::Other {
                it.kind = if it.mime.starts_with("audio/") {
                    Kind::Audio
                } else if it.mime.starts_with("video/") {
                    Kind::Video
                } else {
                    Kind::Other
                };
            }
        }
        out.push(it);
    }
    Ok(out)
}

// ---- mDNS / DNS-SD file shares ---------------------------------------------------------------

const SHARE_SERVICES: &[(&str, &str, u16)] = &[
    ("_smb._tcp.local", "smb", 445),
    ("_nfs._tcp.local", "nfs", 2049),
    ("_afpovertcp._tcp.local", "afp", 548),
];

fn dns_query(names: &[&str]) -> Vec<u8> {
    let mut p = vec![0, 0, 0, 0, 0, names.len() as u8, 0, 0, 0, 0, 0, 0];
    for n in names {
        for label in n.split('.') {
            p.push(label.len() as u8);
            p.extend_from_slice(label.as_bytes());
        }
        p.push(0);
        p.extend_from_slice(&[0, 12, 0x80, 1]); // PTR, IN with the unicast-response bit
    }
    p
}

/// Read a (possibly compressed) DNS name at `pos`; returns the name and the position after it.
fn dns_name(msg: &[u8], mut pos: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut end = None;
    for _ in 0..64 {
        let len = *msg.get(pos)? as usize;
        if len == 0 {
            return Some((labels.join("."), end.unwrap_or(pos + 1)));
        }
        if len & 0xC0 == 0xC0 {
            let ptr = ((len & 0x3F) << 8) | *msg.get(pos + 1)? as usize;
            end.get_or_insert(pos + 2);
            pos = ptr;
            continue;
        }
        labels.push(String::from_utf8_lossy(msg.get(pos + 1..pos + 1 + len)?).into_owned());
        pos += 1 + len;
    }
    None
}

#[derive(Default)]
struct DnsAnswers {
    ptr: Vec<(String, String)>,
    srv: HashMap<String, (u16, String)>,
    txt: HashMap<String, Vec<String>>,
    a: HashMap<String, Ipv4Addr>,
}

fn parse_dns(msg: &[u8], out: &mut DnsAnswers) -> Option<()> {
    let count = |i: usize| u16::from_be_bytes([msg[i], msg[i + 1]]) as usize;
    if msg.len() < 12 {
        return None;
    }
    let (qd, records) = (count(4), count(6) + count(8) + count(10));
    let mut pos = 12;
    for _ in 0..qd {
        pos = dns_name(msg, pos)?.1 + 4;
    }
    for _ in 0..records {
        let (name, p) = dns_name(msg, pos)?;
        let h = msg.get(p..p + 10)?;
        let rtype = u16::from_be_bytes([h[0], h[1]]);
        let rdlen = u16::from_be_bytes([h[8], h[9]]) as usize;
        let rd = p + 10;
        let rdata = msg.get(rd..rd + rdlen)?;
        let lname = name.to_lowercase();
        match rtype {
            12 => out.ptr.push((lname, dns_name(msg, rd)?.0)),
            33 if rdlen > 6 => {
                let port = u16::from_be_bytes([rdata[4], rdata[5]]);
                out.srv.insert(lname, (port, dns_name(msg, rd + 6)?.0));
            }
            16 => {
                let mut v = Vec::new();
                let mut i = 0;
                while i < rdata.len() {
                    let l = rdata[i] as usize;
                    if let Some(s) = rdata.get(i + 1..i + 1 + l) {
                        v.push(String::from_utf8_lossy(s).into_owned());
                    }
                    i += 1 + l;
                }
                out.txt.insert(lname, v);
            }
            1 if rdlen == 4 => {
                out.a.insert(lname, Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3]));
            }
            _ => {}
        }
        pos = rd + rdlen;
    }
    Some(())
}

/// Find SMB, NFS and AFP shares announced with Bonjour / Avahi.
pub fn discover_shares(wait: Duration) -> Vec<Share> {
    if lan_off() {
        return vec![];
    }
    let names: Vec<&str> = SHARE_SERVICES.iter().map(|s| s.0).collect();
    let q = dns_query(&names);
    let mut answers = DnsAnswers::default();
    let mut source: HashMap<String, IpAddr> = HashMap::new();
    let sockets = multicast_sockets();
    let deadline = Instant::now() + wait;
    let mut sent = 0;
    let mut buf = [0u8; 9000];
    while Instant::now() < deadline {
        if sent < 2 {
            for s in &sockets {
                let _ = s.send_to(&q, "224.0.0.251:5353");
            }
            sent += 1;
        }
        for s in &sockets {
            while let Ok((n, from)) = s.recv_from(&mut buf) {
                let before: Vec<String> = answers.ptr.iter().map(|p| p.1.clone()).collect();
                if parse_dns(&buf[..n], &mut answers).is_some() {
                    for (_, inst) in &answers.ptr {
                        if !before.contains(inst) {
                            source.entry(inst.to_lowercase()).or_insert(from.ip());
                        }
                    }
                }
            }
        }
    }
    let mut out: Vec<Share> = Vec::new();
    for (svc, inst) in &answers.ptr {
        let Some(&(_, kind, default_port)) = SHARE_SERVICES.iter().find(|s| s.0 == svc) else { continue };
        let key = inst.to_lowercase();
        let suffix = format!(".{svc}");
        let name = inst.strip_suffix(&suffix).or_else(|| inst.strip_suffix(svc)).unwrap_or(inst).to_string();
        let (port, hostname) = answers.srv.get(&key).cloned().unwrap_or((default_port, String::new()));
        let ip = answers
            .a
            .get(&hostname.to_lowercase())
            .map(|a| IpAddr::V4(*a))
            .or_else(|| source.get(&key).copied());
        let Some(ip) = ip else { continue };
        let host = ip.to_string();
        let path = answers
            .txt
            .get(&key)
            .and_then(|t| t.iter().find_map(|kv| kv.strip_prefix("path=").map(String::from)))
            .unwrap_or_default();
        let url = match kind {
            "nfs" => format!("nfs://{host}{}", if path.starts_with('/') { path } else { format!("/{path}") }),
            _ if port != default_port => format!("{kind}://{host}:{port}/"),
            _ => format!("{kind}://{host}/"),
        };
        let sh = Share { name, kind: kind.to_string(), host, hostname: hostname.trim_end_matches('.').to_string(), port, url };
        if !out.iter().any(|x| x.url == sh.url) {
            out.push(sh);
        }
    }
    out.sort_by(|a, b| (a.name.to_lowercase(), &a.kind).cmp(&(b.name.to_lowercase(), &b.kind)));
    out
}

/// Ask the OS to open (mount and show) a share in its file manager.
pub fn open_share(url: &str) -> Result<()> {
    if !(url.starts_with("smb://") || url.starts_with("nfs://") || url.starts_with("afp://")) {
        return Err(anyhow!("not a share address: {url}"));
    }
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let r = {
        // Explorer opens SMB shares as UNC paths.
        let rest = url.split_once("://").map(|x| x.1).unwrap_or(url).trim_end_matches('/');
        let host = rest.split(['/', ':']).next().unwrap_or(rest);
        crate::util::tool_command(Path::new("explorer")).arg(format!("\\\\{host}")).spawn()
    };
    #[cfg(target_os = "android")]
    let r: std::io::Result<()> = Err(std::io::Error::other("Android can't mount network shares for apps; open it in a file manager app that supports SMB"));
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    r.map(|_| ()).map_err(|e| anyhow!("could not open {url}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssdp_reply_location() {
        let m = "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\nLocation: http://192.168.1.5:8200/rootDesc.xml\r\nST: urn:schemas-upnp-org:device:MediaServer:1\r\n\r\n";
        assert_eq!(parse_ssdp(m).as_deref(), Some("http://192.168.1.5:8200/rootDesc.xml"));
        assert_eq!(parse_ssdp("M-SEARCH * HTTP/1.1\r\nLOCATION: http://x/\r\n\r\n"), None);
    }

    #[test]
    fn urls_join() {
        assert_eq!(join_url("http://h:1/a/desc.xml", "/ctl"), "http://h:1/ctl");
        assert_eq!(join_url("http://h:1/a/desc.xml", "ctl/cd"), "http://h:1/a/ctl/cd");
        assert_eq!(join_url("http://h:1", "x"), "http://h:1/x");
        assert_eq!(join_url("http://h:1/a/", "http://o/z"), "http://o/z");
    }

    #[test]
    fn device_description() {
        let xml = r#"<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0"><specVersion><major>1</major></specVersion>
<device><deviceType>urn:schemas-upnp-org:device:MediaServer:1</deviceType>
<friendlyName>Family NAS</friendlyName><manufacturer>Acme</manufacturer><modelName>Box</modelName>
<UDN>uuid:1234</UDN><serviceList>
<service><serviceType>urn:schemas-upnp-org:service:ConnectionManager:1</serviceType><controlURL>/cm</controlURL></service>
<service><serviceType>urn:schemas-upnp-org:service:ContentDirectory:1</serviceType><controlURL>ctl/ContentDir</controlURL></service>
</serviceList></device></root>"#;
        let s = parse_description(xml, "http://10.0.0.9:8200/rootDesc.xml").unwrap();
        assert_eq!(s.name, "Family NAS");
        assert_eq!(s.id, "uuid:1234");
        assert_eq!(s.control_url, "http://10.0.0.9:8200/ctl/ContentDir");
        // A renderer (TV screen) without a ContentDirectory is not a server.
        let tv = xml.replace("ContentDirectory", "AVTransport").replace("MediaServer", "MediaRenderer");
        assert!(parse_description(&tv, "http://10.0.0.9/").is_none());
    }

    #[test]
    fn didl_listing() {
        // Note the undeclared dlna: prefix, which some servers send.
        let xml = r#"<DIDL-Lite xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:upnp="urn:schemas-upnp-org:metadata-1-0/upnp/">
<container id="64" parentID="0" childCount="3" restricted="1"><dc:title>Music &amp; More</dc:title><upnp:class>object.container.storageFolder</upnp:class></container>
<item id="64$1" parentID="64" restricted="1"><dc:title>Song</dc:title><upnp:class>object.item.audioItem.musicTrack</upnp:class>
<upnp:artist>Band</upnp:artist><upnp:album>LP</upnp:album>
<res protocolInfo="http-get:*:image/jpeg:*">/art/1.jpg</res>
<res protocolInfo="http-get:*:audio/mpeg:dlna:DLNA.ORG_PN=MP3" size="4000000" duration="0:03:25.500">http://10.0.0.9:8200/MediaItems/1.mp3</res></item>
<item id="v1" parentID="64"><dc:title>Clip</dc:title><upnp:class>object.item</upnp:class><res protocolInfo="http-get:*:video/mp4:*">/v/1.mp4</res></item>
</DIDL-Lite>"#;
        let items = parse_didl(xml, "http://10.0.0.9:8200/ctl").unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].kind, Kind::Folder);
        assert_eq!(items[0].title, "Music & More");
        assert_eq!(items[0].children, Some(3));
        let song = &items[1];
        assert_eq!(song.kind, Kind::Audio);
        assert_eq!(song.url.as_deref(), Some("http://10.0.0.9:8200/MediaItems/1.mp3"));
        assert_eq!(song.duration, Some(205.5));
        assert_eq!((song.artist.as_str(), song.album.as_str()), ("Band", "LP"));
        // Items round-trip through JSON (MCP -> player) with empty fields left out.
        let back: Item = serde_json::from_value(serde_json::to_value(&items[2]).unwrap()).unwrap();
        assert_eq!(back, items[2]);
        let e = song.entry().unwrap();
        assert!(is_remote(&e.path));
        assert_eq!(target(&e.path), PathBuf::from("http://10.0.0.9:8200/MediaItems/1.mp3"));
        assert_eq!(items[2].kind, Kind::Video);
        assert_eq!(items[2].url.as_deref(), Some("http://10.0.0.9:8200/v/1.mp4"));
        assert!(!items[2].live);

        let tv = r#"<DIDL-Lite xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:upnp="urn:schemas-upnp-org:metadata-1-0/upnp/"><item id="Channels/v2" parentID="Channels" restricted="1"><dc:title>2 WPBT</dc:title><upnp:class>object.item.videoItem.videoBroadcast</upnp:class><res protocolInfo="http-get:*:video/mpeg:DLNA.ORG_PN=MPEG_TS_SD_NA_ISO">http://192.168.68.101:5004/auto/v2</res></item></DIDL-Lite>"#;
        let ch = &parse_didl(tv, "http://192.168.68.101/dms/ContentDirectory").unwrap()[0];
        assert!(ch.live && ch.kind == Kind::Video);
        let e = ch.entry().unwrap();
        assert_eq!(e.path, PathBuf::from("http://192.168.68.101:5004/auto/v2"));
        assert!(crate::tv::is_stream(&e.path.to_string_lossy()) && e.is_video);

        let sloppy = r#"<DIDL-Lite xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/"><item id="1"><dc:title>X</dc:title><upnp:class>object.item.audioItem</upnp:class><res dlna:profileID="x" protocolInfo="http-get:*:audio/flac:*">http://h/x.flac</res></item></DIDL-Lite>"#;
        assert_eq!(parse_didl(sloppy, "http://h/").unwrap()[0].title, "X");
    }

    #[test]
    fn mdns_answers() {
        // Build a response: PTR _smb._tcp.local -> NAS._smb._tcp.local, SRV -> nas.local:445, A.
        fn name(n: &str) -> Vec<u8> {
            let mut v = Vec::new();
            for l in n.split('.') {
                v.push(l.len() as u8);
                v.extend_from_slice(l.as_bytes());
            }
            v.push(0);
            v
        }
        let mut m = vec![0, 0, 0x84, 0, 0, 0, 0, 3, 0, 0, 0, 0];
        let rec = |m: &mut Vec<u8>, n: &str, t: u16, rd: Vec<u8>| {
            m.extend(name(n));
            m.extend(t.to_be_bytes());
            m.extend([0, 1, 0, 0, 0, 120]);
            m.extend((rd.len() as u16).to_be_bytes());
            m.extend(rd);
        };
        rec(&mut m, "_smb._tcp.local", 12, name("Family NAS._smb._tcp.local"));
        let mut srv = vec![0, 0, 0, 0, 1, 189];
        srv.extend(name("nas.local"));
        rec(&mut m, "Family NAS._smb._tcp.local", 33, srv);
        rec(&mut m, "nas.local", 1, vec![192, 168, 1, 20]);
        let mut a = DnsAnswers::default();
        parse_dns(&m, &mut a).unwrap();
        assert_eq!(a.ptr[0].1, "Family NAS._smb._tcp.local");
        assert_eq!(a.srv["family nas._smb._tcp.local"], (445, "nas.local".to_string()));
        assert_eq!(a.a["nas.local"], Ipv4Addr::new(192, 168, 1, 20));
        let q = dns_query(&["_smb._tcp.local"]);
        assert_eq!(dns_name(&q, 12).unwrap().0, "_smb._tcp.local");
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("1:02:03"), Some(3723.0));
        assert_eq!(parse_duration("0:00:00"), None);
        assert_eq!(parse_duration("junk"), None);
    }
}
