//! The desktop GUI: player, equalizer and playlist on the left; visualizer / video /
//! library on the right.

mod a11y;
mod classic;
mod file_browser;
mod library_view;
mod net_view;
mod tv_view;
pub mod skin;

use crate::audio::dsp::{eq_presets, EQ_LABELS};
use crate::core::{Core, PlayState, Repeat, Tab};
use crate::library::Library;
use crate::util::fmt_time;
use crate::viz::stage::{Stage, PRESETS};
use crate::viz::{classic_bar_color, Analyzer, FFT_N, SPECTRUM_BANDS, WAVE_LEN};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, ColorImage, FontId, Key, Rect, Sense, Stroke, TextureHandle, TextureOptions, Ui,
};
use library_view::LibView;
use parking_lot::Mutex;
use skin::*;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const LEFT_W: f32 = 460.0;
const ROW_H: f32 = 18.0;

pub fn run(files: Vec<PathBuf>) -> anyhow::Result<()> {
    let (core, ctx_slot) = start_core(files)?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([960.0, 600.0])
            .with_title("RustyAmp")
            .with_icon(app_icon())
            .with_drag_and_drop(true),
        ..Default::default()
    };
    run_with(core, ctx_slot, options)
}

/// Android: the same player inside the NativeActivity window.
#[cfg(target_os = "android")]
pub fn run_android(app: android_activity::AndroidApp) -> anyhow::Result<()> {
    let (core, ctx_slot) = start_core(vec![])?;
    let core2 = core.clone();
    crate::android::on_destroy(move || {
        if let Some(c) = core2.try_lock_for(std::time::Duration::from_secs(2)) {
            c.save_settings();
        }
    });
    let options = eframe::NativeOptions { android_app: Some(app), ..Default::default() };
    run_with(core, ctx_slot, options)
}

fn run_with(core: Arc<Mutex<Core>>, ctx_slot: Arc<Mutex<Option<egui::Context>>>, options: eframe::NativeOptions) -> anyhow::Result<()> {
    let core2 = core.clone();
    let res = eframe::run_native(
        "RustyAmp",
        options,
        Box::new(move |cc| {
            skin::setup_style(&cc.egui_ctx);
            *ctx_slot.lock() = Some(cc.egui_ctx.clone());
            Ok(Box::new(App::new(core2)))
        }),
    );
    core.lock().save_settings();
    crate::control::remove_control_file();
    res.map_err(|e| anyhow::anyhow!("{e}"))
}

/// The player core plus its background threads (queue ticker, web remote, control socket).
fn start_core(files: Vec<PathBuf>) -> anyhow::Result<(Arc<Mutex<Core>>, Arc<Mutex<Option<egui::Context>>>)> {
    let core = Arc::new(Mutex::new(Core::new()));
    if !files.is_empty() {
        let mut c = core.lock();
        c.clear();
        if c.add_paths(&files) > 0 {
            c.play_index(0);
        }
    } else {
        let mut c = core.lock();
        if !c.intro_played {
            c.play_intro();
        }
    }

    // Queue advancement + periodic settings save, independent of GUI repaints.
    {
        let core = core.clone();
        std::thread::Builder::new().name("tick".into()).spawn(move || {
            let mut last_save = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(100));
                let mut c = core.lock();
                c.tick();
                if last_save.elapsed() > Duration::from_secs(20) {
                    c.save_settings();
                    last_save = Instant::now();
                }
            }
        })?;
    }

    crate::remote::init(core.clone());
    let ctx_slot: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
    {
        let slot = ctx_slot.clone();
        if let Err(e) = crate::control::start_server(
            core.clone(),
            Arc::new(move || {
                if let Some(ctx) = slot.lock().as_ref() {
                    ctx.request_repaint();
                }
            }),
        ) {
            eprintln!("rustyamp: control server unavailable: {e}");
        }
    }

    Ok((core, ctx_slot))
}

/// RustyAmp's own window icon. Without one eframe uses its default (the egui "E"), which on
/// macOS also replaces the app's Dock icon once the window opens.
/// Open or play a list row: a double click on desktop, a single tap on touch screens.
pub(crate) fn activated(r: &egui::Response) -> bool {
    r.double_clicked() || (cfg!(target_os = "android") && r.clicked())
}

/// Focus ring colour: bright amber, well above 3:1 against every panel colour.
const FOCUS_RING: Color32 = Color32::from_rgb(0xff, 0xd0, 0x40);

/// Keyboard result for a list.
pub(crate) struct ListNav {
    /// The row the keyboard moved to, if it moved.
    pub moved_to: Option<usize>,
    /// Enter was pressed on `cursor`.
    pub activate: bool,
    /// Shift+F10: open the cursor row's right-click menu.
    pub menu: bool,
}

/// Open a list row's right-click menu from the keyboard, just below the row. Tab then moves into
/// the menu (its items come right after the list in the focus order) and Escape closes it.
pub(crate) fn open_row_menu(resp: &egui::Response) {
    let id = egui::Popup::default_response_id(resp);
    // A context menu reads its position from memory (PopupAnchor::PointerFixed); open_popup_at is
    // the only way to set it in egui 0.32.
    #[allow(deprecated)]
    resp.ctx.memory_mut(|m| m.open_popup_at(id, resp.rect.left_bottom() + vec2(24.0, 0.0)));
}

/// Arrow / Page / Home / End / Enter handling for a list that is focused as one Tab stop.
/// `cursor` is the selected row; `page` how many rows fit.
pub(crate) fn list_keys(ui: &Ui, id: egui::Id, n: usize, cursor: Option<usize>, page: usize) -> ListNav {
    let mut nav = ListNav { moved_to: None, activate: false, menu: false };
    if n == 0 || !ui.memory(|m| m.has_focus(id)) {
        return nav;
    }
    // Keep vertical arrows for the list instead of moving focus to another widget.
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(id, egui::EventFilter { vertical_arrows: true, horizontal_arrows: false, tab: false, escape: false })
    });
    use egui::Modifiers as M;
    let (down, up, pd, pu, home, end, enter, menu) = ui.input_mut(|i| {
        (
            i.count_and_consume_key(M::NONE, Key::ArrowDown),
            i.count_and_consume_key(M::NONE, Key::ArrowUp),
            i.count_and_consume_key(M::NONE, Key::PageDown),
            i.count_and_consume_key(M::NONE, Key::PageUp),
            i.consume_key(M::NONE, Key::Home),
            i.consume_key(M::NONE, Key::End),
            i.consume_key(M::NONE, Key::Enter),
            i.consume_key(M::SHIFT, Key::F10),
        )
    });
    nav.menu = menu && cursor.is_some();
    let page = page.max(1) as i64;
    let last = n as i64 - 1;
    let step = down as i64 - up as i64 + (pd as i64 - pu as i64) * page;
    let target = if home {
        Some(0)
    } else if end {
        Some(last)
    } else if step != 0 {
        Some(match cursor {
            Some(c) => (c.min(n - 1) as i64 + step).clamp(0, last),
            None => if step > 0 { 0 } else { last },
        })
    } else {
        None
    };
    nav.moved_to = target.map(|t| t as usize);
    nav.activate = enter && cursor.is_some();
    nav
}

/// A `show_rows` list as a single Tab stop. Call before drawing the rows (whose own Sense must
/// not be focusable); `rect` is where the list will be. Returns the keys and, when the cursor
/// moved off screen, the scroll offset that brings it back into view.
pub(crate) fn list_nav(ui: &mut Ui, id: egui::Id, rect: Rect, n: usize, cursor: Option<usize>, row_h: f32) -> (ListNav, Option<f32>, egui::Response) {
    let resp = ui.interact(rect, id, Sense::FOCUSABLE);
    let (off, view_h) = ui.data(|d| d.get_temp::<(f32, f32)>(id)).unwrap_or((0.0, rect.height()));
    let nav = list_keys(ui, id, n, cursor, (view_h / row_h).floor() as usize);
    let scroll = nav.moved_to.and_then(|i| {
        let y = i as f32 * row_h;
        if y < off {
            Some(y)
        } else if y + row_h > off + view_h {
            Some(y + row_h - view_h)
        } else {
            None
        }
    });
    (nav, scroll, resp)
}

/// Remember where a `list_nav` list is scrolled, for the next frame's keyboard moves.
pub(crate) fn list_nav_seen<R>(ui: &Ui, id: egui::Id, out: &egui::scroll_area::ScrollAreaOutput<R>) {
    ui.data_mut(|d| d.insert_temp(id, (out.state.offset.y, out.inner_rect.height())));
}

fn app_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon.png")).unwrap_or_default()
}

enum Action {
    OpenFiles,
    OpenFolder,
    LoadM3u,
    SaveM3u,
    AddLibFolder,
    OrganizeBrowse,
    InstallSkin,
    Reveal(PathBuf),
}

/// What a file or folder pick is for (desktop: a native dialog; Android: the in-app browser).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pick {
    OpenFiles,
    OpenFolder,
    LoadM3u,
    AddLibFolder,
    OrganizeBrowse,
    InstallSkin,
}

impl Pick {
    fn title(self) -> &'static str {
        match self {
            Pick::OpenFiles => "Add files",
            Pick::OpenFolder => "Add folder",
            Pick::LoadM3u => "Load playlist",
            Pick::AddLibFolder => "Add a folder to the library",
            Pick::OrganizeBrowse => "Choose destination folder",
            Pick::InstallSkin => "Install skin",
        }
    }
    fn mode(self) -> file_browser::Mode {
        match self {
            Pick::OpenFiles => file_browser::Mode::Files,
            Pick::LoadM3u | Pick::InstallSkin => file_browser::Mode::File,
            Pick::OpenFolder | Pick::AddLibFolder | Pick::OrganizeBrowse => file_browser::Mode::Folder,
        }
    }
    fn exts(self) -> Vec<&'static str> {
        match self {
            Pick::OpenFiles => {
                let mut v = crate::util::AUDIO_EXTS.to_vec();
                v.extend_from_slice(crate::util::VIDEO_EXTS);
                v.extend_from_slice(crate::util::PLAYLIST_EXTS);
                v
            }
            Pick::LoadM3u => crate::util::PLAYLIST_EXTS.to_vec(),
            Pick::InstallSkin => vec!["wsz", "zip"],
            _ => Vec::new(),
        }
    }
}

#[derive(Default)]
struct UpdUi {
    available: Option<crate::update::Available>,
    status: String,
    busy: bool,
    quit: bool,
}

impl UpdUi {
    /// Shared state, with the daily background check already started.
    fn start() -> Arc<Mutex<UpdUi>> {
        let u = Arc::new(Mutex::new(UpdUi::default()));
        let u2 = u.clone();
        std::thread::spawn(move || {
            if let Some(a) = crate::update::check_if_due() {
                u2.lock().available = Some(a);
            }
        });
        u
    }
}

struct ScanState {
    running: bool,
    count: usize,
    current: String,
    summary: String,
}

