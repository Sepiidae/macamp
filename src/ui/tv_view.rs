//! Live TV tab: HDHomeRun discovery and a channel grid.

use super::skin::*;
use super::App;
use crate::core::Core;
use crate::tv::{Channel, Device};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Sense, Ui};
use parking_lot::Mutex;
use std::sync::Arc;

type Found = Result<(Vec<Device>, Vec<Channel>), String>;

#[derive(Default)]
pub struct TvView {
    started: bool,
    devices: Vec<Device>,
    channels: Vec<Channel>,
    filter: String,
    favorites_only: bool,
    manual: String,
    job: Option<Arc<Mutex<Option<Found>>>>,
    status: String,
}

impl TvView {
    fn start(&mut self, extra: Vec<String>, fresh: bool) {
        if self.job.is_some() {
            return;
        }
        let slot = Arc::new(Mutex::new(None));
        self.job = Some(slot.clone());
        self.status = "Searching the network for HDHomeRun tuners…".into();
        std::thread::spawn(move || {
            let mut devs = if fresh || !extra.is_empty() { Vec::new() } else { crate::tv::known_devices() };
            if devs.is_empty() {
                devs = crate::tv::discover(&extra);
            }
            let res = if devs.is_empty() {
                Err("No HDHomeRun found. Make sure it's on the same network, or enter its IP address.".to_string())
            } else {
                let mut chans = Vec::new();
                let mut err = None;
                for d in &devs {
                    match crate::tv::lineup(d) {
                        Ok(c) => chans.extend(c),
                        Err(e) => err = Some(e.to_string()),
                    }
                }
                if chans.is_empty() {
                    Err(err.unwrap_or_else(|| "The tuner reported no channels — run a channel scan in the HDHomeRun app.".into()))
                } else {
                    Ok((devs, chans))
                }
            };
            *slot.lock() = Some(res);
        });
    }
}

impl App {
    pub(super) fn tv_view(&mut self, ui: &mut Ui, core: &mut Core) {
        let tv = &mut self.tv;
        if !tv.started {
            tv.started = true;
            tv.start(vec![], false);
        }
        let done = tv.job.as_ref().and_then(|j| j.lock().take());
        {
            if let Some(res) = done {
                match res {
                    Ok((d, c)) => {
                        tv.status = format!("{} channel(s) on {} tuner device(s)", c.len(), d.len());
                        tv.devices = d;
                        tv.channels = c;
                    }
                    Err(e) => tv.status = e,
                }
                tv.job = None;
            }
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if text_button(ui, "DISCOVER", 76.0).on_hover_text("Search the local network for HDHomeRun tuners").clicked() {
                tv.start(vec![], true);
            }
            ui.add(egui::TextEdit::singleline(&mut tv.manual).hint_text("Tuner IP (optional)").desired_width(130.0));
            if text_button(ui, "CONNECT", 66.0).clicked() && !tv.manual.trim().is_empty() {
                let ip = tv.manual.trim().to_string();
                tv.start(vec![ip], true);
            }
            ui.add_space(10.0);
            ui.add(egui::TextEdit::singleline(&mut tv.filter).hint_text("Filter channels…").desired_width(170.0));
            if led_button(ui, "FAVORITES", tv.favorites_only, 86.0).clicked() {
                tv.favorites_only = !tv.favorites_only;
            }
            if tv.job.is_some() {
                ui.add(egui::Spinner::new().size(14.0));
            }
            ui.label(egui::RichText::new(&tv.status).size(11.0).color(TEXT_DIM));
        });
        if !tv.devices.is_empty() {
            ui.horizontal(|ui| {
                for d in &tv.devices {
                    ui.label(
                        egui::RichText::new(format!("● {} {} ({} tuners) {}", d.name, d.model, d.tuners, d.base_url))
                            .size(10.5)
                            .color(LCD_TEXT),
                    );
                }
            });
        }
        ui.add_space(4.0);

        let f = tv.filter.to_lowercase();
        let shown: Vec<Channel> = tv
            .channels
            .iter()
            .filter(|c| !tv.favorites_only || c.favorite)
            .filter(|c| f.is_empty() || c.name.to_lowercase().contains(&f) || c.number.starts_with(&f))
            .cloned()
            .collect();
        let playing_url = core.current.and_then(|i| core.playlist.get(i)).map(|e| e.path.to_string_lossy().to_string());
        let mut play: Option<Channel> = None;
        egui::ScrollArea::vertical().id_salt("tv_grid").auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for c in &shown {
                    let (r, resp) = ui.allocate_exact_size(vec2(168.0, 58.0), Sense::click());
                    let p = ui.painter();
                    let live = playing_url.as_deref() == Some(c.url.as_str());
                    super::a11y::button(
                        &resp,
                        &format!("Channel {} {}{}{}{}", c.number, c.name, if c.hd { ", HD" } else { "" }, if c.favorite { ", favorite" } else { "" }, if live { ", playing" } else { "" }),
                    );
                    let face = if live { Color32::from_rgb(0x1d, 0x3a, 0x2a) } else if resp.hovered() { Color32::from_rgb(0x30, 0x33, 0x42) } else { PANEL };
                    bevel(p, r, resp.is_pointer_button_down_on(), face);
                    p.text(r.left_top() + vec2(8.0, 6.0), Align2::LEFT_TOP, &c.number, FontId::monospace(18.0), if live { LCD_ON } else { ACCENT });
                    p.with_clip_rect(r.shrink(4.0)).text(
                        pos2(r.left() + 8.0, r.bottom() - 8.0),
                        Align2::LEFT_BOTTOM,
                        &c.name,
                        FontId::proportional(13.0),
                        Color32::WHITE,
                    );
                    let mut x = r.right() - 6.0;
                    for (badge, on) in [("HD", c.hd), ("★", c.favorite)] {
                        if on {
                            let g = p.layout_no_wrap(badge.to_string(), FontId::monospace(10.0), Color32::BLACK);
                            let br = Rect::from_min_size(pos2(x - g.size().x - 6.0, r.top() + 6.0), g.size() + vec2(6.0, 2.0));
                            p.rect_filled(br, 2.0, if badge == "HD" { LCD_ON } else { ACCENT });
                            p.galley(br.min + vec2(3.0, 1.0), g, Color32::BLACK);
                            x = br.left() - 4.0;
                        }
                    }
                    if resp.clicked() {
                        play = Some(c.clone());
                    }
                    resp.on_hover_text(format!(
                        "{} {}\n{} / {}",
                        c.number,
                        c.name,
                        c.video_codec.clone().unwrap_or_default(),
                        c.audio_codec.clone().unwrap_or_default()
                    ));
                }
            });
            if shown.is_empty() && tv.job.is_none() && !tv.channels.is_empty() {
                ui.label("No channels match the filter.");
            }
        });
        if let Some(c) = play {
            core.play_url(&c.url, &c.title(), true);
        }
    }
}
