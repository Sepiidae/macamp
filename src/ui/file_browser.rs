//! In-app file browser. Android's NativeActivity has no system file dialogs, so on Android the
//! "Add files", "Add folder", "Load playlist" and skin buttons open this instead (#64). It is
//! compiled everywhere so its listing logic can be tested, but the desktop keeps native dialogs.

use eframe::egui::{self, Color32, RichText};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Shared storage on Android ("Internal storage" in the Files app).
pub const ANDROID_ROOT: &str = "/storage/emulated/0";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// One or more files that match the filter.
    Files,
    /// A single file that matches the filter.
    File,
    /// A folder.
    Folder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

/// What the browser did this frame.
pub enum Outcome {
    Open,
    Cancel,
    Picked(Vec<PathBuf>),
}

/// Compare names the way people expect: case-insensitive, and runs of digits by value, so
/// "Track 2" comes before "Track 10".
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb)).then_with(|| na.len().cmp(&nb.len()));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// List a folder for the browser: hidden (dot) entries skipped, folders first, then files whose
/// extension is in `exts` (lower case; empty means any file), each group in natural order. With
/// `files` false only folders are listed. Entries that can't be inspected are left out.
pub fn list_dir(dir: &Path, exts: &[String], files: bool) -> std::io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = e.path();
        // Follow links, as the Files app does.
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if meta.is_dir() {
            out.push(Entry { path, name, is_dir: true });
        } else if files && (exts.is_empty() || exts.contains(&crate::util::ext_of(&path))) {
            out.push(Entry { path, name, is_dir: false });
        }
    }
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| natural_cmp(&a.name, &b.name)));
    Ok(out)
}

pub struct FileBrowser {
    title: String,
    mode: Mode,
    exts: Vec<String>,
    root: PathBuf,
    dir: PathBuf,
    entries: Vec<Entry>,
    error: Option<String>,
    selected: BTreeSet<PathBuf>,
    loaded: bool,
}

impl FileBrowser {
    /// A browser over Android's shared storage, starting in Music.
    pub fn new(title: &str, mode: Mode, exts: &[&str]) -> Self {
        Self::with_root(title, mode, exts, Path::new(ANDROID_ROOT))
    }

    pub fn with_root(title: &str, mode: Mode, exts: &[&str], root: &Path) -> Self {
        let music = root.join("Music");
        let dir = if music.is_dir() { music } else { root.to_path_buf() };
        FileBrowser {
            title: title.to_string(),
            mode,
            exts: exts.iter().map(|e| e.to_ascii_lowercase()).collect(),
            root: root.to_path_buf(),
            dir,
            entries: Vec::new(),
            error: None,
            selected: BTreeSet::new(),
            loaded: false,
        }
    }

    #[cfg(test)]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    #[cfg(test)]
    pub fn entries(&mut self) -> &[Entry] {
        self.reload_if_needed();
        &self.entries
    }

    /// Open a folder (kept inside the root: above it Android won't let the app list anything).
    pub fn open(&mut self, dir: &Path) {
        if dir.starts_with(&self.root) {
            self.dir = dir.to_path_buf();
            self.selected.clear();
            self.loaded = false;
        }
    }

    pub fn up(&mut self) {
        if let Some(p) = self.dir.parent().map(Path::to_path_buf) {
            self.open(&p);
        }
    }

    fn reload_if_needed(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        match list_dir(&self.dir, &self.exts, self.mode != Mode::Folder) {
            Ok(v) => {
                self.entries = v;
                self.error = None;
            }
            Err(e) => {
                self.entries.clear();
                self.error = Some(format!("Can't open this folder: {e}"));
            }
        }
    }

    /// The folder shown relative to the root, e.g. "Internal storage › Music › Albums".
    fn crumbs(&self) -> Vec<(String, PathBuf)> {
        let mut v = vec![("Internal storage".to_string(), self.root.clone())];
        if let Ok(rel) = self.dir.strip_prefix(&self.root) {
            let mut p = self.root.clone();
            for c in rel.components() {
                p.push(c);
                v.push((c.as_os_str().to_string_lossy().to_string(), p.clone()));
            }
        }
        v
    }

    /// Draw the browser as a window over the app. Returns what the user did.
    pub fn show(&mut self, ctx: &egui::Context) -> Outcome {
        self.reload_if_needed();
        let screen = ctx.screen_rect();
        let size = egui::vec2((screen.width() * 0.92).min(900.0), screen.height() * 0.86);
        let mut outcome = Outcome::Open;
        let mut open = true;
        egui::Window::new(self.title.clone())
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_size(size)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                // Finger-sized targets.
                ui.spacing_mut().interact_size.y = 34.0;
                ui.spacing_mut().button_padding = egui::vec2(10.0, 7.0);
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);

                // Shortcuts.
                ui.horizontal_wrapped(|ui| {
                    for (label, sub) in [("Music", "Music"), ("Download", "Download"), ("Movies", "Movies"), ("Internal storage", "")] {
                        let p = if sub.is_empty() { self.root.clone() } else { self.root.join(sub) };
                        if p.is_dir() && ui.selectable_label(self.dir == p, label).clicked() {
                            self.open(&p);
                        }
                    }
                });
                ui.separator();