pub struct App {
    core: Arc<Mutex<Core>>,
    analyzer: Analyzer,
    stage: Stage,
    stage_tex: Option<TextureHandle>,
    video_tex: Option<TextureHandle>,
    video_seq: u64,
    wl: Vec<f32>,
    wr: Vec<f32>,
    mini_bars: [f32; 24],
    mini_peaks: [f32; 24],
    mini_peak_v: [f32; 24],
    tab: Tab,
    stage_full: bool,
    show_eq: bool,
    small_screen_init: bool,
    /// The saved text size has been applied (desktop zoom).
    zoom_init: bool,
    /// Android: the title the playback foreground service was started with (None = stopped).
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    fgs_title: Option<String>,
    /// Focus is being moved with the keyboard, so show the focus ring.
    kb_focus: bool,
    /// Debug builds: queued RUSTYAMP_TEST_KEYS presses.
    test_keys: Option<Vec<(Instant, String)>>,
    /// Reduce-motion smoothing of visualizer frames.
    flash: crate::viz::calm::FlashLimiter,
    /// The left column is in a scroll area (the playlist then gets a fixed height).
    left_scroll: bool,
    /// Width of the tab row's right-hand toolbar last frame (to decide the tab row layout).
    toolbar_w: f32,
    show_pl: bool,
    remaining: bool,
    pl_sel: BTreeSet<usize>,
    pl_anchor: Option<usize>,
    pl_scroll_to: Option<usize>,
    last_current: Option<usize>,
    seek_drag: Option<f32>,
    marquee: f32,
    last_frame: Instant,
    last_cycle: Instant,
    last_preset_gen: u64,
    preset_shown_at: Instant,
    track_shown_at: Instant,
    lib: Option<Library>,
    libv: LibView,
    tv: tv_view::TvView,
    net: net_view::NetView,
    scan: Option<Arc<Mutex<ScanState>>>,
    pending: Vec<Action>,
    toast: Option<(String, Instant)>,
    show_remote: bool,
    classic: Option<classic::ClassicSkin>,
    skin_gen: u64,
    show_skins: bool,
    skin_url: String,
    cl_pl_top: usize,
    cl_pl_scroll: f32,
    frames: u64,
    upd: Arc<Mutex<UpdUi>>,
    show_update: bool,
    started: Instant,
    /// Android: the in-app file browser and what its pick is for.
    browser: Option<(file_browser::FileBrowser, Pick)>,
}

impl App {
    /// Phones: scale the UI down so the desktop layout fits (at least ~1180×560 points), keep it
    /// clear of the navigation bar, and start with the equalizer folded away on short screens.
    fn fit_small_screen(&mut self, ctx: &egui::Context, text_scale: f32) {
        let ppp = ctx.pixels_per_point();
        let px = ctx.screen_rect().size() * ppp;
        let native = ctx.native_pixels_per_point().unwrap_or(ppp);
        let target = (px.x / 1180.0).min(px.y / 560.0).min(native).max(0.75) * text_scale;
        if (target - ppp).abs() > 0.02 {
            ctx.set_pixels_per_point(target);
        }
        if !self.small_screen_init && px.x > 0.0 {
            self.small_screen_init = true;
            if px.y / target < 760.0 {
                self.show_eq = false;
            }
        }
        let [l, t, r, b] = crate::safe_insets_px().map(|v| v / ctx.pixels_per_point());
        let pad = |w: f32| w.round().max(0.0);
        if pad(r) > 0.0 {
            egui::SidePanel::right("safe_right").exact_width(pad(r)).resizable(false).show_separator_line(false).frame(egui::Frame::new().fill(BG)).show(ctx, |_| {});
        }
        if pad(l) > 0.0 {
            egui::SidePanel::left("safe_left").exact_width(pad(l)).resizable(false).show_separator_line(false).frame(egui::Frame::new().fill(BG)).show(ctx, |_| {});
        }
        if pad(t) > 0.0 {
            egui::TopBottomPanel::top("safe_top").exact_height(pad(t)).resizable(false).show_separator_line(false).frame(egui::Frame::new().fill(BG)).show(ctx, |_| {});
        }
        if pad(b) > 0.0 {
            egui::TopBottomPanel::bottom("safe_bottom").exact_height(pad(b)).resizable(false).show_separator_line(false).frame(egui::Frame::new().fill(BG)).show(ctx, |_| {});
        }
    }

    fn new(core: Arc<Mutex<Core>>) -> Self {
        let preset_gen = core.lock().viz.preset_gen;
        let start_tab = start_tab(cfg!(target_os = "android"), core.lock().playlist.is_empty());
        App {
            core,
            analyzer: Analyzer::new(),
            stage: Stage::new(480, 270),
            stage_tex: None,
            video_tex: None,
            video_seq: 0,
            wl: Vec::with_capacity(FFT_N),
            wr: Vec::with_capacity(FFT_N),
            mini_bars: [0.0; 24],
            mini_peaks: [0.0; 24],
            mini_peak_v: [0.0; 24],
            tab: start_tab,
            stage_full: false,
            show_eq: true,
            small_screen_init: false,
            zoom_init: false,
            fgs_title: None,
            kb_focus: false,
            test_keys: None,
            flash: Default::default(),
            left_scroll: false,
            toolbar_w: 300.0,
            show_pl: true,
            remaining: false,
            pl_sel: BTreeSet::new(),
            pl_anchor: None,
            pl_scroll_to: None,
            last_current: None,
            seek_drag: None,
            marquee: 0.0,
            last_frame: Instant::now(),
            last_cycle: Instant::now(),
            last_preset_gen: preset_gen,
            preset_shown_at: Instant::now(),
            track_shown_at: Instant::now(),
            lib: Library::open_default().ok(),
            libv: LibView::default(),
            tv: Default::default(),
            net: Default::default(),
            scan: None,
            pending: Vec::new(),
            toast: None,
            show_remote: false,
            classic: None,
            skin_gen: u64::MAX,
            show_skins: false,
            skin_url: String::new(),
            cl_pl_top: 0,
            cl_pl_scroll: 0.0,
            frames: 0,
            upd: UpdUi::start(),
            show_update: false,
            started: Instant::now(),
            browser: None,
        }
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    // ---- keyboard & drops ----------------------------------------------------------------

    fn handle_input(&mut self, ctx: &egui::Context, core: &mut Core) {
        let mut dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        let (skins, rest): (Vec<PathBuf>, Vec<PathBuf>) = dropped.into_iter().partition(|p| crate::util::ext_of(p) == "wsz");
        dropped = rest;
        for p in skins {
            match crate::skin::install_file(&p) {
                Ok(name) => {
                    let _ = core.execute("skin", &serde_json::json!({ "name": name }));
                    self.toast(format!("Installed skin {name}"));
                }
                Err(e) => self.toast(format!("{e:#}")),
            }
        }
        if !dropped.is_empty() {
            if self.tab == Tab::Library {
                self.import_to_library(&dropped);
            } else {
                let was_empty = core.playlist.is_empty();
                let start = core.playlist.len();
                let n = core.add_paths(&dropped);
                if n > 0 && (was_empty || core.state == PlayState::Stopped) {
                    core.play_index(start);
                }
                self.toast(format!("Added {n} item(s) to the playlist"));
            }
        }

        // Typing in a text field: no shortcuts. (egui's wants_keyboard_input() is true for any
        // focused widget, including buttons, so check for a text field directly.)
        let focused = ctx.memory(|m| m.focused());
        if focused.is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some()) {
            return;
        }
        // A focused widget gets Space/Enter (activate) and arrows (move focus / move in a list);
        // the global shortcuts only take them when nothing has focus. Ctrl/⌘ + arrows always
        // seek and change the volume.
        let focus_clicks = focused.and_then(|id| ctx.read_response(id)).is_some_and(|r| r.sense.senses_click());
        let (cmd, keys) = ctx.input(|i| {
            let k = |key: Key| i.key_pressed(key);
            (
                i.modifiers.command,
                [
                    k(Key::Z), k(Key::X), k(Key::C), k(Key::V), k(Key::B), k(Key::Space),
                    k(Key::ArrowLeft), k(Key::ArrowRight), k(Key::ArrowUp), k(Key::ArrowDown),
                    k(Key::F), k(Key::N), k(Key::P), k(Key::Delete) || k(Key::Backspace), k(Key::Escape),
                    k(Key::O), k(Key::L), k(Key::Enter),
                ],
            )
        });
        let [z, x, c, v, b, space, left, right, up, down, f, n, p, del, esc, o, l, enter] = keys;
        if cmd && o {
            self.pending.push(Action::OpenFiles);
            return;
        }
        if cmd && l {
            self.pending.push(Action::OpenFolder);
            return;
        }
        let (space, enter) = (space && !focus_clicks, enter && focused.is_none());
        let (left, right, up, down) = if cmd || focused.is_none() { (left, right, up, down) } else { (false, false, false, false) };
        if esc && self.close_top_dialog() {
            return;
        }
        if z { core.previous(); }
        if x { core.play(); }
        if c || space { core.toggle(); }
        if v { core.stop(); }
        if b { core.next(); }
        if left { let t = core.engine.position() - 5.0; core.seek(t); }
        if right { let t = core.engine.position() + 5.0; core.seek(t); }
        if up { core.engine.set_volume(core.engine.volume() + 0.05); }
        if down { core.engine.set_volume(core.engine.volume() - 0.05); }
        if f { self.set_stage_full(ctx, !self.stage_full); }
        if n { core.set_preset(core.viz.stage_preset + 1); }
        if p { core.set_preset(core.viz.stage_preset + PRESETS.len() - 1); }
        if esc && self.stage_full { self.set_stage_full(ctx, false); }
        if del && !self.pl_sel.is_empty() && self.tab != Tab::Library {
            let sel: Vec<usize> = self.pl_sel.iter().cloned().collect();
            core.remove_indices(sel);
            self.pl_sel.clear();
        }
        if enter {
            if let Some(&i) = self.pl_sel.iter().next() {
                core.play_index(i);
            }
        }
    }

    /// Escape closes the front-most dialog. Returns whether one was open.
    fn close_top_dialog(&mut self) -> bool {
        for open in [&mut self.libv.tag.open, &mut self.libv.organize.open, &mut self.show_update, &mut self.show_skins, &mut self.show_remote] {
            if *open {
                *open = false;
                return true;
            }
        }
        false
    }

