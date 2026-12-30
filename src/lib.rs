//! RustyAmp — a classic-style media player with a music library, visualizations,
//! video playback and a Model Context Protocol server for local AI assistants.
//!
//! The desktop program is `src/main.rs`; on Android the same code is loaded by NativeActivity
//! through [`android_main`] in `android.rs`.

pub mod audio;
pub mod captions;
pub mod control;
pub mod core;
pub mod dialog;
pub mod dlna;
pub mod library;
pub mod mcp;
pub mod playlist;
pub mod probe;
pub mod remote;
pub mod skin;
pub mod tv;
pub mod ui;
pub mod update;
pub mod util;
pub mod video;
pub mod viz;

#[cfg(target_os = "android")]
mod android;

/// Physical pixels covered by system bars at the window's left, top, right and bottom edges
/// (Android's navigation bar; zero on the desktop).
/// The operating system asks apps to reduce motion (macOS Reduce motion, GNOME animations off,
/// Windows animations off, Android Remove animations). Read once and cached.
pub fn system_reduce_motion() -> bool {
    static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V.get_or_init(|| {
        #[cfg(target_os = "android")]
        return android::animations_off();
        #[cfg(not(target_os = "android"))]
        {
            let out = |cmd: &str, args: &[&str]| {
                std::process::Command::new(cmd)
                    .args(args)
                    .stderr(std::process::Stdio::null())
                    .output()
                    .ok()
                    .map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase())
                    .unwrap_or_default()
            };
            if cfg!(target_os = "macos") {
                out("defaults", &["read", "com.apple.universalaccess", "reduceMotion"]).trim() == "1"
            } else if cfg!(windows) {
                // MinAnimate "0" = "Animate controls and elements inside windows" off
                let o = out("reg", &["query", r"HKCU\Control Panel\Desktop\WindowMetrics", "/v", "MinAnimate"]);
                o.contains("minanimate") && o.split_whitespace().last() == Some("0")
            } else {
                out("gsettings", &["get", "org.gnome.desktop.interface", "enable-animations"]).trim() == "false"
            }
        }
    })
}

pub fn safe_insets_px() -> [f32; 4] {
    #[cfg(target_os = "android")]
    return android::safe_insets_px();
    #[cfg(not(target_os = "android"))]
    [0.0; 4]
}
