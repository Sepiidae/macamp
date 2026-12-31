//! Automatic updates.
//!
//! Every release publishes `latest.json` next to its installers:
//!
//! ```json
//! { "version": "0.2.0", "notes": "...", "pub_date": "2026-12-28T00:00:00Z",
//!   "platforms": { "windows-x86_64-msi": { "url": "...", "sha256": "..." }, ... } }
//! ```
//!
//! The app fetches it (at most once a day, in the background), and if it names a newer
//! version, offers to download the installer for this platform, checks its SHA-256 and
//! runs it: the MSI on Windows; on macOS it opens the DMG and swaps in the new RustyAmp.app;
//! on Linux the package manager (or a self-replace for the tarball build). Linux users who
//! added the apt/dnf repository, and Homebrew users, get updates through those instead.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const DEFAULT_MANIFEST: &str = "https://github.com/Sepiidae/rustyamp/releases/latest/download/latest.json";
const CHECK_EVERY_SECS: i64 = 20 * 3600;

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub pub_date: String,
    #[serde(default)]
    pub platforms: HashMap<String, Asset>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Asset {
    pub url: String,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct Available {
    pub version: String,
    pub notes: String,
    pub kind: String,
    pub asset: Asset,
}

#[derive(Serialize, Deserialize, Default)]
struct State {
    last_check: i64,
    skipped: Option<String>,
    #[serde(default = "yes")]
    auto_check: bool,
}

fn yes() -> bool {
    true
}

fn state_path() -> PathBuf {
    crate::util::data_dir().join("update.json")
}

fn load_state() -> State {
    std::fs::read_to_string(state_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(State { auto_check: true, ..Default::default() })
}

fn save_state(s: &State) {
    if let Ok(t) = serde_json::to_string_pretty(s) {
        let _ = std::fs::create_dir_all(crate::util::data_dir());
        let _ = std::fs::write(state_path(), t);
    }
}

pub fn auto_check_enabled() -> bool {
    load_state().auto_check
}

pub fn set_auto_check(on: bool) {
    let mut s = load_state();
    s.auto_check = on;
    save_state(&s);
}

pub fn skip_version(v: &str) {
    let mut s = load_state();
    s.skipped = Some(v.to_string());
    save_state(&s);
}

pub fn manifest_url() -> String {
    std::env::var("RUSTYAMP_UPDATE_URL").unwrap_or_else(|_| DEFAULT_MANIFEST.to_string())
}

/// `a` is newer than `b` (both "x.y.z", optional leading v; a pre-release suffix sorts lower).
pub fn is_newer(a: &str, b: &str) -> bool {
    fn parse(v: &str) -> (Vec<u64>, bool) {
        let v = v.trim().trim_start_matches('v');
        let (core, pre) = match v.split_once(['-', '+']) {
            Some((c, _)) => (c, true),
            None => (v, false),
        };
        (core.split('.').map(|p| p.parse().unwrap_or(0)).collect(), pre)
    }
    let (mut x, xp) = parse(a);
    let (mut y, yp) = parse(b);
    let n = x.len().max(y.len()).max(3);
    x.resize(n, 0);
    y.resize(n, 0);
    match x.cmp(&y) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => !xp && yp,
    }
}

/// How this copy was installed, as a manifest platform key.
pub fn platform_key() -> String {
    let arch = if cfg!(target_arch = "aarch64") { "aarch64" } else { "x86_64" };
    if cfg!(target_os = "android") {
        format!("android-{arch}-apk")
    } else if cfg!(windows) {
        format!("windows-{arch}-msi")
    } else if cfg!(target_os = "macos") {
        format!("macos-{arch}-dmg")
    } else {
        let exe = std::env::current_exe().unwrap_or_default();
        let system = exe.starts_with("/usr");
        if system && Path::new("/var/lib/dpkg/status").exists() {
            format!("linux-{arch}-deb")
        } else if system && Path::new("/usr/bin/rpm").exists() {
            format!("linux-{arch}-rpm")
        } else {
            format!("linux-{arch}-tar")
        }
    }
}

fn curl() -> Result<PathBuf> {
    crate::util::find_tool("curl").ok_or_else(|| anyhow!("curl was not found"))
}

pub fn fetch_manifest(url: &str) -> Result<Manifest> {
    if let Some(path) = url.strip_prefix("file://") {
        return Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?);
    }
    let out = crate::util::tool_command(&curl()?)
        .args(["-fsSL", "--proto", "=https,http", "--max-time", "20"])
        .arg(url)
        .output()?;
    if !out.status.success() {
        bail!("could not fetch {url}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    serde_json::from_slice(&out.stdout).context("update manifest is not valid JSON")
}

/// Check now. Returns the update for this platform if the manifest names a newer version.
pub fn check() -> Result<Option<Available>> {
    let m = fetch_manifest(&manifest_url())?;
    let mut s = load_state();
    s.last_check = crate::util::now_unix();
    save_state(&s);
    if !is_newer(&m.version, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    let kind = platform_key();
    let asset = m.platforms.get(&kind).cloned().ok_or_else(|| anyhow!("version {} has no {kind} build", m.version))?;
    Ok(Some(Available { version: m.version, notes: m.notes, kind, asset }))
}

/// Background check for the GUI: respects the daily limit, the opt-out and a skipped version.
pub fn check_if_due() -> Option<Available> {
    // App-store builds are updated by the store (Google Play forbids self-updating apps).
    if cfg!(feature = "store") {
        return None;
    }
    let s = load_state();
    if !s.auto_check || crate::util::now_unix() - s.last_check < CHECK_EVERY_SECS {
        return None;
    }
    match check() {
        Ok(Some(a)) if s.skipped.as_deref() != Some(a.version.as_str()) => Some(a),
        Ok(_) => None,
        Err(e) => {
            eprintln!("rustyamp: update check failed: {e:#}");
            None
        }
    }
}

fn sha256_file(p: &Path) -> Result<String> {
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Download the installer into a fresh temp folder and verify its checksum.
pub fn download(a: &Available) -> Result<PathBuf> {
    let name = a.asset.url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("");
    let name = crate::util::sanitize_component(&crate::util::percent_decode(name));
    let name = if name.is_empty() { "rustyamp-update".to_string() } else { name };
    let dir = std::env::temp_dir().join(format!("rustyamp-update-{}", &crate::util::random_token()[..8]));
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(name);
    if let Some(src) = a.asset.url.strip_prefix("file://") {
        std::fs::copy(src, &file)?;
    } else {
        let out = crate::util::tool_command(&curl()?)
            .args(["-fsSL", "--proto", "=https,http", "--max-time", "900", "-o"])
            .arg(&file)
            .arg(&a.asset.url)
            .output()?;
        if !out.status.success() {
            bail!("download failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
    }
    let got = sha256_file(&file)?;
    if !got.eq_ignore_ascii_case(a.asset.sha256.trim()) {
        let _ = std::fs::remove_dir_all(&dir);
        bail!("checksum mismatch for {} (expected {}, got {got})", a.asset.url, a.asset.sha256);
    }
    Ok(file)
}

pub enum Outcome {
    /// The installer is running; quit so it can replace the app.
    Quit,
    /// The binary was replaced in place; restart to use it.
    Restart,
    /// Nothing more to do here; tell the user this.
    Message(String),
}

/// Download, verify and start installing.
pub fn install(a: &Available) -> Result<Outcome> {
    if a.kind.ends_with("-deb") && Path::new("/etc/apt/sources.list.d/rustyamp.list").exists() {
        return Ok(Outcome::Message("RustyAmp updates come from its apt repository: sudo apt update && sudo apt upgrade rustyamp".into()));
    }
    if a.kind.ends_with("-rpm") && Path::new("/etc/yum.repos.d/rustyamp.repo").exists() {
        return Ok(Outcome::Message("RustyAmp updates come from its dnf repository: sudo dnf upgrade rustyamp".into()));
    }
    if a.kind.ends_with("-apk") {
        // An app can't replace its own APK without the system installer; point to the download.
        return Ok(Outcome::Message(format!("Download and open the new APK to update: {}", a.asset.url)));
    }
    if a.kind.ends_with("-dmg") && brew_managed() {
        return Ok(Outcome::Message("RustyAmp was installed with Homebrew: brew upgrade --cask rustyamp".into()));
    }
    let file = download(a)?;
    let kind = a.kind.rsplit('-').next().unwrap_or("");
    match kind {
        "msi" => {
            std::process::Command::new("msiexec").arg("/i").arg(&file).arg("/passive").spawn()?;
            Ok(Outcome::Quit)
        }
        "dmg" => {
            install_dmg(&file)?;
            Ok(Outcome::Restart)
        }
        "deb" | "rpm" => {
            std::process::Command::new("xdg-open").arg(&file).spawn().context("could not open the package installer")?;
            Ok(Outcome::Message(format!("Opened {} in your software installer.", file.display())))
        }
        "tar" => {
            let dir = file.parent().unwrap().to_path_buf();
            let st = std::process::Command::new("tar").arg("-xzf").arg(&file).arg("-C").arg(&dir).status()?;
            if !st.success() {
                bail!("could not unpack the update");
            }
            let new_bin = dir.join("rustyamp").join("rustyamp");
            if !new_bin.is_file() {
                bail!("update archive has no rustyamp binary");
            }
            replace_exe(&new_bin)?;
            Ok(Outcome::Restart)
        }
        _ => bail!("don't know how to install {}", a.kind),
    }
}

fn brew_managed() -> bool {
    ["/opt/homebrew/Caskroom/rustyamp", "/usr/local/Caskroom/rustyamp", "/opt/homebrew/Caskroom/macamp", "/usr/local/Caskroom/macamp"].iter().any(|p| Path::new(p).exists())
}

/// The RustyAmp.app this binary runs from, or /Applications/RustyAmp.app for a bare binary.
fn app_bundle() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("/Applications/RustyAmp.app"))
}

/// Mount the DMG, copy its RustyAmp.app next to the installed one, then swap them.
fn install_dmg(dmg: &Path) -> Result<()> {
    let mnt = dmg.with_extension("mnt");
    let _ = std::fs::create_dir_all(&mnt);
    let st = std::process::Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"])
        .arg(&mnt)
        .arg(dmg)
        .stdout(std::process::Stdio::null())
        .status()?;
    if !st.success() {
        bail!("could not open the disk image");
    }
    let result = (|| -> Result<()> {
        let src = mnt.join("RustyAmp.app");
        if !src.join("Contents/MacOS/rustyamp").is_file() {
            bail!("disk image has no RustyAmp.app");
        }
        let target = app_bundle();
        let dir = target.parent().ok_or_else(|| anyhow!("bad app path"))?;
        let staged = dir.join(".RustyAmp.app.new");
        let old = dir.join(".RustyAmp.app.old");
        let _ = std::fs::remove_dir_all(&staged);
        let _ = std::fs::remove_dir_all(&old);
        let st = std::process::Command::new("ditto").arg(&src).arg(&staged).status()?;
        if !st.success() {
            let _ = std::fs::remove_dir_all(&staged);
            bail!("can't write to {}", dir.display());
        }
        if target.exists() {
            std::fs::rename(&target, &old)?;
        }
        if let Err(e) = std::fs::rename(&staged, &target) {
            let _ = std::fs::rename(&old, &target);
            return Err(e.into());
        }
        let _ = std::fs::remove_dir_all(&old);
        Ok(())
    })();
    let _ = std::process::Command::new("hdiutil").arg("detach").arg(&mnt).arg("-quiet").status();
    let _ = std::fs::remove_dir(&mnt);
    result
}

#[cfg(unix)]
fn replace_exe(new_bin: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let exe = std::env::current_exe()?;
    let staged = exe.with_extension("new");
    std::fs::copy(new_bin, &staged).with_context(|| format!("can't write next to {}", exe.display()))?;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    // Renaming over a running executable is fine on Unix: the old inode lives until exit.
    std::fs::rename(&staged, &exe)?;
    Ok(())
}

#[cfg(not(unix))]
fn replace_exe(_new_bin: &Path) -> Result<()> {
    bail!("in-place updates are only used for the Linux tarball")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_ordering() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("v1.0", "0.9.9"));
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0-beta", "0.1.0"));
        assert!(is_newer("0.1.0", "0.1.0-rc1"));
        assert!(!is_newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn downloads_and_verifies_local_asset() {
        let dir = std::env::temp_dir().join(format!("rustyamp-upd-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("pkg.bin");
        std::fs::write(&f, b"hello").unwrap();
        let good = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        let mut a = Available { version: "9.9.9".into(), notes: String::new(), kind: "linux-x86_64-tar".into(), asset: Asset { url: format!("file://{}", f.display()), sha256: good.into() } };
        let got = download(&a).unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), b"hello");
        a.asset.sha256 = "00".into();
        assert!(download(&a).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