    /// Draw a ring around the focused widget while the keyboard is being used to move focus.
    fn focus_ring(&mut self, ctx: &egui::Context) {
        let (tab, pointer) = ctx.input(|i| (i.key_pressed(Key::Tab), i.pointer.any_pressed()));
        if tab {
            self.kb_focus = true;
        } else if pointer {
            self.kb_focus = false;
        }
        if !self.kb_focus {
            return;
        }
        let Some(r) = ctx.memory(|m| m.focused()).and_then(|id| ctx.read_response(id)) else { return };
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("focus_ring")));
        let rect = r.rect.expand(1.0);
        p.rect_stroke(rect, 3.0, Stroke::new(2.0f32, FOCUS_RING), egui::StrokeKind::Outside);
    }

    fn set_stage_full(&mut self, ctx: &egui::Context, full: bool) {
        self.stage_full = full;
        if full && matches!(self.tab, Tab::Library | Tab::Tv | Tab::Network) {
            self.tab = Tab::Visualizer;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(full));
    }

    fn import_to_library(&mut self, paths: &[PathBuf]) {
        let Some(lib) = &self.lib else { return };
        let mut folders = Vec::new();
        let mut files = Vec::new();
        for p in paths {
            if p.is_dir() {
                if let Ok(f) = lib.add_folder(p) {
                    folders.push(f);
                }
            } else {
                files.push(p.clone());
            }
        }
        if !files.is_empty() {
            let n = lib.import_files(&files).unwrap_or(0);
            self.toast(format!("Imported {n} file(s)"));
            self.libv.dirty = true;
        }
        if !folders.is_empty() {
            self.start_scan();
        }
    }

    fn start_scan(&mut self) {
        if self.scan.as_ref().map(|s| s.lock().running).unwrap_or(false) {
            return;
        }
        let st = Arc::new(Mutex::new(ScanState { running: true, count: 0, current: String::new(), summary: String::new() }));
        self.scan = Some(st.clone());
        std::thread::spawn(move || {
            let res = Library::open_default().and_then(|mut lib| {
                lib.scan_all(&mut |n, p| {
                    if n % 25 == 0 || n < 25 {
                        let mut s = st.lock();
                        s.count = n;
                        s.current = p.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                    }
                })
            });
            let mut s = st.lock();
            s.running = false;
            s.summary = match res {
                Ok(r) => format!("Scan complete: {} files, {} added, {} updated, {} removed", r.scanned, r.added, r.updated, r.removed),
                Err(e) => format!("Scan failed: {e}"),
            };
        });
    }

    fn run_pending(&mut self) {
        let actions = std::mem::take(&mut self.pending);
        for a in actions {
            let pick = match a {
                Action::OpenFiles => Pick::OpenFiles,
                Action::OpenFolder => Pick::OpenFolder,
                Action::LoadM3u => Pick::LoadM3u,
                Action::AddLibFolder => Pick::AddLibFolder,
                Action::OrganizeBrowse => Pick::OrganizeBrowse,
                Action::InstallSkin => Pick::InstallSkin,
                Action::SaveM3u => {
                    if cfg!(target_os = "android") {
                        self.toast("Saving playlists isn't available on Android yet");
                    } else if let Some(f) = crate::dialog::FileDialog::new().add_filter("Playlist", &["m3u"]).set_file_name("playlist.m3u").save_file() {
                        let entries = self.core.lock().playlist.clone();
                        match crate::playlist::save_m3u(&f, &entries) {
                            Ok(()) => self.toast("Playlist saved"),
                            Err(e) => self.toast(format!("Save failed: {e}")),
                        }
                    }
                    continue;
                }
                Action::Reveal(p) => {
                    reveal(&p);
                    continue;
                }
            };
            if let Some(paths) = self.pick(pick) {
                self.finish_pick(pick, paths);
            }
        }
    }

    /// Ask for files or a folder. On the desktop this is a native dialog and returns the pick;
    /// on Android it opens the in-app browser and the pick finishes later (see browser_window).
    fn pick(&mut self, pick: Pick) -> Option<Vec<PathBuf>> {
        if cfg!(target_os = "android") {
            self.browser = Some((file_browser::FileBrowser::new(pick.title(), pick.mode(), &pick.exts()), pick));
            return None;
        }
        let exts = pick.exts();
        let d = crate::dialog::FileDialog::new();
        match pick {
            Pick::OpenFiles => d.add_filter("Media", &exts).pick_files(),
            Pick::LoadM3u => d.add_filter("Playlist", &exts).pick_file().map(|f| vec![f]),
            Pick::InstallSkin => d.add_filter("Winamp classic skin", &exts).pick_file().map(|f| vec![f]),
            Pick::OpenFolder | Pick::AddLibFolder | Pick::OrganizeBrowse => d.pick_folder().map(|f| vec![f]),
        }
    }

    fn finish_pick(&mut self, pick: Pick, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        match pick {
            Pick::OpenFiles => {
                let mut c = self.core.lock();
                let start = c.playlist.len();
                let n = c.add_paths(&paths);
                if n > 0 && c.state == PlayState::Stopped {
                    c.play_index(start);
                }
                drop(c);
                self.toast(format!("Added {n} item(s)"));
            }
            Pick::OpenFolder => {
                let n = self.core.lock().add_paths(&paths);
                self.toast(format!("Added {n} item(s)"));
            }
            Pick::LoadM3u => {
                let mut c = self.core.lock();
                c.clear();
                c.add_paths(&paths[..1]);
            }
            Pick::AddLibFolder => self.import_to_library(&paths),
            Pick::OrganizeBrowse => self.libv.organize.dest = paths[0].to_string_lossy().to_string(),
            Pick::InstallSkin => match crate::skin::install_file(&paths[0]) {
                Ok(name) => {
                    let r = self.core.lock().execute("skin", &serde_json::json!({ "name": name }));
                    if let Err(e) = r {
                        self.toast(format!("{e:#}"));
                    }
                }
                Err(e) => self.toast(format!("{e:#}")),
            },
        }
    }

    /// Android: draw the in-app file browser and finish its pick.
    fn browser_window(&mut self, ctx: &egui::Context) {
        let Some((b, pick)) = &mut self.browser else { return };
        let pick = *pick;
        match b.show(ctx) {
            file_browser::Outcome::Open => {}
            file_browser::Outcome::Cancel => self.browser = None,
            file_browser::Outcome::Picked(paths) => {
                self.browser = None;
                self.finish_pick(pick, paths);
            }
        }
    }

    // ---- player panel ----------------------------------------------------------------------

    fn player_panel(&mut self, ui: &mut Ui, core: &mut Core, dt: f32) {
        egui::Frame::new().fill(PANEL).corner_radius(3).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
            title_strip(ui, "R U S T Y A M P", "");
            let info = core.engine.info();
            let pos = core.engine.position();
            let dur = info.duration.unwrap_or(0.0);
            ui.horizontal(|ui| {
                // LCD: state, time, mini visualizer
                let (lr, _) = ui.allocate_exact_size(vec2(168.0, 78.0), Sense::hover());
                let p = ui.painter().clone();
                lcd(&p, lr);
                let ic = lr.left_top() + vec2(12.0, 14.0);
                match core.state {
                    PlayState::Playing => {
                        p.add(egui::Shape::convex_polygon(vec![ic + vec2(-4.0, -6.0), ic + vec2(-4.0, 6.0), ic + vec2(6.0, 0.0)], LCD_ON, Stroke::NONE));
                    }
                    PlayState::Paused => {
                        p.rect_filled(Rect::from_center_size(ic - vec2(3.0, 0.0), vec2(3.0, 11.0)), 0.0, ACCENT);
                        p.rect_filled(Rect::from_center_size(ic + vec2(3.0, 0.0), vec2(3.0, 11.0)), 0.0, ACCENT);
                    }
                    PlayState::Stopped => {
                        p.rect_filled(Rect::from_center_size(ic, vec2(9.0, 9.0)), 0.0, Color32::from_rgb(0xd0, 0x40, 0x30));
                    }
                }
                let shown = if self.remaining && dur > 0.0 { (dur - pos).max(0.0) } else { pos };
                let s = shown as u64;
                let time = if core.state == PlayState::Stopped {
                    "  :  ".to_string()
                } else if s >= 6000 {
                    format!("{:3}:{:02}", s / 60, s % 60)
                } else {
                    format!("{:02}:{:02}", s / 60, s % 60)
                };
                let blink_off = core.state == PlayState::Paused && (self.analyzer.a.time * 2.0) as i64 % 2 == 0;
                let time_rect = Rect::from_min_size(lr.left_top() + vec2(30.0, 5.0), vec2(130.0, 30.0));
                if self.remaining && core.state != PlayState::Stopped {
                    p.rect_filled(Rect::from_min_size(time_rect.left_top() + vec2(-6.0, 13.0), vec2(5.0, 2.5)), 0.0, LCD_ON);
                }
                if core.state == PlayState::Stopped {
                    seven_seg(&p, time_rect.left_top(), "88:88", 15.0, 26.0, LCD_DIM, LCD_DIM);
                } else {
                    seven_seg(&p, time_rect.left_top(), &time, 15.0, 26.0, if blink_off { LCD_DIM } else { LCD_ON }, LCD_DIM);
                }
                let tr = ui.interact(time_rect, ui.id().with("time"), Sense::click());
                a11y::button(&tr, &if core.state == PlayState::Stopped {
                    "Time, stopped".to_string()
                } else {
                    format!("{} {} of {}; press to show {}", if self.remaining { "Remaining" } else { "Elapsed" }, fmt_time(shown), fmt_time(dur), if self.remaining { "elapsed" } else { "remaining" })
                });
                if tr.clicked() {
                    self.remaining = !self.remaining;
                }
                let vr = Rect::from_min_size(lr.left_top() + vec2(6.0, 40.0), vec2(lr.width() - 12.0, 33.0));
                self.draw_mini_vis(&p, vr, core.viz.mini_mode(), dt);
                let mv = ui.interact(vr, ui.id().with("minivis"), Sense::click());
                a11y::button(&mv, match core.viz.mini_mode() { 0 => "Spectrum display; press to change", 1 => "Oscilloscope display; press to change", _ => "Display off; press to change" });
                if mv.on_hover_text("Click to change display").clicked() {
                    core.viz.mini_mode = (core.viz.mini_mode + 1) % 3;
                }

                ui.vertical(|ui| {
                    // Marquee
                    let (mr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
                    let p = ui.painter().clone();
                    lcd(&p, mr);
                    let title = match core.current.and_then(|c| core.playlist.get(c)) {
                        Some(e) => format!(
                            "{}. {}{}",
                            core.current.unwrap_or(0) + 1,
                            e.display(),
                            if dur > 0.0 { format!(" ({})", fmt_time(dur)) } else { String::new() }
                        ),
                        None => empty_hint(false).to_string(),
                    };
                    let err = core.engine.error();
                    let text = match &err {
                        Some(e) => format!("ERROR: {e}"),
                        None => title,
                    };
                    let font = FontId::monospace(12.0);
                    let galley = p.layout_no_wrap(format!("{text}   ***   "), font, if err.is_some() { Color32::from_rgb(0xff, 0x70, 0x50) } else { LCD_TEXT });
                    let clip = p.with_clip_rect(mr.shrink(3.0));
                    let gw = galley.size().x;
                    let y = mr.center().y - galley.size().y / 2.0;
                    if gw - 20.0 > mr.width() {
                        self.marquee = (self.marquee + dt * 32.0) % gw;
                        clip.galley(pos2(mr.left() + 4.0 - self.marquee, y), galley.clone(), LCD_TEXT);
                        clip.galley(pos2(mr.left() + 4.0 - self.marquee + gw, y), galley, LCD_TEXT);
                    } else {
                        self.marquee = 0.0;
                        clip.galley(pos2(mr.left() + 4.0, y), galley, LCD_TEXT);
                    }

                    // Format info
                    ui.horizontal(|ui| {
                        let small = |ui: &mut Ui, text: String, w: f32| {
                            let (r, _) = ui.allocate_exact_size(vec2(w, 16.0), Sense::hover());
                            lcd(ui.painter(), r);
                            ui.painter().text(r.center(), Align2::CENTER_CENTER, text, FontId::monospace(10.0), LCD_TEXT);
                        };
                        let active = core.state != PlayState::Stopped;
                        small(ui, if active && info.bitrate_kbps > 0 { format!("{}", info.bitrate_kbps) } else { String::new() }, 34.0);
                        ui.label(egui::RichText::new("kbps").size(9.0).color(TEXT_DIM));
                        small(ui, if active && info.sample_rate > 0 { format!("{}", info.sample_rate / 1000) } else { String::new() }, 24.0);
                        ui.label(egui::RichText::new("kHz").size(9.0).color(TEXT_DIM));
                        let ch = info.channels;
                        let mono = active && ch == 1;
                        let stereo = active && ch >= 2;
                        ui.label(egui::RichText::new("mono").size(10.0).color(if mono { LCD_ON } else { LCD_DIM }));
                        ui.label(egui::RichText::new("stereo").size(10.0).color(if stereo { LCD_ON } else { LCD_DIM }));
                        if active && info.is_video {
                            ui.label(egui::RichText::new("VIDEO").size(10.0).color(ACCENT));
                        }
                        if active && !info.codec.is_empty() {
                            ui.label(egui::RichText::new(info.codec.to_uppercase()).size(9.0).color(TEXT_DIM));
                        }
                    });
                    // Volume / balance
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("VOL").size(9.0).color(TEXT_DIM));
                        let mut vol = core.engine.volume();
                        if h_slider(ui, &mut vol, 0.0, 1.0, vec2(118.0, 13.0), SliderKind::Volume, true)
                            .on_hover_text(format!("Volume {:.0}%", vol * 100.0))
                            .changed()
                        {
                            core.engine.set_volume(vol);
                        }
                        ui.label(egui::RichText::new("BAL").size(9.0).color(TEXT_DIM));
                        let mut bal = core.engine.balance();
                        let r = h_slider(ui, &mut bal, -1.0, 1.0, vec2(64.0, 13.0), SliderKind::Balance, true);
                        let label = if bal.abs() < 0.01 { "Centre".to_string() } else if bal < 0.0 { format!("{:.0}% left", -bal * 100.0) } else { format!("{:.0}% right", bal * 100.0) };
                        if r.on_hover_text(label).changed() {
                            core.engine.set_balance(bal);
                        }
                    });
                });
            });

            // Seek bar
            ui.add_space(2.0);
            let can_seek = core.state != PlayState::Stopped && dur > 0.0;
            let mut frac = self.seek_drag.unwrap_or(if dur > 0.0 { (pos / dur) as f32 } else { 0.0 });
            let r = h_slider(ui, &mut frac, 0.0, 1.0, vec2(ui.available_width(), 12.0), SliderKind::Seek, can_seek);
            if can_seek {
                if r.dragged() || r.is_pointer_button_down_on() {
                    self.seek_drag = Some(frac);
                }
                let keyed = r.changed() && !r.dragged() && !r.is_pointer_button_down_on() && !r.drag_stopped();
                if r.drag_stopped() || r.clicked() || keyed {
                    core.seek(frac as f64 * dur);
                    self.seek_drag = None;
                }
                a11y::slider(&r, "Position", frac as f64 * dur, &format!("{} of {}", fmt_time(frac as f64 * dur), fmt_time(dur)));
                r.on_hover_text(format!("Seek to {}", fmt_time(frac as f64 * dur)));
            } else {
                self.seek_drag = None;
            }

            // Transport
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                let sz = vec2(30.0, 22.0);
                if icon_button(ui, Icon::Prev, sz).on_hover_text("Previous (Z)").clicked() { core.previous(); }
                if icon_button(ui, Icon::Play, sz).on_hover_text("Play (X)").clicked() { core.play(); }
                if icon_button(ui, Icon::Pause, sz).on_hover_text("Pause (C)").clicked() { core.pause(); }
                if icon_button(ui, Icon::Stop, sz).on_hover_text("Stop (V)").clicked() { core.stop(); }
                if icon_button(ui, Icon::Next, sz).on_hover_text("Next (B)").clicked() { core.next(); }
                ui.add_space(6.0);
                if icon_button(ui, Icon::Eject, vec2(26.0, 22.0)).on_hover_text("Open files (⌘O)").clicked() {
                    self.pending.push(Action::OpenFiles);
                }
                ui.add_space(10.0);
                ui.spacing_mut().item_spacing.x = 3.0;
                if led_button(ui, "SHUF", core.shuffle, 48.0).clicked() {
                    core.shuffle = !core.shuffle;
                }
                let rep_label = match core.repeat { Repeat::One => "REP1", _ => "REP" };
                if led_button(ui, rep_label, core.repeat != Repeat::Off, 48.0).on_hover_text("Repeat: off → all → one").clicked() {
                    core.repeat = match core.repeat { Repeat::Off => Repeat::All, Repeat::All => Repeat::One, Repeat::One => Repeat::Off };
                }
                ui.add_space(6.0);
                if led_button(ui, "EQ", self.show_eq, 38.0).clicked() { self.show_eq = !self.show_eq; }
                if led_button(ui, "PL", self.show_pl, 38.0).clicked() { self.show_pl = !self.show_pl; }
                if text_button(ui, "SKIN", 44.0).on_hover_text("Classic skins").clicked() { self.show_skins = true; }
            });
        });
    }

    fn draw_mini_vis(&mut self, p: &egui::Painter, r: Rect, mode: u8, dt: f32) {
        let a = &self.analyzer.a;
        match mode {
            0 => {
                let n = self.mini_bars.len();
                let bw = r.width() / n as f32;
                let rows = (r.height() / 2.0).floor() as usize;
                for i in 0..n {
                    let b0 = i * SPECTRUM_BANDS * 15 / 16 / n;
                    let b1 = ((i + 1) * SPECTRUM_BANDS * 15 / 16 / n).max(b0 + 1);
                    let m = a.spectrum[b0..b1].iter().cloned().fold(0.0f32, f32::max);
                    self.mini_bars[i] = if m > self.mini_bars[i] { m } else { (self.mini_bars[i] - dt * 1.8).max(m) };
                    if self.mini_bars[i] >= self.mini_peaks[i] {
                        self.mini_peaks[i] = self.mini_bars[i];
                        self.mini_peak_v[i] = 0.0;
                    } else {
                        self.mini_peak_v[i] += dt * 1.5;
                        self.mini_peaks[i] = (self.mini_peaks[i] - self.mini_peak_v[i] * dt).max(0.0);
                    }
                    let x0 = r.left() + i as f32 * bw;
                    let h = (self.mini_bars[i] * rows as f32) as usize;
                    for row in 0..h {
                        let y = r.bottom() - (row + 1) as f32 * 2.0;
                        p.rect_filled(Rect::from_min_size(pos2(x0, y), vec2(bw - 1.5, 1.5)), 0.0, rgb(classic_bar_color(row as f32 / rows as f32)));
                    }
                    let py = r.bottom() - (self.mini_peaks[i] * rows as f32).round() * 2.0 - 2.0;
                    if self.mini_peaks[i] > 0.02 {
                        p.rect_filled(Rect::from_min_size(pos2(x0, py), vec2(bw - 1.5, 1.2)), 0.0, Color32::from_gray(200));
                    }
                }
            }
            1 => {
                let w = r.width() as usize;
                let mid = r.center().y;
                let mut prev: Option<egui::Pos2> = None;
                for x in 0..w {
                    let idx = x * WAVE_LEN / w.max(1);
                    let s = (a.wave_l[idx] + a.wave_r[idx]) * 0.5;
                    let pt = pos2(r.left() + x as f32, (mid - s * r.height() * 0.9).clamp(r.top(), r.bottom()));
                    let c = rgb(classic_bar_color((s.abs() * 2.0).min(1.0)));
                    if let Some(q) = prev {
                        p.line_segment([q, pt], Stroke::new(1.2f32, c));
                    }
                    prev = Some(pt);
                }
            }
            _ => {}
        }
    }

    // ---- equalizer -------------------------------------------------------------------------

    fn eq_panel(&mut self, ui: &mut Ui, core: &mut Core) {
        ui.add_space(4.0);
        egui::Frame::new().fill(PANEL).corner_radius(3).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
            title_strip(ui, "E Q U A L I Z E R", "");
            let mut eq = core.engine.eq();
            let mut changed = false;
            ui.horizontal(|ui| {
                if led_button(ui, "ON", eq.enabled, 44.0).clicked() {
                    eq.enabled = !eq.enabled;
                    changed = true;
                }
                if text_button(ui, "RESET", 52.0).clicked() {
                    eq.gains = [0.0; 10];
                    eq.preamp = 0.0;
                    changed = true;
                }
                egui::ComboBox::from_id_salt("eq_presets").selected_text("Presets").width(96.0).show_ui(ui, |ui| {
                    for (name, g) in eq_presets() {
                        if ui.button(*name).clicked() {
                            eq.gains = *g;
                            eq.enabled = true;
                            changed = true;
                        }
                    }
                });
                // Response curve
                let (cr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
                let p = ui.painter();
                lcd(p, cr);
                p.line_segment([pos2(cr.left(), cr.center().y), pos2(cr.right(), cr.center().y)], Stroke::new(1.0f32, LCD_DIM));
                let pts: Vec<egui::Pos2> = (0..10)
                    .map(|i| pos2(cr.left() + 6.0 + i as f32 * (cr.width() - 12.0) / 9.0, cr.center().y - eq.gains[i] / 12.0 * (cr.height() / 2.0 - 2.0)))
                    .collect();
                for w in pts.windows(2) {
                    p.line_segment([w[0], w[1]], Stroke::new(1.5f32, if eq.enabled { LCD_ON } else { LCD_DIM }));
                }
            });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let h = 78.0;
                ui.vertical(|ui| {
                    let r = v_slider(ui, &mut eq.preamp, -12.0, 12.0, vec2(26.0, h));
                    a11y::slider(&r, "Preamp", eq.preamp as f64, &format!("{:+.1} dB", eq.preamp));
                    if r.on_hover_text(format!("Preamp {:+.1} dB", eq.preamp)).changed() {
                        changed = true;
                    }
                    ui.label(egui::RichText::new("PRE").size(9.0).color(TEXT_DIM));
                });
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("+12").size(8.0).color(TEXT_DIM));
                    ui.add_space(h / 2.0 - 22.0);
                    ui.label(egui::RichText::new("0").size(8.0).color(TEXT_DIM));
                    ui.add_space(h / 2.0 - 22.0);
                    ui.label(egui::RichText::new("-12").size(8.0).color(TEXT_DIM));
                });
                for i in 0..10 {
                    ui.vertical(|ui| {
                        let r = v_slider(ui, &mut eq.gains[i], -12.0, 12.0, vec2(26.0, h));
                        a11y::slider(&r, &format!("{} Hz", EQ_LABELS[i]), eq.gains[i] as f64, &format!("{:+.1} dB", eq.gains[i]));
                        if r
                            .on_hover_text(format!("{} Hz: {:+.1} dB (double-click to reset)", EQ_LABELS[i], eq.gains[i]))
                            .changed()
                        {
                            changed = true;
                        }
                        ui.label(egui::RichText::new(EQ_LABELS[i]).size(9.0).color(TEXT_DIM));
                    });
                }
            });
            if changed {
                core.engine.set_eq(eq);
            }
        });
    }

    // ---- playlist --------------------------------------------------------------------------

    fn playlist_panel(&mut self, ui: &mut Ui, core: &mut Core) {
        ui.add_space(4.0);
        egui::Frame::new().fill(PANEL).corner_radius(3).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
            let total: f64 = core.playlist.iter().filter_map(|e| e.duration).sum();
            title_strip(ui, "P L A Y L I S T", &format!("{} items · {}", core.playlist.len(), fmt_time(total)));
            if core.current != self.last_current {
                self.last_current = core.current;
                self.pl_scroll_to = core.current;
                self.track_shown_at = Instant::now();
            }
            let list_h = if self.left_scroll { 260.0 } else { (ui.available_height() - 26.0).max(60.0) };
            let (lr, _) = ui.allocate_exact_size(vec2(ui.available_width(), list_h), Sense::hover());
            lcd(ui.painter(), lr);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(lr.shrink(2.0)));
            let mut sa = egui::ScrollArea::vertical().id_salt("playlist").auto_shrink([false, false]);
            if let Some(i) = self.pl_scroll_to.take() {
                sa = sa.vertical_scroll_offset((i as f32 * ROW_H - list_h / 2.0).max(0.0));
            }
            let n = core.playlist.len();
            let list_id = ui.id().with("playlist_keys");
            let cursor = self.pl_anchor.filter(|a| self.pl_sel.contains(a));
            let (nav, scroll, lresp) = list_nav(ui, list_id, lr, n, cursor, ROW_H);
            let describe = |i: usize, core: &Core| {
                let e = &core.playlist[i];
                let mut s = format!("Track {} of {}, {}", i + 1, core.playlist.len(), e.display());
                if let Some(d) = e.duration {
                    s += &format!(", {}", fmt_time(d));
                }
                if e.is_video {
                    s += ", video";
                }
                if Some(i) == core.current {
                    s += match core.state { PlayState::Playing => ", playing", PlayState::Paused => ", paused", PlayState::Stopped => ", current" };
                }
                s
            };
            let current = nav.moved_to.or(cursor).filter(|&i| i < n).map(|i| describe(i, core));
            a11y::list(&lresp, &format!("Playlist, {n} items"), current.as_deref());
            if let Some(i) = nav.moved_to {
                self.pl_sel = [i].into_iter().collect();
                self.pl_anchor = Some(i);
            }
            if let Some(o) = scroll {
                sa = sa.vertical_scroll_offset(o);
            }
            let mut row_clicked = false;
            let menu_row = self.pl_anchor.filter(|_| nav.menu);
            let mut play: Option<usize> = None;
            let mut remove: Vec<usize> = Vec::new();
            let mut reveal_path: Option<PathBuf> = None;
            let mut edit_path: Option<PathBuf> = None;
            let out = sa.show_rows(&mut child, ROW_H, n, |ui, range| {
                for i in range {
                    let e = &core.playlist[i];
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::CLICK);
                    row_clicked |= resp.clicked() || resp.secondary_clicked();
                    if menu_row == Some(i) {
                        open_row_menu(&resp);
                    }
                    let selected = self.pl_sel.contains(&i);
                    a11y::row(&resp, &describe(i, core), selected);
                    let p = ui.painter();
                    if selected {
                        p.rect_filled(r, 0.0, SELECT);
                    } else if resp.hovered() {
                        p.rect_filled(r, 0.0, Color32::from_rgb(0x10, 0x18, 0x14));
                    }
                    let is_cur = Some(i) == core.current;
                    let col = if is_cur { Color32::WHITE } else { LCD_TEXT };
                    let dur = e.duration.map(fmt_time).unwrap_or_default();
                    let font = FontId::monospace(11.5);
                    let dr = p.text(pos2(r.right() - 6.0, r.center().y), Align2::RIGHT_CENTER, &dur, font.clone(), col);
                    let label = format!("{}. {}{}", i + 1, if e.is_video { "▶ " } else { "" }, e.display());
                    p.with_clip_rect(Rect::from_x_y_ranges(r.left()..=dr.left() - 8.0, r.y_range()))
                        .text(pos2(r.left() + 4.0, r.center().y), Align2::LEFT_CENTER, label, font, col);
                    if activated(&resp) {
                        play = Some(i);
                    } else if resp.clicked() {
                        let m = ui.input(|i| i.modifiers);
                        if m.shift {
                            let a = self.pl_anchor.unwrap_or(i);
                            self.pl_sel = (a.min(i)..=a.max(i)).collect();
                        } else if m.command {
                            if !self.pl_sel.remove(&i) {
                                self.pl_sel.insert(i);
                            }
                            self.pl_anchor = Some(i);
                        } else {
                            self.pl_sel = [i].into_iter().collect();
                            self.pl_anchor = Some(i);
                        }
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Play").clicked() {
                            play = Some(i);
                            ui.close();
                        }
                        if ui.button("Remove").clicked() {
                            remove = if self.pl_sel.contains(&i) { self.pl_sel.iter().cloned().collect() } else { vec![i] };
                            ui.close();
                        }
                        if ui.button("Edit tags…").clicked() {
                            edit_path = Some(e.path.clone());
                            ui.close();
                        }
                        if ui.button("Show in file browser").clicked() {
                            reveal_path = Some(e.path.clone());
                            ui.close();
                        }
                    });
                }
            });
            list_nav_seen(ui, list_id, &out);
            if row_clicked {
                ui.memory_mut(|m| m.request_focus(list_id));
            }
            if nav.activate {
                play = self.pl_anchor;
            }
            if let Some(i) = play {
                core.play_index(i);
            }
            if !remove.is_empty() {
                core.remove_indices(remove);
                self.pl_sel.clear();
            }
            if let Some(p) = reveal_path {
                self.pending.push(Action::Reveal(p));
            }
            if let Some(p) = edit_path {
                if let Some(lib) = &self.lib {
                    let _ = lib.import_files(&[p.clone()]);
                    if let Some(t) = lib.track_by_path(&p) {
                        self.libv.open_tag_editor(&t);
                    }
                }
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                if text_button(ui, "+FILE", 46.0).clicked() { self.pending.push(Action::OpenFiles); }
                if text_button(ui, "+DIR", 40.0).clicked() { self.pending.push(Action::OpenFolder); }
                if text_button(ui, "REM", 36.0).on_hover_text("Remove selected (Delete)").clicked() {
                    let sel: Vec<usize> = self.pl_sel.iter().cloned().collect();
                    core.remove_indices(sel);
                    self.pl_sel.clear();
                }
                if text_button(ui, "CLR", 36.0).clicked() {
                    core.clear();
                    self.pl_sel.clear();
                }
                if text_button(ui, "MIX", 36.0).on_hover_text("Shuffle the list order").clicked() { core.shuffle_list(); }
                let sort = text_button(ui, "SORT", 42.0);
                egui::Popup::menu(&sort).show(|ui| {
                    for (label, key) in [("By artist / album", "artist"), ("By title", "title"), ("By file path", "path"), ("Reverse", "reverse")] {
                        if ui.button(label).clicked() {
                            core.sort_list(key);
                        }
                    }
                });
                if text_button(ui, "LOAD", 42.0).on_hover_text("Load an .m3u playlist").clicked() { self.pending.push(Action::LoadM3u); }
                if text_button(ui, "SAVE", 42.0).on_hover_text("Save as .m3u").clicked() { self.pending.push(Action::SaveM3u); }
            });
        });
    }

    // ---- central area ----------------------------------------------------------------------

    fn central(&mut self, ui: &mut Ui, core: &mut Core, dt: f32) {
        let mut two_rows = false;
        if !self.stage_full {
            // Full tab names if they fit beside the toolbar, else short ones; if even those
            // don't fit (large text, narrow window), the toolbar gets its own row.
            let avail = ui.available_width();
            let short;
            (short, two_rows) = if 480.0 + self.toolbar_w <= avail {
                (false, false)
            } else if 280.0 + self.toolbar_w <= avail {
                (true, false)
            } else {
                (true, true)
            };
            let mut row = |ui: &mut Ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let name = |long: &'static str, brief: &'static str| if short { brief } else { long };
                if tab_button(ui, name("VISUALIZER", "VIZ"), self.tab == Tab::Visualizer).clicked() { self.tab = Tab::Visualizer; }
                // Video and live TV decode with the ffmpeg program (bundled in the Android APK;
                // hide the tabs if it's missing there).
                let ffmpeg_tabs = !cfg!(target_os = "android") || crate::util::ffmpeg().is_some();
                if ffmpeg_tabs && tab_button(ui, name("VIDEO", "VIDEO"), self.tab == Tab::Video).clicked() { self.tab = Tab::Video; }
                if tab_button(ui, name("LIBRARY", "LIB"), self.tab == Tab::Library).clicked() {
                    self.tab = Tab::Library;
                    self.libv.dirty = true;
                }
                if ffmpeg_tabs && tab_button(ui, name("LIVE TV", "TV"), self.tab == Tab::Tv).clicked() {
                    self.tab = Tab::Tv;
                }
                if tab_button(ui, name("NETWORK", "NET"), self.tab == Tab::Network).on_hover_text("Media servers and shares on your network (DLNA/UPnP, SMB, NFS)").clicked() {
                    self.tab = Tab::Network;
                }
                if !two_rows {
                    self.toolbar(ui, core, false);
                }
            };
            // When even the short names don't fit, let the tabs wrap rather than overflow.
            if two_rows {
                ui.horizontal_wrapped(|ui| row(ui));
            } else {
                ui.horizontal(|ui| row(ui));
            }
        }
        if two_rows && !self.stage_full {
            ui.horizontal_wrapped(|ui| self.toolbar(ui, core, true));
        }
        let rect = ui.available_rect_before_wrap();
        match self.tab {
            Tab::Visualizer => self.stage_view(ui, rect, core, dt),
            Tab::Video => self.video_view(ui, rect, core),
            Tab::Library => self.library_view(ui, core),
            Tab::Tv => self.tv_view(ui, core),
            Tab::Network => self.net_view(ui, core),
        }
    }

    /// Buttons on the right of the tab row: menu, remote, fullscreen, CC, visualizer presets.
    fn toolbar(&mut self, ui: &mut Ui, core: &mut Core, wrap: bool) {
            let used = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(wrap), |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                // Narrow windows (phones): no room for the preset list next to the tabs.
                let narrow = ui.available_width() < 430.0;
                let more = text_button(ui, "☰", 28.0).on_hover_text("Skins, updates");
                egui::Popup::menu(&more).show(|ui| {
                    if ui.button("Skins…").clicked() {
                        self.show_skins = true;
                    }
                    if ui.button("Web remote…").clicked() {
                        self.show_remote = true;
                    }
                    if ui.button("Play the intro").clicked() {
                        self.core.lock().play_intro();
                        ui.close();
                    }
                    if !cfg!(feature = "store") {
                        if ui.button("Check for updates…").clicked() {
                            self.show_update = true;
                            self.start_update_check();
                        }
                        let mut auto = crate::update::auto_check_enabled();
                        if ui.checkbox(&mut auto, "Check for updates automatically").changed() {
                            crate::update::set_auto_check(auto);
                        }
                    }
                    ui.separator();
                    self.text_size_menu(ui, core);
                    self.motion_menu(ui, core);
                    ui.separator();
                    // Store builds leave it out: app stores require their own payment system.
                    if !cfg!(feature = "store") && ui.button("♥ Support RustyAmp…").on_hover_text(crate::util::SPONSOR_URL).clicked() {
                        if let Err(e) = crate::util::open_url(crate::util::SPONSOR_URL) {
                            self.toast(format!("{e:#}"));
                        }
                        ui.close();
                    }
                    ui.label(egui::RichText::new(format!("RustyAmp {}", env!("CARGO_PKG_VERSION"))).color(TEXT_DIM));
                });
                if led_button(ui, "REMOTE", crate::remote::is_running(), 70.0)
                    .on_hover_text("Control RustyAmp and stream to phones, tablets and TVs on your network")
                    .clicked()
                {
                    self.show_remote = !self.show_remote;
                }
                if matches!(self.tab, Tab::Visualizer | Tab::Video) {
                    if text_button(ui, "FULL", 44.0).on_hover_text("Fullscreen (F)").clicked() {
                        self.set_stage_full(ui.ctx(), true);
                    }
                }
                if self.tab == Tab::Video {
                    self.caption_controls(ui, core);
                }
                if self.tab == Tab::Visualizer {
                    if led_button(ui, "AUTO", core.viz.auto_cycle, 50.0).on_hover_text("Cycle presets automatically").clicked() {
                        core.viz.auto_cycle = !core.viz.auto_cycle;
                    }
                    if text_button(ui, ">", 22.0).on_hover_text("Next preset (N)").clicked() {
                        core.set_preset(core.viz.stage_preset + 1);
                    }
                    if !narrow {
                        egui::ComboBox::from_id_salt("preset_combo")
                            .selected_text(PRESETS[core.viz.stage_preset % PRESETS.len()])
                            .width(150.0)
                            .show_ui(ui, |ui| {
                                for (i, name) in PRESETS.iter().enumerate() {
                                    if ui.button(*name).clicked() {
                                        core.set_preset(i);
                                    }
                                }
                            });
                    }
                    if text_button(ui, "<", 22.0).on_hover_text("Previous preset (P)").clicked() {
                        core.set_preset(core.viz.stage_preset + PRESETS.len() - 1);
                    }
                }
                ui.min_rect().width()
            });
            self.toolbar_w = used.inner;
    }

    fn stage_view(&mut self, ui: &mut Ui, rect: Rect, core: &mut Core, dt: f32) {
        if core.viz.visuals_off {
            // A still screen: no motion at all.
            let resp = ui.allocate_rect(rect, Sense::click());
            a11y::image(&resp, "Visualizer, off");
            let p = ui.painter_at(rect);
            p.rect_filled(rect, 0.0, Color32::from_rgb(0x10, 0x12, 0x16));
            if let Some(e) = core.current.and_then(|c| core.playlist.get(c)) {
                p.text(rect.center() - vec2(0.0, 12.0), Align2::CENTER_CENTER, e.display(), FontId::proportional(24.0), Color32::from_gray(220));
            }
            p.text(rect.center() + vec2(0.0, 24.0), Align2::CENTER_CENTER, "Visuals are off (☰ menu)", FontId::proportional(14.0), Color32::from_gray(150));
            if resp.double_clicked() {
                let full = !self.stage_full;
                self.set_stage_full(ui.ctx(), full);
            }
            return;
        }
        // Match the render buffer's aspect to the panel so nothing gets cropped.
        let aspect = (rect.width() / rect.height().max(1.0)).clamp(0.5, 3.5);
        let want_h = ((480.0 / aspect) as usize).clamp(140, 960) / 2 * 2;
        if (want_h as i64 - self.stage.h as i64).abs() > 6 {
            self.stage = Stage::new(480, want_h);
        }
        let size = [self.stage.w, self.stage.h];
        let img = if core.viz.calm() {
            // Reduce motion: slower, no beat pulses, and frames smoothed so nothing flashes.
            let a = crate::viz::calm::soften(&self.analyzer.a);
            let mut rgba = self.stage.render(core.viz.stage_preset, &a, dt * 0.35).to_vec();
            self.flash.process(&mut rgba, dt);
            ColorImage::from_rgba_unmultiplied(size, &rgba)
        } else {
            self.flash.reset();
            ColorImage::from_rgba_unmultiplied(size, self.stage.render(core.viz.stage_preset, &self.analyzer.a, dt))
        };
        match &mut self.stage_tex {
            Some(t) => t.set(img, TextureOptions::LINEAR),
            None => self.stage_tex = Some(ui.ctx().load_texture("stage", img, TextureOptions::LINEAR)),
        }
        let resp = ui.allocate_rect(rect, Sense::click());
        a11y::image(&resp, &format!("Visualizer: {}; press for the next preset", PRESETS[core.viz.stage_preset % PRESETS.len()]));
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, Color32::BLACK);
        if let Some(t) = &self.stage_tex {
            // "Cover" fit: fill the area, cropping the texture as needed.
            let tex_aspect = self.stage.w as f32 / self.stage.h as f32;
            let aspect = rect.width() / rect.height().max(1.0);
            let uv = if aspect > tex_aspect {
                let h = tex_aspect / aspect;
                Rect::from_min_max(pos2(0.0, 0.5 - h / 2.0), pos2(1.0, 0.5 + h / 2.0))
            } else {
                let w = aspect / tex_aspect;
                Rect::from_min_max(pos2(0.5 - w / 2.0, 0.0), pos2(0.5 + w / 2.0, 1.0))
            };
            p.image(t.id(), rect, uv, Color32::WHITE);
        }
        let fade = |since: Instant, secs: f32| -> f32 {
            let e = since.elapsed().as_secs_f32();
            if e > secs { 0.0 } else { (1.0 - (e - secs + 1.0).max(0.0)).min(1.0) }
        };
        let a = fade(self.preset_shown_at, 3.0);
        if a > 0.0 {
            p.text(rect.left_top() + vec2(16.0, 14.0), Align2::LEFT_TOP, PRESETS[core.viz.stage_preset % PRESETS.len()], FontId::proportional(20.0), Color32::WHITE.gamma_multiply(a));
        }
        let a = fade(self.track_shown_at, 5.0);
        if a > 0.0 {
            if let Some(e) = core.current.and_then(|c| core.playlist.get(c)) {
                p.text(rect.left_bottom() + vec2(16.0, -16.0), Align2::LEFT_BOTTOM, e.display(), FontId::proportional(22.0), Color32::WHITE.gamma_multiply(a));
            }
        }
        if resp.double_clicked() {
            let full = !self.stage_full;
            self.set_stage_full(ui.ctx(), full);
        } else if resp.clicked() {
            core.set_preset(core.viz.stage_preset + 1);
        }
        resp.context_menu(|ui| {
            for (i, name) in PRESETS.iter().enumerate() {
                if ui.button(*name).clicked() {
                    core.set_preset(i);
                    ui.close();
                }
            }
            ui.separator();
            if ui.button(if core.viz.auto_cycle { "Stop auto-cycle" } else { "Auto-cycle presets" }).clicked() {
                core.viz.auto_cycle = !core.viz.auto_cycle;
                ui.close();
            }
        });
    }

    fn video_view(&mut self, ui: &mut Ui, rect: Rect, core: &mut Core) {
        let resp = ui.allocate_rect(rect, Sense::click());
        a11y::image(&resp, &match (&core.video, core.current.and_then(|c| core.playlist.get(c))) {
            (Some(_), Some(e)) => format!("Video: {}", e.display()),
            (Some(_), None) => "Video".to_string(),
            (None, _) => "Video, nothing playing".to_string(),
        });
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, Color32::BLACK);
        let Some(v) = &core.video else {
            if let Some(err) = core.engine.error() {
                // e.g. a live channel that couldn't be tuned: say why, wrapped to fit
                let mut job = egui::text::LayoutJob::simple(format!("Couldn't play this: {err}"), FontId::proportional(16.0), Color32::from_rgb(0xff, 0x90, 0x70), rect.width() * 0.8);
                job.halign = egui::Align::Center;
                let g = p.layout_job(job);
                p.galley(pos2(rect.center().x, rect.center().y - g.rect.height() / 2.0), g, Color32::WHITE);
                return;
            }
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                if crate::util::ffmpeg().is_some() {
                    "No video playing — drop a video file here or pick one from the library"
                } else {
                    "Video playback needs ffmpeg installed (e.g. `brew install ffmpeg`)"
                },
                FontId::proportional(16.0),
                TEXT_DIM,
            );
            return;
        };
        let seq = v.frame_seq.load(std::sync::atomic::Ordering::Acquire);
        if seq != self.video_seq || self.video_tex.is_none() {
            if let Some(frame) = v.latest() {
                self.video_seq = seq;
                let img = ColorImage::from_rgba_unmultiplied([v.width, v.height], &frame);
                match &mut self.video_tex {
                    Some(t) => t.set(img, TextureOptions::LINEAR),
                    None => self.video_tex = Some(ui.ctx().load_texture("video", img, TextureOptions::LINEAR)),
                }
            }
        }
        let va = v.width as f32 / v.height as f32;
        let ra = rect.width() / rect.height().max(1.0);
        let size = if ra > va { vec2(rect.height() * va, rect.height()) } else { vec2(rect.width(), rect.width() / va) };
        let img = Rect::from_center_size(rect.center(), size);
        if let Some(t) = &self.video_tex {
            p.image(t.id(), img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        if let Some(text) = core.caption_text() {
            draw_caption(&p, img, &text);
        }
        if resp.double_clicked() {
            let full = !self.stage_full;
            self.set_stage_full(ui.ctx(), full);
        } else if resp.clicked() {
            core.pause();
        }
    }
}

