//! NETWORK tab: DLNA/UPnP media servers (browse and play) and SMB/NFS/AFP shares (open to mount).

use super::skin::*;
use super::{a11y, App};
use crate::core::Core;
use crate::dlna::{Item, Kind, Server, Share};
use crate::playlist::Entry;
use crate::util::fmt_time;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Sense, Ui};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;

type Slot<T> = Arc<Mutex<Option<T>>>;

fn spawn<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Slot<T> {
    let slot = Arc::new(Mutex::new(None));
    let s = slot.clone();
    std::thread::spawn(move || *s.lock() = Some(f()));
    slot
}

/// A folder's items queued in the background: (entries, replace queue, start playing).
type Queued = Result<(Vec<Entry>, bool, bool), String>;

#[derive(Default)]
pub struct NetView {
    started: bool,
    servers: Vec<Server>,
    shares: Vec<Share>,
    discover: Option<Slot<(Vec<Server>, Vec<Share>)>>,
    server: Option<Server>,
    /// Breadcrumb of (object id, title); the first is the server root "0".
    path: Vec<(String, String)>,
    items: Vec<Item>,
    browse: Option<Slot<Result<Vec<Item>, String>>>,
    queue: Option<Slot<Queued>>,
    pending: Option<Slot<Result<(Server, String, String), String>>>,
    filter: String,
    selected: Option<String>,
    status: String,
}

impl NetView {
    fn start_discovery(&mut self) {
        if self.discover.is_some() {
            return;
        }
        self.status = "Searching the network for media servers and shares…".into();
        self.discover = Some(spawn(|| {
            std::thread::scope(|s| {
                let servers = s.spawn(|| crate::dlna::discover(Duration::from_millis(2500)));
                let shares = s.spawn(|| crate::dlna::discover_shares(Duration::from_millis(2500)));
                (servers.join().unwrap_or_default(), shares.join().unwrap_or_default())
            })
        }));
    }

    fn open(&mut self, server: Server, id: String, title: String) {
        if self.server.as_ref().map(|s| &s.id) != Some(&server.id) {
            self.path.clear();
        }
        match self.path.iter().position(|(i, _)| *i == id) {
            Some(k) => self.path.truncate(k + 1),
            None => self.path.push((id.clone(), title)),
        }
        self.server = Some(server.clone());
        self.items.clear();
        self.selected = None;
        self.filter.clear();
        self.status = format!("Opening {}…", self.path.last().map(|p| p.1.as_str()).unwrap_or(""));
        self.browse = Some(spawn(move || crate::dlna::browse(&server, &id, 5000).map_err(|e| e.to_string())));
    }

    /// Open a server folder from outside the tab (MCP `player_show`): the server is looked up by
    /// name or id, and the folder's title fetched, in the background.
    pub fn request_open(&mut self, server: String, folder: String) {
        self.status = format!("Opening {server}…");
        self.pending = Some(spawn(move || {
            let s = crate::dlna::find_server(&server).map_err(|e| e.to_string())?;
            let title = if folder == "0" { s.name.clone() } else { crate::dlna::metadata(&s, &folder).map(|m| m.title).unwrap_or_else(|_| folder.clone()) };
            Ok((s, folder, title))
        }));
    }

    fn queue_folder(&mut self, id: String, replace: bool, play: bool) {
        let Some(server) = self.server.clone() else { return };
        if self.queue.is_some() {
            return;
        }
        self.status = "Collecting items…".into();
        self.queue = Some(spawn(move || {
            crate::dlna::collect(&server, &id, 4, 5000)
                .map(|v| (v.iter().filter_map(Item::entry).collect(), replace, play))
                .map_err(|e| e.to_string())
        }));
    }
}

fn kind_icon(k: Kind) -> &'static str {
    match k {
        Kind::Folder => "▸",
        Kind::Audio => "♪",
        Kind::Video => "▶",
        Kind::Image => "▣",
        Kind::Other => "·",
    }
}

