//! Classic skins (`.wsz`): a zip of BMP sprite sheets plus `viscolor.txt` and `pledit.txt`.
//!
//! RustyAmp ships a few original skins (drawn by `examples/gen_skins.rs`). Others can be
//! installed from a file or a URL into `<data dir>/skins`.

pub mod layout;

use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Built-in skins, embedded in the binary.
pub const BUILTIN: &[(&str, &[u8])] = &[
    ("Midnight Chrome", include_bytes!("../../assets/skins/Midnight Chrome.wsz")),
    ("Neon Arcade", include_bytes!("../../assets/skins/Neon Arcade.wsz")),
    ("Copper Console", include_bytes!("../../assets/skins/Copper Console.wsz")),
    ("Paper Mint", include_bytes!("../../assets/skins/Paper Mint.wsz")),
];

/// Largest file we will read out of a skin archive, and the largest archive we accept.
const MAX_ENTRY: u64 = 8 << 20;
const MAX_ARCHIVE: u64 = 32 << 20;

#[derive(Clone)]
pub struct Sheet {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlColors {
    pub normal: [u8; 3],
    pub current: [u8; 3],
    pub normal_bg: [u8; 3],
    pub selected_bg: [u8; 3],
}

impl Default for PlColors {
    fn default() -> Self {
        PlColors { normal: [0, 255, 0], current: [255, 255, 255], normal_bg: [0, 0, 0], selected_bg: [0, 0, 198] }
    }
}

#[derive(Clone)]
pub struct Skin {
    pub name: String,
    pub sheets: HashMap<String, Sheet>,
    pub viscolor: [[u8; 3]; 24],
    pub pledit: PlColors,
}

/// Winamp's documented default visualizer palette, used when a skin has no viscolor.txt.
pub const DEFAULT_VISCOLOR: [[u8; 3]; 24] = [
    [0, 0, 0], [24, 33, 41], [239, 49, 16], [206, 41, 16], [214, 90, 0], [214, 102, 0],
    [214, 115, 0], [198, 123, 8], [222, 165, 24], [214, 181, 33], [189, 222, 41], [148, 222, 33],
    [41, 206, 16], [50, 190, 16], [57, 181, 16], [49, 156, 8], [41, 148, 0], [24, 132, 8],
    [255, 255, 255], [214, 214, 222], [181, 189, 189], [160, 170, 175], [148, 156, 165], [150, 150, 150],
];

impl Skin {
    /// Load from the bytes of a .wsz/.zip archive.
    pub fn from_zip(name: &str, bytes: &[u8]) -> Result<Skin> {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).context("not a zip archive")?;
        let mut files: HashMap<String, Vec<u8>> = HashMap::new();
        for i in 0..zip.len() {
            let mut f = zip.by_index(i)?;
            if !f.is_file() {
                continue;
            }
            let Ok(fname) = f.name() else { continue };
            let Some(base) = Path::new(fname.as_ref()).file_name().and_then(|s| s.to_str()).map(|s| s.to_ascii_lowercase()) else {
                continue;
            };
            if !(base.ends_with(".bmp") || base.ends_with(".png") || base.ends_with(".txt")) || files.contains_key(&base) {
                continue;
            }
            if f.size() > MAX_ENTRY {
                continue;
            }
            let mut buf = Vec::new();
            (&mut f).take(MAX_ENTRY).read_to_end(&mut buf)?;
            files.insert(base, buf);
        }
        Self::from_files(name, files)
    }

    /// Load from an unpacked skin folder.
    pub fn from_dir(name: &str, dir: &Path) -> Result<Skin> {
        let mut files = HashMap::new();
        for e in std::fs::read_dir(dir)?.flatten() {
            let p = e.path();
            let Some(base) = p.file_name().and_then(|s| s.to_str()).map(|s| s.to_ascii_lowercase()) else { continue };
            if (base.ends_with(".bmp") || base.ends_with(".png") || base.ends_with(".txt")) && e.metadata().map(|m| m.len() <= MAX_ENTRY).unwrap_or(false) {
                files.insert(base, std::fs::read(&p)?);
            }
        }
        Self::from_files(name, files)
    }

    pub fn from_path(path: &Path) -> Result<Skin> {
        let name = skin_name(path);
        if path.is_dir() {
            Self::from_dir(&name, path)
        } else {
            let len = std::fs::metadata(path)?.len();
            if len > MAX_ARCHIVE {
                bail!("skin file is too large ({} MB)", len >> 20);
            }
            Self::from_zip(&name, &std::fs::read(path)?)
        }
    }