impl App {
    /// Desktop: the text size is egui's zoom factor. Apply the saved size once, then follow
    /// changes made with Ctrl/⌘ + / − / 0 (handled by egui) and save them.
    fn sync_text_size(&mut self, ctx: &egui::Context, core: &mut Core) {
        if !self.zoom_init {
            self.zoom_init = true;
            ctx.set_zoom_factor(core.text_scale);
            return;
        }
        let z = ctx.zoom_factor();
        if (z - core.text_scale).abs() > 0.005 {
            let s = z.clamp(crate::core::TEXT_SCALE_MIN, crate::core::TEXT_SCALE_MAX);
            if s != z {
                ctx.set_zoom_factor(s);
            }
            core.text_scale = s;
            core.save_settings();
        }
    }

    fn set_text_size(&mut self, ctx: &egui::Context, core: &mut Core, s: f32) {
        let s = ((s * 20.0).round() / 20.0).clamp(crate::core::TEXT_SCALE_MIN, crate::core::TEXT_SCALE_MAX);
        core.text_scale = s;
        if !cfg!(target_os = "android") {
            ctx.set_zoom_factor(s);
        }
        core.save_settings();
    }

    /// "Text size  −  115%  +  Reset" row in the ☰ menu.
    fn text_size_menu(&mut self, ui: &mut Ui, core: &mut Core) {
        let s = core.text_scale;
        let shortcut = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };
        ui.horizontal(|ui| {
            ui.label("Text size");
            if ui.button(" − ").on_hover_text(format!("Smaller ({shortcut} −)")).clicked() {
                self.set_text_size(ui.ctx(), core, s - 0.1);
            }
            ui.label(egui::RichText::new(format!("{:.0}%", s * 100.0)).monospace());
            if ui.button(" + ").on_hover_text(format!("Larger ({shortcut} +)")).clicked() {
                self.set_text_size(ui.ctx(), core, s + 0.1);
            }
            if (s - 1.0).abs() > 0.001 && ui.button("Reset").on_hover_text(format!("Normal size ({shortcut} 0)")).clicked() {
                self.set_text_size(ui.ctx(), core, 1.0);
            }
        });
    }

    /// Reduce motion / visuals off checkboxes in the ☰ menu.
    fn motion_menu(&mut self, ui: &mut Ui, core: &mut Core) {
        let mut calm = core.viz.calm();
        let hint = if core.viz.reduce_motion.is_none() { "Following your system's reduce-motion setting" } else { "Slower visuals with no flashing or beat pulses; presets don't auto-cycle" };
        if ui.checkbox(&mut calm, "Reduce motion and flashing").on_hover_text(hint).changed() {
            core.viz.reduce_motion = Some(calm);
            core.save_settings();
        }
        if core.viz.reduce_motion.is_some() && ui.small_button("Use system setting").clicked() {
            core.viz.reduce_motion = None;
            core.save_settings();
        }
        if ui.checkbox(&mut core.viz.visuals_off, "Visuals off").on_hover_text("Show a still screen instead of the visualizer").changed() {
            core.save_settings();
        }
    }

    /// CC button (and a track picker when the video has several caption tracks).
    fn caption_controls(&mut self, ui: &mut Ui, core: &mut Core) {
        let tracks: Option<Vec<String>> = core.captions.as_ref().map(|c| c.tracks.iter().map(|t| t.label.clone()).collect());
        let none = tracks.as_ref().is_some_and(|t| t.is_empty());
        let hover = if none { "No captions or subtitles found for this video" } else { "Closed captions and subtitles" };
        if led_button(ui, "CC", core.captions_on, 34.0).on_hover_text(hover).clicked() {
            let on = !core.captions_on;
            core.set_captions(on);
            if on && none {
                self.toast("No captions or subtitles found for this video");
            }
        }
        let Some(tracks) = tracks.filter(|t| t.len() > 1 && core.captions_on && ui.available_width() > 150.0) else { return };
        let current = core.captions.as_ref().and_then(|c| c.selected);
        let mut pick = None;
        egui::ComboBox::from_id_salt("caption_track")
            .selected_text(current.and_then(|i| tracks.get(i)).map(String::as_str).unwrap_or("Captions"))
            .width(120.0)
            .show_ui(ui, |ui| {
                for (i, label) in tracks.iter().enumerate() {
                    if ui.selectable_label(current == Some(i), label).clicked() {
                        pick = Some(i);
                    }
                }
            });
        if let Some(i) = pick {
            core.select_caption_track(i);
        }
    }
}

