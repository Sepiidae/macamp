//! Library browser: search, artist/genre and album columns, track table, tag editor and
//! the "organize files" dialog.

use super::skin::*;
use super::{a11y, Action, App};
use crate::core::Core;
use crate::library::{AlbumInfo, OrganizeItem, Query, TagUpdate, Track, DEFAULT_PATTERN};
use crate::util::fmt_time;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Sense, Ui};
use std::path::PathBuf;

#[derive(Default, PartialEq, Clone, Copy)]
pub enum BrowseBy {
    #[default]
    Artists,
    Genres,
}

pub struct OrganizeDlg {
    pub open: bool,
    pub dest: String,
    pub pattern: String,
    pub copy: bool,
    pub only_shown: bool,
    pub confirm: bool,
    pub preview: Vec<OrganizeItem>,
    pub message: String,
}

impl Default for OrganizeDlg {
    fn default() -> Self {
        OrganizeDlg {
            open: false,
            dest: dirs::audio_dir().map(|d| d.join("RustyAmp Library").to_string_lossy().to_string()).unwrap_or_default(),
            pattern: DEFAULT_PATTERN.to_string(),
            copy: false,
            only_shown: false,
            confirm: false,
            preview: vec![],
            message: String::new(),
        }
    }
}

#[derive(Default)]
pub struct TagDlg {
    pub open: bool,
    pub id: i64,
    pub path: String,
    pub f: [String; 8], // title artist album album_artist genre year track disc
    pub message: String,
}

#[derive(Default)]
pub struct LibView {
    pub dirty: bool,
    initialized: bool,
    search: String,
    last_search: String,
    browse: BrowseBy,
    sel_artist: Option<String>,
    sel_genre: Option<String>,
    sel_album: Option<String>,
    artists: Vec<(String, i64)>,
    genres: Vec<(String, i64)>,
    albums: Vec<AlbumInfo>,
    tracks: Vec<Track>,
    sel_track: Option<i64>,
    sort: String,
    stats: String,
    pub organize: OrganizeDlg,
    pub tag: TagDlg,
}

impl LibView {
    pub fn open_tag_editor(&mut self, t: &Track) {
        let s = |o: &Option<String>| o.clone().unwrap_or_default();
        let n = |o: Option<i64>| o.map(|v| v.to_string()).unwrap_or_default();
        self.tag = TagDlg {
            open: true,
            id: t.id,
            path: t.path.clone(),
            f: [s(&t.title), s(&t.artist), s(&t.album), s(&t.album_artist), s(&t.genre), n(t.year), n(t.track_no), n(t.disc_no)],
            message: String::new(),
        };
    }

    fn refresh(&mut self, lib: &crate::library::Library) {
        self.artists = lib.artists(if self.browse == BrowseBy::Genres { self.sel_genre.as_deref() } else { None });
        self.genres = lib.genres();
        self.albums = lib.albums(self.sel_artist.as_deref());
        let q = Query {
            text: Some(self.search.clone()).filter(|s| !s.trim().is_empty()),
            artist: self.sel_artist.clone(),
            album: self.sel_album.clone(),
            genre: if self.browse == BrowseBy::Genres { self.sel_genre.clone().filter(|g| g != "Unknown") } else { None },
            limit: Some(20000),
            sort: Some(self.sort.clone()).filter(|s| !s.is_empty()),
            ..Default::default()
        };
        self.tracks = lib.search(&q).unwrap_or_default();
        let st = lib.stats();
        self.stats = format!(
            "{} tracks · {} videos · {} artists · {} albums · {}",
            st["tracks"], st["videos"], st["artists"], st["albums"], st["total_duration"].as_str().unwrap_or("")
        );
        self.dirty = false;
    }
}

impl App {
    pub(super) fn library_view(&mut self, ui: &mut Ui, core: &mut Core) {
        let Some(lib) = self.lib.take() else {
            ui.label("The library database could not be opened.");
            return;
        };
        self.library_view_inner(ui, core, &lib);
        self.lib = Some(lib);
    }