                // Up and breadcrumbs.
                ui.horizontal_wrapped(|ui| {
                    let can_up = self.dir != self.root;
                    if ui.add_enabled(can_up, egui::Button::new("⬆ Up")).on_hover_text("Parent folder").clicked() {
                        self.up();
                    }
                    let crumbs = self.crumbs();
                    let last = crumbs.len() - 1;
                    for (i, (name, p)) in crumbs.into_iter().enumerate() {
                        if i > 0 {
                            ui.label(RichText::new("›").color(Color32::GRAY));
                        }
                        if i == last {
                            ui.label(RichText::new(name).strong());
                        } else if ui.link(name).clicked() {
                            self.open(&p);
                        }
                    }
                });
                if let Some(e) = &self.error {
                    ui.colored_label(Color32::from_rgb(230, 120, 110), e);
                }

                // Listing.
                let footer = 48.0;
                let list_h = (ui.available_height() - footer).max(80.0);
                let mut go: Option<PathBuf> = None;
                egui::ScrollArea::vertical().max_height(list_h).auto_shrink([false, false]).show(ui, |ui| {
                    if self.entries.is_empty() && self.error.is_none() {
                        let what = if self.mode == Mode::Folder { "No folders here." } else { "No folders or matching files here." };
                        ui.label(RichText::new(what).color(Color32::GRAY));
                    }
                    let w = ui.available_width();
                    for e in &self.entries {
                        if e.is_dir {
                            let r = ui.add_sized([w, 34.0], egui::Button::new(format!("📁  {}", e.name)).frame(false));
                            if r.clicked() {
                                go = Some(e.path.clone());
                            }
                        } else if self.mode == Mode::Files {
                            let mut on = self.selected.contains(&e.path);
                            let r = ui.add_sized([w, 34.0], egui::Checkbox::new(&mut on, e.name.as_str()));
                            if r.changed() {
                                if on {
                                    self.selected.insert(e.path.clone());
                                } else {
                                    self.selected.remove(&e.path);
                                }
                            }
                        } else if ui.add_sized([w, 34.0], egui::Button::new(format!("🎵  {}", e.name)).frame(false)).clicked() {
                            outcome = Outcome::Picked(vec![e.path.clone()]);
                        }
                    }
                });
                if let Some(p) = go {
                    self.open(&p);
                }

                // Actions.
                ui.separator();
                ui.horizontal(|ui| {
                    match self.mode {
                        Mode::Files => {
                            let n = self.selected.len();
                            let label = if n == 0 { "Add selected".to_string() } else { format!("Add selected ({n})") };
                            if ui.add_enabled(n > 0, egui::Button::new(label)).clicked() {
                                outcome = Outcome::Picked(self.selected.iter().cloned().collect());
                            }
                            let files: Vec<PathBuf> = self.entries.iter().filter(|e| !e.is_dir).map(|e| e.path.clone()).collect();
                            if !files.is_empty() && ui.button("Select all").clicked() {
                                self.selected.extend(files);
                            }
                        }
                        Mode::Folder => {
                            if ui.button("Use this folder").clicked() {
                                outcome = Outcome::Picked(vec![self.dir.clone()]);
                            }
                        }
                        Mode::File => {}
                    }
                    if ui.button("Cancel").clicked() {
                        outcome = Outcome::Cancel;
                    }
                });
            });
        if !open {
            outcome = Outcome::Cancel;
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rustyamp-fb-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn names(v: &[Entry]) -> Vec<&str> {
        v.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["Track 10.mp3", "track 2.mp3", "Track 1.mp3", "b", "A", "a01", "a1"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["A", "a1", "a01", "b", "Track 1.mp3", "track 2.mp3", "Track 10.mp3"]);
    }

    #[test]
    fn lists_folders_first_filters_and_skips_hidden() {
        let d = tmp("list");
        for f in ["song 10.MP3", "song 2.flac", "notes.txt", ".hidden.mp3", "cover.jpg"] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        for f in ["Zed", "albums", ".thumbnails"] {
            std::fs::create_dir(d.join(f)).unwrap();
        }
        let exts: Vec<String> = ["mp3", "flac"].iter().map(|s| s.to_string()).collect();
        let v = list_dir(&d, &exts, true).unwrap();
        assert_eq!(names(&v), ["albums", "Zed", "song 2.flac", "song 10.MP3"]);
        assert!(v[0].is_dir && !v[2].is_dir);

        // No filter: every visible file.
        let all = list_dir(&d, &[], true).unwrap();
        assert_eq!(names(&all), ["albums", "Zed", "cover.jpg", "notes.txt", "song 2.flac", "song 10.MP3"]);

        // Folder mode: folders only.
        assert_eq!(names(&list_dir(&d, &exts, false).unwrap()), ["albums", "Zed"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_folder_is_an_error_not_a_panic() {
        let d = tmp("missing").join("nope");
        assert!(list_dir(&d, &[], true).is_err());
        let mut b = FileBrowser::with_root("t", Mode::Files, &[], &d);
        assert!(b.entries().is_empty());
        assert!(b.error.as_deref().unwrap_or("").starts_with("Can't open"));
    }

    #[test]
    fn starts_in_music_and_stays_inside_the_root() {
        let d = tmp("root");
        std::fs::create_dir_all(d.join("Music/Albums")).unwrap();
        let mut b = FileBrowser::with_root("t", Mode::Folder, &[], &d);
        assert_eq!(b.dir(), d.join("Music"));
        b.open(&d.join("Music/Albums"));
        assert_eq!(b.dir(), d.join("Music/Albums"));
        b.up();
        b.up();
        assert_eq!(b.dir(), d);
        b.up(); // can't leave the root
        assert_eq!(b.dir(), d);
        b.open(Path::new("/"));
        assert_eq!(b.dir(), d);
        let crumbs: Vec<String> = {
            b.open(&d.join("Music/Albums"));
            b.crumbs().into_iter().map(|c| c.0).collect()
        };
        assert_eq!(crumbs, ["Internal storage", "Music", "Albums"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
