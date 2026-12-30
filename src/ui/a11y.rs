//! Names, roles and values for custom-drawn controls, so screen readers (VoiceOver, NVDA,
//! Narrator, Orca through AccessKit) can say what each one is. Standard egui widgets describe
//! themselves; anything painted by hand calls one of these after allocating its response.

use eframe::egui::{Response, WidgetInfo, WidgetType};

/// The spoken name for a short button caption ("REM" → "Remove selected").
pub fn spoken(label: &str) -> &str {
    match label {
        "+FILE" => "Add files",
        "+DIR" => "Add folder",
        "REM" => "Remove selected",
        "CLR" => "Clear playlist",
        "MIX" => "Shuffle playlist order",
        "SORT" => "Sort playlist",
        "LOAD" => "Load playlist",
        "SAVE" => "Save playlist",
        "SHUF" => "Shuffle",
        "REP" | "REP1" | "REP 1" => "Repeat",
        "EQ" => "Equalizer",
        "PL" => "Playlist",
        "SKIN" => "Skins",
        "RESET" => "Reset equalizer",
        "☰" => "Menu",
        "<" => "Previous preset",
        ">" => "Next preset",
        "FULL" => "Fullscreen",
        "AUTO" => "Cycle presets automatically",
        "REMOTE" => "Web remote",
        "CC" => "Captions",
        "VIZ" | "VISUALIZER" => "Visualizer",
        "VIDEO" => "Video",
        "LIB" | "LIBRARY" => "Library",
        "TV" | "LIVE TV" => "Live TV",
        "NET" | "NETWORK" => "Network",
        "×" => "Clear search",
        "◂ UP" => "Up one folder",
        "NEW KEY" => "New access key",
        "PLAY ALL" => "Play all",
        "ADD ALL" => "Add all to queue",
        "SHUFFLE ALL" => "Shuffle all",
        "ENQUEUE ALL" => "Add all to queue",
        "ADD FOLDER" => "Add folder to library",
        "RESCAN" => "Rescan library",
        "ORGANIZE" => "Organize files",
        "CLEANUP" => "Clean up library",
        "ARTISTS" => "Browse by artist",
        "GENRES" => "Browse by genre",
        "FAVORITES" => "Favorites only",
        "DISCOVER" => "Discover devices",
        "CONNECT" => "Connect",
        "OPEN" => "Open",
        other => other,
    }
}

pub fn button(r: &Response, name: &str) {
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, r.enabled(), name));
}

/// An on/off control.
pub fn toggle(r: &Response, name: &str, on: bool) {
    r.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, r.enabled(), on, name));
}

/// One of a set of tabs or choices; `selected` is the current one.
pub fn choice(r: &Response, name: &str, selected: bool) {
    r.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, r.enabled(), selected, name));
}

/// A slider with a numeric value and how to say it ("70%", "+3.0 dB").
pub fn slider(r: &Response, name: &str, value: f64, text: &str) {
    r.widget_info(|| {
        let mut i = WidgetInfo::slider(r.enabled(), value, name);
        i.current_text_value = Some(text.to_string());
        i
    });
}

/// A picture (the visualizer, the video), described once rather than ignored or noisy.
pub fn image(r: &Response, name: &str) {
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, name));
}

/// A list as one control; `current` describes the selected row.
pub fn list(r: &Response, name: &str, current: Option<&str>) {
    r.widget_info(|| {
        let mut i = WidgetInfo::labeled(WidgetType::Other, true, name);
        i.current_text_value = current.map(str::to_string);
        i
    });
    #[cfg(not(target_os = "android"))]
    r.ctx.accesskit_node_builder(r.id, |b| b.set_role(eframe::egui::accesskit::Role::ListBox));
}

/// A row of a list.
pub fn row(r: &Response, name: &str, selected: bool) {
    r.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, name));
    #[cfg(not(target_os = "android"))]
    r.ctx.accesskit_node_builder(r.id, |b| {
        b.set_role(eframe::egui::accesskit::Role::ListBoxOption);
        b.set_selected(selected);
        b.clear_toggled();
    });
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use eframe::egui::{self, accesskit::Role, vec2, Sense};

    /// Run one frame with AccessKit on and return (role, label, value, toggled, selected) of
    /// every node that has a label.
    fn nodes(build: impl FnMut(&mut egui::Ui)) -> Vec<(Role, String, Option<String>, Option<bool>, Option<bool>)> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut build = build;
        let mut out = Vec::new();
        for _ in 0..2 {
            let full = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| build(ui));
            });
            out = full
                .platform_output
                .accesskit_update
                .expect("accesskit update")
                .nodes
                .into_iter()
                .filter_map(|(_, n)| {
                    let label = n.label()?.to_string();
                    let toggled = n.toggled().map(|t| t == egui::accesskit::Toggled::True);
                    Some((n.role(), label, n.value().map(str::to_string), toggled, n.is_selected()))
                })
                .collect();
        }
        out
    }

    #[test]
    fn custom_controls_are_described() {
        let n = nodes(|ui| {
            let r = ui.allocate_response(vec2(40.0, 18.0), Sense::click());
            button(&r, spoken("REM"));
            let r = ui.allocate_response(vec2(40.0, 18.0), Sense::click());
            toggle(&r, spoken("SHUF"), true);
            let r = ui.allocate_response(vec2(100.0, 10.0), Sense::click_and_drag());
            slider(&r, "Volume", 70.0, "70%");
            let r = ui.allocate_response(vec2(100.0, 100.0), Sense::click());
            image(&r, "Visualizer: Nebula Drift");
            let r = ui.allocate_response(vec2(100.0, 100.0), Sense::FOCUSABLE);
            list(&r, "Playlist, 2 items", Some("Track 2 of 2, Beep, 0:05"));
            let r = ui.allocate_response(vec2(100.0, 18.0), Sense::CLICK);
            row(&r, "Track 2 of 2, Beep, 0:05, playing", true);
        });
        let find = |label: &str| n.iter().find(|x| x.1 == label).unwrap_or_else(|| panic!("no node {label:?} in {n:?}")).clone();
        assert_eq!(find("Remove selected").0, Role::Button);
        let shuf = find("Shuffle");
        assert_eq!((shuf.0, shuf.3), (Role::CheckBox, Some(true)));
        let vol = find("Volume");
        assert_eq!((vol.0, vol.2.as_deref()), (Role::Slider, Some("70%")));
        assert_eq!(find("Visualizer: Nebula Drift").0, Role::Image);
        let list = find("Playlist, 2 items");
        assert_eq!((list.0, list.2.as_deref()), (Role::ListBox, Some("Track 2 of 2, Beep, 0:05")));
        let row = find("Track 2 of 2, Beep, 0:05, playing");
        assert_eq!((row.0, row.4), (Role::ListBoxOption, Some(true)));
    }
}