/// Captions centred near the bottom of the picture, white on a dark box for contrast.
fn draw_caption(p: &egui::Painter, img: Rect, text: &str) {
    let size = (img.height() / 17.0).clamp(14.0, 40.0);
    let mut job = egui::text::LayoutJob::simple(text.to_string(), FontId::proportional(size), Color32::WHITE, img.width() * 0.9);
    job.halign = egui::Align::Center;
    let galley = p.layout_job(job);
    let anchor = pos2(img.center().x, img.bottom() - img.height() * 0.06 - galley.rect.height());
    let bg = galley.rect.translate(anchor.to_vec2()).expand2(vec2(size * 0.45, size * 0.15));
    p.rect_filled(bg, 4.0, Color32::from_black_alpha(200));
    p.galley(anchor, galley, Color32::WHITE);
}

impl eframe::App for App {
    /// Debug builds: RUSTYAMP_TEST_KEYS="Tab,Tab,shift+Tab,ArrowDown,Enter" presses those keys,
    /// one every 300 ms starting 4 s after launch, for testing keyboard navigation.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if !cfg!(debug_assertions) {
            return;
        }
        let keys = self.test_keys.get_or_insert_with(|| {
            let list = std::env::var("RUSTYAMP_TEST_KEYS").unwrap_or_default();
            let at = Instant::now() + Duration::from_secs(4);
            list.split(',').filter(|k| !k.trim().is_empty()).enumerate().map(|(i, k)| (at + Duration::from_millis(300 * i as u64), k.trim().to_string())).collect()
        });
        let Some((at, name)) = keys.first().cloned() else { return };
        if Instant::now() < at {
            return;
        }
        keys.remove(0);
        let (mods, key) = match name.split_once('+') {
            Some((m, k)) => (m.to_ascii_lowercase(), k.to_string()),
            None => (String::new(), name.clone()),
        };
        let Some(key) = Key::from_name(&key) else { return eprintln!("RUSTYAMP_TEST_KEYS: unknown key {name}") };
        let modifiers = egui::Modifiers { shift: mods.contains("shift"), command: mods.contains("cmd") || mods.contains("ctrl"), ctrl: mods.contains("ctrl"), mac_cmd: cfg!(target_os = "macos") && mods.contains("cmd"), alt: mods.contains("alt") };
        for pressed in [true, false] {
            raw.events.push(egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
        }
        raw.modifiers = modifiers;
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;

        let core_arc = self.core.clone();
        let mut core = core_arc.lock();

        let playing = core.state == PlayState::Playing;
        core.engine.shared.viz.lock().snapshot(FFT_N, &mut self.wl, &mut self.wr);
        let rate = core.engine.shared.sample_rate() as f32;
        self.analyzer.update(&self.wl, &self.wr, rate, dt, playing);

        if let Some(t) = core.ui_tab_request.take() {
            self.tab = t;
        }
        if let Some((server, folder)) = core.ui_net_request.take() {
            self.net.request_open(server, folder);
        }
        if core.library_changed {
            core.library_changed = false;
            self.libv.dirty = true;
        }
        if let Some(s) = &self.scan {
            let s = s.lock();
            if !s.running && !s.summary.is_empty() {
                let msg = s.summary.clone();
                drop(s);
                self.scan = None;
                self.libv.dirty = true;
                self.toast(msg);
            }
        }
        if core.viz.auto_cycle && !core.viz.calm() && playing && self.last_cycle.elapsed().as_secs_f32() > core.viz.cycle_secs {
            let next = core.viz.stage_preset + 1;
            core.set_preset(next);
        }
        if core.viz.preset_gen != self.last_preset_gen {
            self.last_preset_gen = core.viz.preset_gen;
            self.preset_shown_at = now;
            self.last_cycle = now;
        }

        #[cfg(target_os = "android")]
        {
            // Keep a foreground service running while a track is loaded, so playback survives the
            // screen turning off; restart it when the track changes to update its notification.
            let want = (core.state != PlayState::Stopped)
                .then(|| core.current.and_then(|c| core.playlist.get(c)).map(|e| e.display()).unwrap_or_default());
            if want != self.fgs_title {
                crate::android::playback_service(want.is_some(), want.as_deref().unwrap_or(""));
                self.fgs_title = want;
            }
        }
        self.handle_input(ctx, &mut core);
        self.sync_skin(ctx, &mut core);
        if cfg!(target_os = "android") {
            self.fit_small_screen(ctx, core.text_scale);
        } else {
            self.sync_text_size(ctx, &mut core);
        }

        if !self.stage_full && self.classic.is_some() {
            let s = self.classic_scale(ctx.screen_rect().height() - 12.0, ctx.screen_rect().width());
            egui::SidePanel::left("left_classic")
                .exact_width(275.0 * s + 12.0)
                .resizable(false)
                .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::same(6)))
                .show(ctx, |ui| self.classic_panel(ui, &mut core, dt));
        } else if !self.stage_full {
            egui::SidePanel::left("left")
                .exact_width(LEFT_W)
                .resizable(false)
                .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::same(6)))
                .show(ctx, |ui| {
                    // Large text or a short window: scroll the column instead of cutting it off.
                    let need = 240.0 + if self.show_eq { 250.0 } else { 0.0 } + if self.show_pl { 200.0 } else { 0.0 };
                    let scroll = ui.available_height() < need;
                    self.left_scroll = scroll;
                    let mut body = |ui: &mut Ui| {
                        self.player_panel(ui, &mut core, dt);
                        if self.show_eq {
                            self.eq_panel(ui, &mut core);
                        }
                        if self.show_pl {
                            self.playlist_panel(ui, &mut core);
                        }
                    };
                    if scroll {
                        egui::ScrollArea::vertical().id_salt("left_scroll").auto_shrink([false, false]).show(ui, |ui| body(ui));
                    } else {
                        body(ui);
                    }
                });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::same(if self.stage_full { 0 } else { 6 })))
            .show(ctx, |ui| self.central(ui, &mut core, dt));

        self.dialogs(ctx, &mut core);
        self.remote_window(ctx);
        self.skins_window(ctx, &mut core);
        self.update_window(ctx);
        self.focus_ring(ctx);

        if let Some((msg, at)) = &self.toast {
            if at.elapsed() < Duration::from_secs(4) {
                egui::Area::new(egui::Id::new("toast"))
                    .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -24.0))
                    .show(ctx, |ui| {
                        egui::Frame::new().fill(PANEL).corner_radius(4).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                            ui.label(egui::RichText::new(msg.as_str()).color(Color32::WHITE));
                        });
                    });
            } else {
                self.toast = None;
            }
        }

        self.debug_screenshot(ctx);
        let animate = playing || self.analyzer.a.level > 0.0 || self.tab == Tab::Visualizer;
        drop(core);
        // After the core lock is released: finishing a pick locks it.
        self.browser_window(ctx);
        self.run_pending();
        if animate {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

impl App {
    /// Developer aid: with RUSTYAMP_SCREENSHOT=out.png, save the window's own pixels after 5 s
    /// (or RUSTYAMP_SCREENSHOT_DELAY seconds).
    fn debug_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = std::env::var_os("RUSTYAMP_SCREENSHOT") else { return };
        let delay = std::env::var("RUSTYAMP_SCREENSHOT_DELAY").ok().and_then(|d| d.parse().ok()).unwrap_or(5.0);
        if self.frames == 0 && self.started.elapsed() > Duration::from_secs_f64(delay) {
            self.frames = 1;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        let shot = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = shot {
            let [w, h] = img.size;
            let raw: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, raw) {
                let _ = buf.save(&path);
            }
            eprintln!("rustyamp: screenshot saved to {}", std::path::Path::new(&path).display());
        }
        ctx.request_repaint();
    }

    /// Load the skin the core asks for (on start, or after a change from the menu, MCP or CLI).
    fn sync_skin(&mut self, ctx: &egui::Context, core: &mut Core) {
        if self.skin_gen == core.skin_gen {
            return;
        }
        self.skin_gen = core.skin_gen;
        self.classic = None;
        let Some(name) = core.skin.clone() else { return };
        match crate::skin::find(&name).ok_or_else(|| anyhow::anyhow!("not installed")).and_then(|e| crate::skin::load(&e)) {
            Ok(sk) => self.classic = Some(classic::ClassicSkin::new(ctx, &sk)),
            Err(e) => {
                core.skin = None;
                self.toast(format!("Skin {name}: {e}"));
            }
        }
    }

    fn start_update_check(&mut self) {
        let u = self.upd.clone();
        {
            let mut g = u.lock();
            if g.busy {
                return;
            }
            g.busy = true;
            g.status = "Checking…".into();
        }
        std::thread::spawn(move || {
            let r = crate::update::check();
            let mut g = u.lock();
            g.busy = false;
            match r {
                Ok(Some(a)) => {
                    g.status.clear();
                    g.available = Some(a);
                }
                Ok(None) => g.status = format!("RustyAmp {} is the latest version.", env!("CARGO_PKG_VERSION")),
                Err(e) => g.status = format!("Couldn't check for updates: {e:#}"),
            }
        });
    }

    fn update_window(&mut self, ctx: &egui::Context) {
        if self.upd.lock().quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.upd.lock().available.is_some() && !self.show_update {
            self.show_update = true;
        }
        if !self.show_update {
            return;
        }
        let mut open = true;
        let mut close = false;
        egui::Window::new("Software update").open(&mut open).resizable(false).collapsible(false).default_width(380.0).show(ctx, |ui| {
            let (avail, status, busy) = {
                let g = self.upd.lock();
                (g.available.clone(), g.status.clone(), g.busy)
            };
            match &avail {
                Some(a) => {
                    ui.label(egui::RichText::new(format!("RustyAmp {} is available (you have {}).", a.version, env!("CARGO_PKG_VERSION"))).strong());
                    if !a.notes.trim().is_empty() {
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            ui.label(a.notes.trim());
                        });
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!busy, egui::Button::new("Install update")).clicked() {
                            let a = a.clone();
                            let u = self.upd.clone();
                            {
                                let mut g = u.lock();
                                g.busy = true;
                                g.status = "Downloading…".into();
                            }
                            std::thread::spawn(move || {
                                let r = crate::update::install(&a);
                                let mut g = u.lock();
                                g.busy = false;
                                match r {
                                    Ok(crate::update::Outcome::Quit) => {
                                        g.status = "Installer started.".into();
                                        g.quit = true;
                                    }
                                    Ok(crate::update::Outcome::Restart) => g.status = "Updated. Restart RustyAmp to use the new version.".into(),
                                    Ok(crate::update::Outcome::Message(m)) => g.status = m,
                                    Err(e) => g.status = format!("Update failed: {e:#}"),
                                }
                            });
                        }
                        if ui.add_enabled(!busy, egui::Button::new("Skip this version")).clicked() {
                            crate::update::skip_version(&a.version);
                            self.upd.lock().available = None;
                            close = true;
                        }
                        if ui.button("Later").clicked() {
                            self.upd.lock().available = None;
                            close = true;
                        }
                    });
                }
                None => {
                    if busy {
                        ui.spinner();
                    }
                    if ui.add_enabled(!busy, egui::Button::new("Check now")).clicked() {
                        self.start_update_check();
                    }
                }
            }
            if !status.is_empty() {
                ui.label(egui::RichText::new(status).color(TEXT_DIM));
            }
        });
        if !open || close {
            self.show_update = false;
        }
    }

    fn skins_window(&mut self, ctx: &egui::Context, core: &mut Core) {
        if !self.show_skins {
            return;
        }
        let mut open = true;
        let mut set: Option<String> = None;
        let mut remove: Option<String> = None;
        egui::Window::new("Skins").open(&mut open).resizable(false).default_width(340.0).show(ctx, |ui| {
            ui.label(egui::RichText::new("Classic .wsz skins change the player, equalizer and playlist.").color(TEXT_DIM));
            ui.add_space(4.0);
            if ui.selectable_label(core.skin.is_none(), "RustyAmp (native look)").clicked() {
                set = Some("native".into());
            }
            for e in crate::skin::list() {
                ui.horizontal(|ui| {
                    let cur = core.skin.as_deref() == Some(e.name.as_str());
                    if ui.selectable_label(cur, &e.name).clicked() {
                        set = Some(e.name.clone());
                    }
                    match e.source {
                        crate::skin::Source::Builtin(_) => {
                            ui.label(egui::RichText::new("built-in").size(10.0).color(TEXT_DIM));
                        }
                        crate::skin::Source::File(_) => {
                            if ui.small_button("Remove").clicked() {
                                remove = Some(e.name.clone());
                            }
                        }
                    }
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Install from file…").clicked() {
                    self.pending.push(Action::InstallSkin);
                }
                if ui.button("Open skins folder").clicked() {
                    let d = crate::skin::skins_dir();
                    let _ = std::fs::create_dir_all(&d);
                    self.pending.push(Action::Reveal(d));
                }
            });
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.skin_url).hint_text("https://…/skin.wsz").desired_width(230.0));
                if ui.button("Install URL").clicked() && !self.skin_url.trim().is_empty() {
                    match crate::skin::install_url(self.skin_url.trim()) {
                        Ok(name) => {
                            self.skin_url.clear();
                            set = Some(name);
                        }
                        Err(e) => self.toast(format!("{e:#}")),
                    }
                }
            });
            ui.label(
                egui::RichText::new("Thousands of classic skins are at skins.webamp.org. Download a .wsz and install it here; you can also drop .wsz files on the player.")
                    .size(10.0)
                    .color(TEXT_DIM),
            );
            ui.label(egui::RichText::new("Right-click a skinned window to switch skins quickly.").size(10.0).color(TEXT_DIM));
        });
        if let Some(name) = remove {
            if core.skin.as_deref() == Some(name.as_str()) {
                set = Some("native".into());
            }
            if let Err(e) = crate::skin::remove(&name) {
                self.toast(format!("{e}"));
            }
        }
        if let Some(name) = set {
            if let Err(e) = core.execute("skin", &serde_json::json!({ "name": name })) {
                self.toast(format!("{e:#}"));
            }
        }
        if !open {
            self.show_skins = false;
        }
    }

    fn remote_window(&mut self, ctx: &egui::Context) {
        if !self.show_remote {
            return;
        }
        let mut open = true;
        egui::Window::new("Web remote & streaming").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            let running = crate::remote::is_running();
            ui.label("Control RustyAmp, browse the library, watch live TV, or stream to a phone, tablet or TV browser on the same network.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if led_button(ui, if running { "ON" } else { "OFF" }, running, 60.0).clicked() {
                    if let Err(e) = crate::remote::set_enabled(!running) {
                        self.toast = Some((e.to_string(), Instant::now()));
                    }
                }
                if running && text_button(ui, "NEW KEY", 70.0).on_hover_text("Revoke access for devices using the old link").clicked() {
                    crate::remote::regenerate_key();
                }
            });
            if let Some(err) = crate::remote::status()["error"].as_str() {
                ui.colored_label(Color32::from_rgb(0xff, 0x70, 0x50), err);
            }
            if let Some(url) = crate::remote::url() {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&url).monospace().color(LCD_TEXT));
                    if ui.small_button("Copy").clicked() {
                        ui.ctx().copy_text(url.clone());
                    }
                });
                if let Ok(code) = qrcode::QrCode::new(url.as_bytes()) {
                    let n = code.width();
                    let colors = code.to_colors();
                    let cell = 5.0;
                    let quiet = 4.0;
                    let size = (n as f32 + quiet * 2.0) * cell;
                    let (r, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(r, 4.0, Color32::WHITE);
                    for y in 0..n {
                        for x in 0..n {
                            if colors[y * n + x] == qrcode::Color::Dark {
                                let min = r.min + vec2((x as f32 + quiet) * cell, (y as f32 + quiet) * cell);
                                p.rect_filled(Rect::from_min_size(min, vec2(cell, cell)), 0.0, Color32::BLACK);
                            }
                        }
                    }
                }
                ui.label(egui::RichText::new("Scan with your phone's camera. Keep the key private: anyone with the link can control playback.").size(11.0).color(TEXT_DIM));
            }
        });
        self.show_remote = open;
    }
}