    fn from_files(name: &str, files: HashMap<String, Vec<u8>>) -> Result<Skin> {
        let mut sheets = HashMap::new();
        for &(sheet, _, _) in layout::SHEETS {
            let data = if sheet == "numbers" {
                // nums_ex.bmp is the extended digit sheet; its digits sit where numbers.bmp has them.
                files.get("nums_ex.bmp").or_else(|| files.get("numbers.bmp"))
            } else {
                files.get(&format!("{sheet}.bmp")).or_else(|| files.get(&format!("{sheet}.png")))
            };
            let Some(data) = data else { continue };
            match image::load_from_memory(data) {
                Ok(img) => {
                    let img = img.to_rgba8();
                    sheets.insert(sheet.to_string(), Sheet { w: img.width(), h: img.height(), rgba: img.into_raw() });
                }
                Err(e) => eprintln!("skin {name}: {sheet}.bmp unreadable: {e}"),
            }
        }
        if !sheets.contains_key("main") {
            bail!("not a classic skin (no main.bmp)");
        }
        let viscolor = files.get("viscolor.txt").map(|b| parse_viscolor(&String::from_utf8_lossy(b))).unwrap_or(DEFAULT_VISCOLOR);
        let pledit = files.get("pledit.txt").map(|b| parse_pledit(&String::from_utf8_lossy(b))).unwrap_or_default();
        Ok(Skin { name: name.to_string(), sheets, viscolor, pledit })
    }