    fn library_view_inner(&mut self, ui: &mut Ui, core: &mut Core, lib: &crate::library::Library) {
        if !self.libv.initialized {
            self.libv.initialized = true;
            self.libv.dirty = true;
        }
        if self.libv.search != self.libv.last_search {
            self.libv.last_search = self.libv.search.clone();
            self.libv.dirty = true;
        }
        if self.libv.dirty {
            self.libv.refresh(lib);
        }

        // Top bar
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.libv.search).hint_text("Search title, artist, album, genre…").desired_width(280.0));
            if !self.libv.search.is_empty() && text_button(ui, "×", 20.0).clicked() {
                self.libv.search.clear();
            }
            ui.add_space(8.0);
            if text_button(ui, "ADD FOLDER", 84.0).on_hover_text("Watch a folder and import its media").clicked() {
                self.pending.push(Action::AddLibFolder);
            }
            if text_button(ui, "RESCAN", 60.0).on_hover_text("Rescan all watched folders").clicked() {
                self.start_scan();
            }
            if text_button(ui, "ORGANIZE", 72.0).on_hover_text("Move/copy files into Artist/Album folders").clicked() {
                self.libv.organize.open = true;
            }
            if text_button(ui, "CLEANUP", 64.0).on_hover_text("Forget entries whose files are gone").clicked() {
                let n = lib.remove_missing().unwrap_or(0);
                self.libv.dirty = true;
                self.toast = Some((format!("Removed {n} missing entries"), std::time::Instant::now()));
            }
            if let Some(s) = &self.scan {
                let s = s.lock();
                ui.add(egui::Spinner::new().size(14.0));
                ui.label(egui::RichText::new(format!("Scanning… {} files  {}", s.count, s.current)).size(11.0).color(ACCENT));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(&self.libv.stats).size(11.0).color(TEXT_DIM));
            });
        });
        ui.add_space(4.0);

        if self.libv.artists.is_empty() && self.libv.tracks.is_empty() && self.libv.search.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(80.0);
                ui.label(egui::RichText::new("Your library is empty").size(22.0).color(Color32::WHITE));
                ui.add_space(8.0);
                ui.label(egui::RichText::new("Add a folder of music or videos, or drag folders onto this view.").color(TEXT_DIM));
                ui.add_space(16.0);
                if ui.button(egui::RichText::new("  Add a media folder…  ").size(16.0)).clicked() {
                    self.pending.push(Action::AddLibFolder);
                }
            });
            return;
        }

        let mut changed = false;
        egui::SidePanel::left("lib_browse")
            .resizable(true)
            .default_width(190.0)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::same(4)))
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    if led_button(ui, "ARTISTS", self.libv.browse == BrowseBy::Artists, 80.0).clicked() {
                        self.libv.browse = BrowseBy::Artists;
                        self.libv.sel_genre = None;
                        changed = true;
                    }
                    if led_button(ui, "GENRES", self.libv.browse == BrowseBy::Genres, 80.0).clicked() {
                        self.libv.browse = BrowseBy::Genres;
                        changed = true;
                    }
                });
                egui::ScrollArea::vertical().id_salt("lib_artists").auto_shrink([false, false]).show(ui, |ui| {
                    if self.libv.browse == BrowseBy::Genres {
                        let total: i64 = self.libv.genres.iter().map(|g| g.1).sum();
                        if list_row(ui, &format!("All genres ({total})"), self.libv.sel_genre.is_none()).clicked() {
                            self.libv.sel_genre = None;
                            self.libv.sel_artist = None;
                            self.libv.sel_album = None;
                            changed = true;
                        }
                        for (g, n) in self.libv.genres.clone() {
                            let sel = self.libv.sel_genre.as_deref() == Some(g.as_str());
                            if list_row(ui, &format!("{g} ({n})"), sel).clicked() {
                                self.libv.sel_genre = Some(g);
                                self.libv.sel_artist = None;
                                self.libv.sel_album = None;
                                changed = true;
                            }
                        }
                        ui.separator();
                    }
                    let total: i64 = self.libv.artists.iter().map(|a| a.1).sum();
                    if list_row(ui, &format!("All artists ({total})"), self.libv.sel_artist.is_none()).clicked() {
                        self.libv.sel_artist = None;
                        self.libv.sel_album = None;
                        changed = true;
                    }
                    for (a, n) in self.libv.artists.clone() {
                        let sel = self.libv.sel_artist.as_deref() == Some(a.as_str());
                        if list_row(ui, &format!("{a} ({n})"), sel).clicked() {
                            self.libv.sel_artist = if a == "Unknown Artist" { None } else { Some(a) };
                            self.libv.sel_album = None;
                            changed = true;
                        }
                    }
                });
            });
        egui::SidePanel::left("lib_albums")
            .resizable(true)
            .default_width(210.0)
            .frame(egui::Frame::new().fill(Color32::from_rgb(0x1e, 0x20, 0x29)).inner_margin(egui::Margin::same(4)))
            .show_inside(ui, |ui| {
                ui.label(egui::RichText::new("ALBUMS").size(10.0).color(ACCENT));
                egui::ScrollArea::vertical().id_salt("lib_albums_list").auto_shrink([false, false]).show(ui, |ui| {
                    if list_row(ui, &format!("All albums ({})", self.libv.albums.len()), self.libv.sel_album.is_none()).clicked() {
                        self.libv.sel_album = None;
                        changed = true;
                    }
                    for al in self.libv.albums.clone() {
                        let sel = self.libv.sel_album.as_deref() == Some(al.album.as_str());
                        let label = match al.year {
                            Some(y) => format!("{} ({y})", al.album),
                            None => al.album.clone(),
                        };
                        let r = list_row(ui, &label, sel).on_hover_text(format!("{} · {} tracks · {}", al.artist, al.tracks, fmt_time(al.duration)));
                        if r.clicked() {
                            self.libv.sel_album = if al.album == "Unknown Album" { None } else { Some(al.album.clone()) };
                            changed = true;
                        }
                        if r.double_clicked() {
                            self.libv.sel_album = Some(al.album.clone());
                            self.libv.refresh(lib);
                            play_tracks(core, &self.libv.tracks, 0);
                        }
                    }
                });
            });
        if changed {
            self.libv.refresh(lib);
        }

        egui::CentralPanel::default().frame(egui::Frame::new().fill(LCD_BG).inner_margin(egui::Margin::same(4))).show_inside(ui, |ui| {
            // Header
            let cols: [(&str, f32, &str); 8] = [
                ("#", 34.0, "album"),
                ("TITLE", 0.0, "title"),
                ("ARTIST", 160.0, "artist"),
                ("ALBUM", 160.0, "album"),
                ("YEAR", 44.0, "year"),
                ("TIME", 50.0, "duration"),
                ("RATING", 62.0, "rating"),
                ("PLAYS", 44.0, "plays"),
            ];
            let full_w = ui.available_width();
            let fixed: f32 = cols.iter().map(|c| c.1).sum();
            let title_w = (full_w - fixed - 8.0).max(120.0);
            let widths: Vec<f32> = cols.iter().map(|c| if c.1 == 0.0 { title_w } else { c.1 }).collect();
            let (hr, _) = ui.allocate_exact_size(vec2(full_w, 18.0), Sense::hover());
            ui.painter().rect_filled(hr, 0.0, PANEL);
            let mut x = hr.left() + 4.0;
            for (i, (name, _, key)) in cols.iter().enumerate() {
                let cr = Rect::from_min_size(pos2(x, hr.top()), vec2(widths[i], hr.height()));
                let r = ui.interact(cr, ui.id().with(("hdr", i)), Sense::click());
                let active = self.libv.sort == *key;
                a11y::choice(&r, &format!("Sort by {}", if name.trim() == "#" { "track number".to_string() } else { name.trim().to_lowercase() }), active);
                ui.painter().text(cr.left_center(), Align2::LEFT_CENTER, *name, FontId::monospace(10.0), if active { ACCENT } else if r.hovered() { Color32::WHITE } else { TEXT_DIM });
                if r.clicked() {
                    self.libv.sort = key.to_string();
                    self.libv.dirty = true;
                }
                x += widths[i];
            }

            let n = self.libv.tracks.len();
            let mut action: Option<(usize, &'static str)> = None;
            let mut rate: Option<(i64, i64)> = None;
            let mut edit: Option<usize> = None;
            let mut reveal: Option<PathBuf> = None;
            let mut forget: Option<i64> = None;
            let avail_h = ui.available_height() - 26.0;
            let list_id = ui.id().with("lib_tracks_keys");
            let list_rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), avail_h));
            let cursor = self.libv.sel_track.and_then(|id| self.libv.tracks.iter().position(|t| t.id == id));
            let (nav, scroll, lresp) = super::list_nav(ui, list_id, list_rect, n, cursor, 18.0);
            let playing_path = core.current.and_then(|c| core.playlist.get(c)).map(|e| e.path.to_string_lossy().to_string());
            let describe = |t: &Track| {
                let mut s = format!("{}{}", if t.is_video { "Video, " } else { "" }, t.display_title());
                for (pre, v) in [(", by ", &t.artist), (", from ", &t.album)] {
                    if let Some(v) = v.as_deref().filter(|v| !v.is_empty()) {
                        s += pre;
                        s += v;
                    }
                }
                if let Some(y) = t.year {
                    s += &format!(", {y}");
                }
                if let Some(d) = t.duration {
                    s += &format!(", {}", fmt_time(d));
                }
                if t.rating > 0 {
                    s += &format!(", rated {} of 5", t.rating);
                }
                if playing_path.as_deref() == Some(t.path.as_str()) {
                    s += ", playing";
                }
                s
            };
            let current = nav.moved_to.or(cursor).and_then(|i| self.libv.tracks.get(i)).map(describe);
            a11y::list(&lresp, &format!("Tracks, {n}"), current.as_deref());
            if let Some(i) = nav.moved_to {
                self.libv.sel_track = Some(self.libv.tracks[i].id);
            }
            if nav.activate {
                action = cursor.map(|i| (i, "play_from"));
            }
            let mut row_clicked = false;
            let menu_row = cursor.filter(|_| nav.menu);
            let mut sa = egui::ScrollArea::vertical().id_salt("lib_tracks").max_height(avail_h).auto_shrink([false, false]);
            if let Some(o) = scroll {
                sa = sa.vertical_scroll_offset(o);
            }
            let out = sa.show_rows(ui, 18.0, n, |ui, range| {
                for i in range {
                    let t = &self.libv.tracks[i];
                    let (r, resp) = ui.allocate_exact_size(vec2(full_w, 18.0), Sense::CLICK);
                    row_clicked |= resp.clicked() || resp.secondary_clicked();
                    if menu_row == Some(i) {
                        super::open_row_menu(&resp);
                    }
                    let sel = self.libv.sel_track == Some(t.id);
                    a11y::row(&resp, &describe(t), sel);
                    let p = ui.painter();
                    let playing = core.current.and_then(|c| core.playlist.get(c)).map(|e| e.path.to_string_lossy() == t.path).unwrap_or(false);
                    if sel {
                        p.rect_filled(r, 0.0, SELECT);
                    } else if resp.hovered() {
                        p.rect_filled(r, 0.0, Color32::from_rgb(0x10, 0x18, 0x14));
                    } else if i % 2 == 1 {
                        p.rect_filled(r, 0.0, Color32::from_rgb(0x07, 0x0c, 0x09));
                    }
                    let col = if playing { Color32::WHITE } else { LCD_TEXT };
                    let font = FontId::proportional(12.5);
                    let stars: String = (1..=5).map(|k| if k <= t.rating { '★' } else { '·' }).collect();
                    let cells = [
                        t.track_no.map(|n| n.to_string()).unwrap_or_default(),
                        format!("{}{}", if t.is_video { "▶ " } else { "" }, t.display_title()),
                        t.artist.clone().unwrap_or_default(),
                        t.album.clone().unwrap_or_default(),
                        t.year.map(|y| y.to_string()).unwrap_or_default(),
                        t.duration.map(fmt_time).unwrap_or_default(),
                        stars,
                        if t.play_count > 0 { t.play_count.to_string() } else { String::new() },
                    ];
                    let mut x = r.left() + 4.0;
                    for (k, c) in cells.iter().enumerate() {
                        let cr = Rect::from_min_size(pos2(x, r.top()), vec2(widths[k] - 6.0, r.height()));
                        p.with_clip_rect(cr).text(cr.left_center(), Align2::LEFT_CENTER, c, font.clone(), if k == 6 { ACCENT } else { col });
                        x += widths[k];
                    }
                    if super::activated(&resp) {
                        action = Some((i, "play_from"));
                    } else if resp.clicked() {
                        self.libv.sel_track = Some(t.id);
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Play").clicked() { action = Some((i, "play")); ui.close(); }
                        if ui.button("Play next").clicked() { action = Some((i, "next")); ui.close(); }
                        if ui.button("Add to playlist").clicked() { action = Some((i, "enqueue")); ui.close(); }
                        ui.separator();
                        ui.menu_button("Rate", |ui| {
                            for k in 0..=5 {
                                let label = if k == 0 { "No rating".to_string() } else { "★".repeat(k as usize) };
                                if ui.button(label).clicked() { rate = Some((t.id, k)); ui.close(); }
                            }
                        });
                        if ui.button("Edit tags…").clicked() { edit = Some(i); ui.close(); }
                        if ui.button("Show in file browser").clicked() { reveal = Some(PathBuf::from(&t.path)); ui.close(); }
                        if ui.button("Remove from library").clicked() { forget = Some(t.id); ui.close(); }
                    });
                }
            });
            super::list_nav_seen(ui, list_id, &out);
            if row_clicked {
                ui.memory_mut(|m| m.request_focus(list_id));
            }

            if let Some((i, what)) = action {
                let path = PathBuf::from(&self.libv.tracks[i].path);
                match what {
                    "play_from" => play_tracks(core, &self.libv.tracks, i),
                    "play" => {
                        let start = core.playlist.len();
                        core.add_paths(&[path]);
                        core.play_index(start);
                    }
                    "next" => {
                        let _ = core.execute("queue_add", &serde_json::json!({"paths": [path], "next": true}));
                    }
                    _ => {
                        core.add_paths(&[path]);
                    }
                }
            }
            if let Some((id, r)) = rate {
                let _ = lib.set_rating(id, r);
                self.libv.dirty = true;
            }
            if let Some(i) = edit {
                let t = self.libv.tracks[i].clone();
                self.libv.open_tag_editor(&t);
            }
            if let Some(p) = reveal {
                self.pending.push(Action::Reveal(p));
            }
            if let Some(id) = forget {
                let _ = lib.forget_track(id);
                self.libv.dirty = true;
            }

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if text_button(ui, "PLAY ALL", 70.0).clicked() {
                    play_tracks(core, &self.libv.tracks, 0);
                }
                if text_button(ui, "SHUFFLE ALL", 90.0).clicked() {
                    let mut t = self.libv.tracks.clone();
                    crate::util::Rng::new().shuffle(&mut t);
                    play_tracks(core, &t, 0);
                }
                if text_button(ui, "ENQUEUE ALL", 90.0).clicked() {
                    let paths: Vec<PathBuf> = self.libv.tracks.iter().map(|t| PathBuf::from(&t.path)).collect();
                    core.add_paths(&paths);
                }
                ui.label(egui::RichText::new(format!("{n} shown")).size(11.0).color(TEXT_DIM));
            });
        });
    }

    pub(super) fn dialogs(&mut self, ctx: &egui::Context, core: &mut Core) {
        // ---- tag editor ----
        if self.libv.tag.open {
            let mut open = true;
            let mut save = false;
            egui::Window::new("Edit tags").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
                ui.label(egui::RichText::new(&self.libv.tag.path).size(10.0).color(TEXT_DIM));
                egui::Grid::new("tag_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                    let labels = ["Title", "Artist", "Album", "Album artist", "Genre", "Year", "Track #", "Disc #"];
                    for (k, l) in labels.iter().enumerate() {
                        ui.label(*l);
                        ui.add(egui::TextEdit::singleline(&mut self.libv.tag.f[k]).desired_width(if k >= 5 { 70.0 } else { 300.0 }));
                        ui.end_row();
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button("Save to file").clicked() {
                        save = true;
                    }
                    ui.label(egui::RichText::new(&self.libv.tag.message).color(ACCENT));
                });
            });
            if save {
                if let Some(lib) = &self.lib {
                    let f = &self.libv.tag.f;
                    let num = |s: &str| -> Option<i64> { if s.trim().is_empty() { Some(0) } else { s.trim().parse().ok() } };
                    let u = TagUpdate {
                        title: Some(f[0].clone()),
                        artist: Some(f[1].clone()),
                        album: Some(f[2].clone()),
                        album_artist: Some(f[3].clone()),
                        genre: Some(f[4].clone()),
                        year: num(&f[5]),
                        track: num(&f[6]),
                        disc: num(&f[7]),
                    };
                    match lib.update_tags(self.libv.tag.id, &u) {
                        Ok(t) => {
                            // Refresh any queue entries for this file.
                            for e in core.playlist.iter_mut() {
                                if e.path.to_string_lossy() == t.path {
                                    *e = crate::playlist::entry_for(&e.path.clone(), Some(lib));
                                }
                            }
                            self.libv.dirty = true;
                            open = false;
                        }
                        Err(e) => self.libv.tag.message = format!("Failed: {e}"),
                    }
                }
            }
            self.libv.tag.open = open;
        }

        // ---- organize ----
        if self.libv.organize.open {
            let mut open = true;
            let mut run: Option<bool> = None; // Some(dry_run)
            egui::Window::new("Organize library files").open(&mut open).default_width(640.0).show(ctx, |ui| {
                let o = &mut self.libv.organize;
                ui.label("Move or copy media into a tidy folder structure built from tags.");
                egui::Grid::new("org_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                    ui.label("Destination");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut o.dest).desired_width(380.0));
                        if ui.button("Browse…").clicked() {
                            self.pending.push(Action::OrganizeBrowse);
                        }
                    });
                    ui.end_row();
                    ui.label("Pattern");
                    ui.add(egui::TextEdit::singleline(&mut o.pattern).desired_width(380.0));
                    ui.end_row();
                    ui.label("");
                    ui.label(egui::RichText::new("Tokens: {album_artist} {artist} {album} {title} {track} {disc} {year} {genre}").size(10.0).color(TEXT_DIM));
                    ui.end_row();
                    ui.label("Mode");
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut o.copy, false, "Move");
                        ui.radio_value(&mut o.copy, true, "Copy");
                        ui.checkbox(&mut o.only_shown, "Only tracks shown in the library view");
                    });
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    if ui.button("Preview").clicked() {
                        run = Some(true);
                    }
                    ui.checkbox(&mut o.confirm, "I've reviewed the preview");
                    if ui.add_enabled(o.confirm && !o.preview.is_empty(), egui::Button::new(if o.copy { "Copy files" } else { "Move files" })).clicked() {
                        run = Some(false);
                    }
                    ui.label(egui::RichText::new(&o.message).color(ACCENT));
                });
                ui.separator();
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for it in o.preview.iter().filter(|i| i.status != "unchanged").take(500) {
                        ui.label(egui::RichText::new(format!("[{}] {}\n    → {}", it.status, it.from, it.to)).size(10.5).monospace());
                    }
                });
            });
            if let (Some(dry), Some(lib)) = (run, &self.lib) {
                let o = &mut self.libv.organize;
                let ids: Option<Vec<i64>> = if o.only_shown { Some(self.libv.tracks.iter().map(|t| t.id).collect()) } else { None };
                let dest = PathBuf::from(o.dest.trim());
                if o.dest.trim().is_empty() {
                    o.message = "Choose a destination first".into();
                } else {
                    match lib.organize(&dest, &o.pattern, o.copy, dry, ids.as_deref()) {
                        Ok(items) => {
                            let changes = items.iter().filter(|i| i.status != "unchanged").count();
                            let errors = items.iter().filter(|i| i.status.starts_with("error")).count();
                            o.message = if dry {
                                format!("{changes} file(s) would change")
                            } else {
                                format!("Done: {changes} processed, {errors} error(s)")
                            };
                            o.preview = items;
                            if !dry {
                                o.confirm = false;
                                self.libv.dirty = true;
                                // Paths changed on disk; refresh queue entries.
                                for e in core.playlist.iter_mut() {
                                    if !e.path.exists() {
                                        if let Some(it) = o.preview.iter().find(|i| PathBuf::from(&i.from) == e.path) {
                                            e.path = PathBuf::from(&it.to);
                                        }
                                    }
                                }
                            }
                        }
                        Err(e) => o.message = format!("Failed: {e}"),
                    }
                }
            }
            self.libv.organize.open = open;
        }
    }
}

fn list_row(ui: &mut Ui, text: &str, selected: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::click());
    a11y::row(&resp, text, selected);
    let p = ui.painter();
    if selected {
        p.rect_filled(r, 2.0, SELECT);
    } else if resp.hovered() {
        p.rect_filled(r, 2.0, Color32::from_rgb(0x30, 0x33, 0x40));
    }
    p.with_clip_rect(r).text(r.left_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(12.5), if selected { Color32::WHITE } else { TEXT });
    resp
}

fn play_tracks(core: &mut Core, tracks: &[Track], start: usize) {
    if tracks.is_empty() {
        return;
    }
    core.clear();
    let paths: Vec<PathBuf> = tracks.iter().map(|t| PathBuf::from(&t.path)).collect();
    core.add_paths(&paths);
    core.play_index(start.min(core.playlist.len().saturating_sub(1)));
}