/// Reveal a file in the platform's file browser.
pub fn reveal(p: &std::path::Path) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("-R").arg(p).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(p.parent().unwrap_or(p)).spawn();
}

/// The tab to open on. A phone has no files to drop and the Add buttons are small, so when the
/// playlist is empty there it opens the Library, where the scanned music is (#66).
fn start_tab(android: bool, playlist_empty: bool) -> Tab {
    if android && playlist_empty {
        Tab::Library
    } else {
        Tab::Visualizer
    }
}

/// What the title ticker says with nothing loaded.
pub(crate) fn empty_hint(classic: bool) -> &'static str {
    match (cfg!(target_os = "android"), classic) {
        (true, true) => "RustyAmp - tap LIB for music",
        (true, false) => "RustyAmp — pick music in the LIBRARY tab, or press ⏏",
        (false, true) => "RustyAmp - drop files here",
        (false, false) => "RustyAmp — drop files here, or press ⏏ to open",
    }
}

#[cfg(test)]
mod start_tab_tests {
    use super::*;

    #[test]
    fn phone_with_empty_playlist_opens_the_library() {
        assert!(start_tab(true, true) == Tab::Library);
        assert!(start_tab(true, false) == Tab::Visualizer);
        assert!(start_tab(false, true) == Tab::Visualizer);
    }
}