impl App {
    pub(super) fn net_view(&mut self, ui: &mut Ui, core: &mut Core) {
        let nv = &mut self.net;
        if !nv.started {
            nv.started = true;
            nv.servers = crate::dlna::known_servers();
            nv.start_discovery();
        }
        // ---- collect background results ----
        if let Some(r) = nv.pending.as_ref().and_then(|j| j.lock().take()) {
            nv.pending = None;
            match r {
                Ok((s, folder, title)) => {
                    if !nv.servers.iter().any(|x| x.id == s.id) {
                        nv.servers.push(s.clone());
                    }
                    if folder != "0" {
                        nv.path = vec![("0".into(), s.name.clone())];
                        nv.server = Some(s.clone());
                    }
                    nv.open(s, folder, title);
                }
                Err(e) => nv.status = e,
            }
        }
        if let Some(r) = nv.discover.as_ref().and_then(|j| j.lock().take()) {
            nv.discover = None;
            let (servers, shares) = r;
            nv.status = format!("{} media server(s), {} file share(s) found", servers.len(), shares.len());
            if servers.is_empty() && shares.is_empty() {
                nv.status = "Nothing found. Media servers must have DLNA/UPnP sharing turned on and be on the same network.".into();
            }
            nv.servers = servers;
            nv.shares = shares;
        }
        if let Some(r) = nv.browse.as_ref().and_then(|j| j.lock().take()) {
            nv.browse = None;
            match r {
                Ok(items) => {
                    let (f, m) = (items.iter().filter(|i| i.kind == Kind::Folder).count(), items.iter().filter(|i| i.playable()).count());
                    nv.status = format!("{f} folder(s), {m} playable item(s)");
                    nv.items = items;
                }
                Err(e) => nv.status = e,
            }
        }
        let mut toast = None;
        if let Some(r) = nv.queue.as_ref().and_then(|j| j.lock().take()) {
            nv.queue = None;
            match r {
                Ok((entries, replace, play)) if !entries.is_empty() => {
                    let n = core.add_entries(entries, replace, play);
                    nv.status = format!("Queued {n} item(s)");
                    toast = Some(format!("Queued {n} item(s) from the network"));
                }
                Ok(_) => nv.status = "No playable items in that folder".into(),
                Err(e) => nv.status = e,
            }
        }

        // ---- toolbar ----
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if text_button(ui, "DISCOVER", 76.0).on_hover_text("Search for DLNA/UPnP media servers and SMB/NFS/AFP shares").clicked() {
                nv.start_discovery();
            }
            if nv.discover.is_some() || nv.browse.is_some() || nv.queue.is_some() {
                ui.add(egui::Spinner::new().size(14.0));
            }
            ui.label(egui::RichText::new(&nv.status).size(11.0).color(TEXT_DIM));
        });
        ui.add_space(4.0);

        let mut open: Option<(Server, String, String)> = None;
        let mut queue_folder: Option<(String, bool, bool)> = None;
        let mut add: Option<(Vec<Entry>, bool)> = None;
        let h = ui.available_height();
        ui.horizontal_top(|ui| {
            // ---- left: servers and shares ----
            ui.allocate_ui_with_layout(vec2(240.0, h), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(240.0);
                egui::ScrollArea::vertical().id_salt("net_sources").auto_shrink([false, false]).show(ui, |ui| {
                    ui.label(egui::RichText::new("MEDIA SERVERS").size(10.0).color(ACCENT));
                    if nv.servers.is_empty() {
                        ui.label(egui::RichText::new("none found yet").size(10.5).color(TEXT_DIM));
                    }
                    for s in &nv.servers {
                        let active = nv.server.as_ref().map(|x| &x.id) == Some(&s.id);
                        let (r, resp) = ui.allocate_exact_size(vec2(232.0, 34.0), Sense::click());
                        a11y::choice(&resp, &format!("Media server {}", s.name), active);
                        let p = ui.painter();
                        bevel(p, r, resp.is_pointer_button_down_on(), if active { SELECT } else if resp.hovered() { PANEL_HI } else { PANEL });
                        let p = p.with_clip_rect(r.shrink(3.0));
                        p.text(r.left_top() + vec2(8.0, 4.0), Align2::LEFT_TOP, &s.name, FontId::proportional(13.0), Color32::WHITE);
                        let sub = [s.manufacturer.as_str(), s.model.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" ");
                        p.text(r.left_bottom() + vec2(8.0, -4.0), Align2::LEFT_BOTTOM, sub, FontId::proportional(10.0), TEXT_DIM);
                        if resp.clicked() {
                            open = Some((s.clone(), "0".into(), s.name.clone()));
                        }
                        resp.on_hover_text(&s.location);
                    }
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new("FILE SHARES").size(10.0).color(ACCENT));
                    if nv.shares.is_empty() {
                        ui.label(egui::RichText::new("none announced").size(10.5).color(TEXT_DIM));
                    }
                    for sh in &nv.shares {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(sh.kind.to_uppercase()).monospace().size(10.0).color(LCD_TEXT));
                            ui.label(egui::RichText::new(&sh.name).size(12.0).color(TEXT)).on_hover_text(format!("{}\n{}", sh.url, sh.hostname));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if text_button(ui, "OPEN", 44.0)
                                    .on_hover_text("Mount it with your system's file manager, then add the folder to the library")
                                    .clicked()
                                {
                                    toast = Some(match crate::dlna::open_share(&sh.url) {
                                        Ok(()) => format!("Opening {} — add its music folder in LIBRARY once it's mounted", sh.url),
                                        Err(e) => e.to_string(),
                                    });
                                }
                            });
                        });
                    }
                });
            });
            ui.separator();

            // ---- right: folder listing ----
            ui.vertical(|ui| {
                let Some(server) = nv.server.clone() else {
                    ui.add_space(30.0);
                    ui.label(egui::RichText::new("Pick a media server on the left to browse it.").color(TEXT_DIM));
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new("NAS boxes, Plex, Jellyfin, Emby, MiniDLNA, Windows media sharing and many TVs and game consoles serve media over DLNA/UPnP.").size(11.0).color(TEXT_DIM));
                    return;
                };
                ui.horizontal(|ui| {
                    if nv.path.len() > 1 && text_button(ui, "◂ UP", 44.0).clicked() {
                        let (id, t) = nv.path[nv.path.len() - 2].clone();
                        open = Some((server.clone(), id, t));
                    }
                    for (k, (id, t)) in nv.path.iter().enumerate() {
                        if k > 0 {
                            ui.label(egui::RichText::new("›").color(TEXT_DIM));
                        }
                        let last = k + 1 == nv.path.len();
                        let txt = egui::RichText::new(t).size(12.0).color(if last { Color32::WHITE } else { LCD_TEXT });
                        if ui.add(egui::Label::new(txt).sense(Sense::click())).clicked() && !last {
                            open = Some((server.clone(), id.clone(), t.clone()));
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut nv.filter).hint_text("Filter…").desired_width(160.0));
                    let here = nv.path.last().map(|p| p.0.clone()).unwrap_or_else(|| "0".into());
                    if text_button(ui, "PLAY ALL", 70.0).on_hover_text("Replace the queue with everything in this folder and its sub-folders").clicked() {
                        queue_folder = Some((here.clone(), true, true));
                    }
                    if text_button(ui, "ADD ALL", 62.0).on_hover_text("Add everything in this folder and its sub-folders to the queue").clicked() {
                        queue_folder = Some((here, false, false));
                    }
                });
                ui.add_space(2.0);

                let f = nv.filter.to_lowercase();
                let shown: Vec<&Item> = nv
                    .items
                    .iter()
                    .filter(|i| f.is_empty() || i.title.to_lowercase().contains(&f) || i.artist.to_lowercase().contains(&f) || i.album.to_lowercase().contains(&f))
                    .collect();
                let playing = core.current.and_then(|i| core.playlist.get(i)).map(|e| e.path.to_string_lossy().to_string());
                let w = ui.available_width();
                let list_id = ui.id().with("net_items_keys");
                let list_rect = egui::Rect::from_min_size(ui.cursor().min, ui.available_size());
                let cursor = nv.selected.as_deref().and_then(|s| shown.iter().position(|i| i.id == s));
                let (nav, scroll, lresp) = super::list_nav(ui, list_id, list_rect, shown.len(), cursor, 20.0);
                let describe = |it: &Item| {
                    let kind = match it.kind {
                        Kind::Folder => "Folder",
                        Kind::Audio => "Audio",
                        Kind::Video => "Video",
                        Kind::Image => "Picture",
                        Kind::Other => "File",
                    };
                    let mut s = format!("{kind}, {}", it.title);
                    if !it.artist.is_empty() {
                        s += &format!(", by {}", it.artist);
                    }
                    match (it.kind, it.children, it.duration) {
                        _ if it.live => s += ", live",
                        (Kind::Folder, Some(c), _) => s += &format!(", {c} items"),
                        (_, _, Some(d)) => s += &format!(", {}", fmt_time(d)),
                        _ => {}
                    }
                    if it.entry().is_some_and(|e| playing.as_deref() == Some(e.path.to_string_lossy().as_ref())) {
                        s += ", playing";
                    }
                    s
                };
                let current = nav.moved_to.or(cursor).and_then(|i| shown.get(i)).map(|it| describe(it));
                a11y::list(&lresp, &format!("Items, {}", shown.len()), current.as_deref());
                if let Some(i) = nav.moved_to {
                    nv.selected = Some(shown[i].id.clone());
                }
                if let Some(it) = cursor.filter(|_| nav.activate).map(|i| shown[i]) {
                    if it.kind == Kind::Folder {
                        open = Some((server.clone(), it.id.clone(), it.title.clone()));
                    } else if let Some(e) = it.entry() {
                        add = Some((vec![e], true));
                    }
                }
                let mut row_clicked = false;
                let menu_row = cursor.filter(|_| nav.menu).map(|i| shown[i].id.clone());
                let mut sa = egui::ScrollArea::vertical().id_salt("net_items").auto_shrink([false, false]);
                if let Some(o) = scroll {
                    sa = sa.vertical_scroll_offset(o);
                }
                let out = sa.show_rows(ui, 20.0, shown.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for it in &shown[range] {
                        let (r, resp) = ui.allocate_exact_size(vec2(w, 20.0), Sense::CLICK);
                        row_clicked |= resp.clicked() || resp.secondary_clicked();
                        if menu_row.as_deref() == Some(it.id.as_str()) {
                            super::open_row_menu(&resp);
                        }
                        a11y::row(&resp, &describe(it), nv.selected.as_deref() == Some(it.id.as_str()));
                        let sel = nv.selected.as_deref() == Some(it.id.as_str());
                        let is_playing = it.entry().is_some_and(|e| playing.as_deref() == Some(e.path.to_string_lossy().as_ref()));
                        let p = ui.painter();
                        if sel {
                            p.rect_filled(r, 0.0, SELECT);
                        } else if resp.hovered() {
                            p.rect_filled(r, 0.0, PANEL);
                        }
                        let col = if is_playing {
                            LCD_ON
                        } else if it.kind == Kind::Folder {
                            ACCENT
                        } else if it.playable() {
                            TEXT
                        } else {
                            TEXT_DIM
                        };
                        let p = p.with_clip_rect(r);
                        p.text(pos2(r.left() + 6.0, r.center().y), Align2::LEFT_CENTER, kind_icon(it.kind), FontId::monospace(12.0), col);
                        let mut title = it.title.clone();
                        if !it.artist.is_empty() {
                            title = format!("{} — {}", it.artist, title);
                        }
                        p.with_clip_rect(egui::Rect::from_min_max(r.min, pos2(r.right() - 90.0, r.bottom()))).text(
                            pos2(r.left() + 24.0, r.center().y),
                            Align2::LEFT_CENTER,
                            title,
                            FontId::proportional(13.0),
                            col,
                        );
                        let right = match (it.kind, it.children, it.duration) {
                            _ if it.live => "LIVE".to_string(),
                            (Kind::Folder, Some(c), _) => format!("{c}"),
                            (_, _, Some(d)) => fmt_time(d),
                            _ => String::new(),
                        };
                        p.text(pos2(r.right() - 8.0, r.center().y), Align2::RIGHT_CENTER, right, FontId::monospace(11.0), TEXT_DIM);

                        if resp.clicked() {
                            nv.selected = Some(it.id.clone());
                        }
                        if super::activated(&resp) {
                            if it.kind == Kind::Folder {
                                open = Some((server.clone(), it.id.clone(), it.title.clone()));
                            } else if let Some(e) = it.entry() {
                                add = Some((vec![e], true));
                            }
                        }
                        let it2 = (*it).clone();
                        resp.context_menu(|ui| {
                            if it2.kind == Kind::Folder {
                                if ui.button("Open").clicked() {
                                    open = Some((server.clone(), it2.id.clone(), it2.title.clone()));
                                    ui.close();
                                }
                                if ui.button("Play folder").clicked() {
                                    queue_folder = Some((it2.id.clone(), true, true));
                                    ui.close();
                                }
                                if ui.button("Add folder to queue").clicked() {
                                    queue_folder = Some((it2.id.clone(), false, false));
                                    ui.close();
                                }
                            } else if let Some(e) = it2.entry() {
                                if ui.button("Play").clicked() {
                                    add = Some((vec![e.clone()], true));
                                    ui.close();
                                }
                                if ui.button("Add to queue").clicked() {
                                    add = Some((vec![e], false));
                                    ui.close();
                                }
                                if let Some(u) = &it2.url {
                                    if ui.button("Copy URL").clicked() {
                                        ui.ctx().copy_text(u.clone());
                                        ui.close();
                                    }
                                }
                            } else {
                                ui.label("Not playable");
                            }
                        });
                    }
                });
                super::list_nav_seen(ui, list_id, &out);
                if row_clicked {
                    ui.memory_mut(|m| m.request_focus(list_id));
                }
                if nv.items.is_empty() && nv.browse.is_none() {
                    ui.label(egui::RichText::new("This folder is empty.").color(TEXT_DIM));
                }
            });
        });

        if let Some((s, id, t)) = open {
            nv.open(s, id, t);
        }
        if let Some((id, replace, play)) = queue_folder {
            nv.queue_folder(id, replace, play);
        }
        if let Some((entries, play)) = add {
            core.add_entries(entries, false, play);
        }
        if let Some(t) = toast {
            self.toast(t);
        }
    }
}
