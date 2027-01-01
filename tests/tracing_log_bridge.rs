//! winit 0.30 reports Android's onDestroy only as a `tracing` event. The Android exit hook
//! (src/android.rs) watches for it in our `log::Log`, so `tracing` must forward events to `log`
//! (its "log" feature). Without it, swiping the app away hangs it (#62).

use std::sync::Mutex;

static SEEN: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        SEEN.lock().unwrap().push((r.target().to_string(), r.args().to_string()));
    }
    fn flush(&self) {}
}

#[test]
fn winit_tracing_events_reach_the_log_logger() {
    log::set_logger(&Capture).unwrap();
    log::set_max_level(log::LevelFilter::Info);
    // What winit 0.30 emits from platform_impl/android on MainEvent::Destroy.
    tracing::warn!(target: "winit::platform_impl::android", "TODO: forward onDestroy notification to application");
    let seen = SEEN.lock().unwrap();
    assert!(
        seen.iter().any(|(t, m)| t.starts_with("winit") && m.contains("onDestroy")),
        "tracing did not forward the event to log: {seen:?}"
    );
}
