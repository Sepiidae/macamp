# accesskit_winit 0.27.0 (patched for RustyAmp)

Upstream: <https://github.com/AccessKit/accesskit>, Copyright The AccessKit Authors, licensed
under the Apache License 2.0 (`LICENSE-APACHE`). Copied from the crates.io release and used
through `[patch.crates-io]` in RustyAmp's `Cargo.toml`.

The only change is in `src/platform_impl/android.rs`: upstream attaches the Android adapter
to GameActivity's `mSurfaceView` and panics on a NativeActivity. The patched version also
tries NativeActivity's `mNativeContentView` and then the window's decor view, so TalkBack
works in RustyAmp's NativeActivity build. The examples directory was removed.

Drop this copy once upstream supports NativeActivity or RustyAmp moves to GameActivity.
