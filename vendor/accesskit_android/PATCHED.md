# accesskit_android 0.2.0 (patched for RustyAmp)

Upstream: <https://github.com/AccessKit/accesskit>, Copyright The AccessKit Authors, licensed
under the MIT or Apache License 2.0 (`LICENSE-APACHE`). Copied from the crates.io release and
used through `[patch.crates-io]` in RustyAmp's `Cargo.toml`.

The only change is in `src/event.rs`: `QueuedEvents::raise` returns early when accessibility is
off. Without it, an event sent just after TalkBack (or any accessibility service) disconnects
made the framework throw "Accessibility off", and the unwrap of that exception aborted the app.
Upstream made the same fix in later releases (0.10 checks `AccessibilityManager.isEnabled`).

Drop this copy when RustyAmp moves to an eframe whose accesskit_android has the check.