    /// Fill sheets this skin lacks from another skin (Winamp falls back to its base skin the same way).
    pub fn fill_missing_from(&mut self, base: &Skin) {
        for (k, v) in &base.sheets {
            self.sheets.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
}

pub fn parse_viscolor(text: &str) -> [[u8; 3]; 24] {
    let mut out = DEFAULT_VISCOLOR;
    let mut i = 0;
    for line in text.lines() {
        if i >= 24 {
            break;
        }
        let line = line.split("//").next().unwrap_or("");
        let nums: Vec<u8> = line
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .take(3)
            .filter_map(|s| s.parse::<u32>().ok().map(|v| v.min(255) as u8))
            .collect();
        if nums.len() == 3 {
            out[i] = [nums[0], nums[1], nums[2]];
            i += 1;
        }
    }
    out
}

fn parse_hex(v: &str) -> Option<[u8; 3]> {
    let v = v.trim().trim_start_matches('#');
    let v = v.get(..6)?;
    let n = u32::from_str_radix(v, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

pub fn parse_pledit(text: &str) -> PlColors {
    let mut c = PlColors::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let Some(col) = parse_hex(v) else { continue };
        match k.trim().to_ascii_lowercase().as_str() {
            "normal" => c.normal = col,
            "current" => c.current = col,
            "normalbg" => c.normal_bg = col,
            "selectedbg" => c.selected_bg = col,
            _ => {}
        }
    }
    c
}

fn skin_name(path: &Path) -> String {
    path.file_stem().and_then(|s| s.to_str()).unwrap_or("Skin").to_string()
}

// ---- registry ---------------------------------------------------------------------------------

pub fn skins_dir() -> PathBuf {
    crate::util::data_dir().join("skins")
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Builtin(usize),
    File(PathBuf),
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub source: Source,
}

/// Built-in skins first, then installed ones sorted by name.
pub fn list() -> Vec<Entry> {
    let mut out: Vec<Entry> = BUILTIN.iter().enumerate().map(|(i, (n, _))| Entry { name: n.to_string(), source: Source::Builtin(i) }).collect();
    let mut installed: Vec<Entry> = std::fs::read_dir(skins_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() || matches!(crate::util::ext_of(p).as_str(), "wsz" | "zip"))
        .map(|p| Entry { name: skin_name(&p), source: Source::File(p) })
        .filter(|e| !BUILTIN.iter().any(|(n, _)| n.eq_ignore_ascii_case(&e.name)))
        .collect();
    installed.sort_by_key(|e| e.name.to_lowercase());
    out.extend(installed);
    out
}

pub fn find(name: &str) -> Option<Entry> {
    list().into_iter().find(|e| e.name.eq_ignore_ascii_case(name))
}

pub fn base() -> Skin {
    Skin::from_zip(BUILTIN[0].0, BUILTIN[0].1).expect("built-in skin")
}

pub fn load(entry: &Entry) -> Result<Skin> {
    let mut skin = match &entry.source {
        Source::Builtin(i) => Skin::from_zip(BUILTIN[*i].0, BUILTIN[*i].1)?,
        Source::File(p) => Skin::from_path(p)?,
    };
    if !matches!(entry.source, Source::Builtin(0)) {
        skin.fill_missing_from(&base());
    }
    Ok(skin)
}

/// Copy a skin file into the skins folder, after checking that it loads. Returns its name.
pub fn install_file(path: &Path) -> Result<String> {
    Skin::from_path(path).with_context(|| format!("{} is not a usable skin", path.display()))?;
    let dir = skins_dir();
    std::fs::create_dir_all(&dir)?;
    let name = crate::util::sanitize_component(&skin_name(path));
    let dest = dir.join(format!("{name}.wsz"));
    if path.is_dir() {
        bail!("install a .wsz file, not a folder");
    }
    std::fs::copy(path, &dest)?;
    Ok(name)
}

/// Download a skin with curl (present on macOS, Windows 10+ and nearly every Linux) and install it.
pub fn install_url(url: &str) -> Result<String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        bail!("skin URL must start with https://");
    }
    let file = url.split(['?', '#']).next().unwrap_or(url).rsplit('/').next().unwrap_or("skin.wsz");
    let file = crate::util::percent_decode(file);
    let stem = Path::new(&file).file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("Downloaded skin").to_string();
    let tmp_dir = std::env::temp_dir().join(format!("rustyamp-skin-{}", &crate::util::random_token()[..8]));
    std::fs::create_dir_all(&tmp_dir)?;
    let tmp = tmp_dir.join(format!("{}.wsz", crate::util::sanitize_component(&stem)));
    let curl = crate::util::find_tool("curl").ok_or_else(|| anyhow!("curl was not found"))?;
    let out = crate::util::tool_command(&curl)
        .args(["-fsSL", "--proto", "=https,http", "--max-time", "60", "--max-filesize"])
        .arg(MAX_ARCHIVE.to_string())
        .arg("-o")
        .arg(&tmp)
        .arg(url)
        .output()
        .map_err(|e| anyhow!("could not run curl: {e}"))?;
    let result = if out.status.success() {
        install_file(&tmp)
    } else {
        Err(anyhow!("download failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
    };
    let _ = std::fs::remove_dir_all(&tmp_dir);
    result
}

pub fn remove(name: &str) -> Result<()> {
    match find(name) {
        Some(Entry { source: Source::File(p), .. }) => {
            if p.is_dir() {
                std::fs::remove_dir_all(p)?;
            } else {
                std::fs::remove_file(p)?;
            }
            Ok(())
        }
        Some(_) => bail!("built-in skins can't be removed"),
        None => bail!("no skin named {name}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_skins_load_with_every_sheet() {
        for (name, bytes) in BUILTIN {
            let s = Skin::from_zip(name, bytes).unwrap();
            for &(sheet, w, h) in layout::SHEETS {
                let sh = s.sheets.get(sheet).unwrap_or_else(|| panic!("{name}: missing {sheet}"));
                assert_eq!((sh.w as i32, sh.h as i32), (w, h), "{name}: {sheet} size");
                assert_eq!(sh.rgba.len(), (sh.w * sh.h * 4) as usize);
            }
            assert_ne!(s.viscolor, DEFAULT_VISCOLOR, "{name}: own viscolor");
        }
    }

    #[test]
    fn parses_text_configs() {
        let v = parse_viscolor("0,0,0, // background\n 10, 20 ,30\nbad line\n255,255,255 // x\n");
        assert_eq!(v[0], [0, 0, 0]);
        assert_eq!(v[1], [10, 20, 30]);
        assert_eq!(v[2], [255, 255, 255]);
        assert_eq!(v[3], DEFAULT_VISCOLOR[3]);
        let p = parse_pledit("[Text]\r\nNormal=#00FF00\r\nCurrent=#ffffff\r\nNormalBG=#101010\r\nSelectedBG=#0000C6\r\nFont=Arial\r\n");
        assert_eq!(p.normal_bg, [16, 16, 16]);
        assert_eq!(p.selected_bg, [0, 0, 198]);
    }
}
