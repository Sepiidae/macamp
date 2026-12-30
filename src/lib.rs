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
pub fn safe_insets_px() -> [f32; 4] {
    #[cfg(target_os = "android")]
    return android::safe_insets_px();
    #[cfg(not(target_os = "android"))]
    [0.0; 4]
}
