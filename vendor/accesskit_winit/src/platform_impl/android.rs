// Copyright 2025 The AccessKit Authors. All rights reserved.
// Licensed under the Apache License, Version 2.0 (found in
// the LICENSE-APACHE file).

use accesskit::{ActionHandler, ActivationHandler, DeactivationHandler, TreeUpdate};
use accesskit_android::{
    jni::{objects::JObject, JavaVM},
    InjectingAdapter,
};
use winit::{
    event::WindowEvent, event_loop::ActiveEventLoop, platform::android::ActiveEventLoopExtAndroid,
    window::Window,
};

pub struct Adapter {
    adapter: InjectingAdapter,
}

impl Adapter {
    pub fn new(
        event_loop: &ActiveEventLoop,
        _window: &Window,
        activation_handler: impl 'static + ActivationHandler + Send,
        action_handler: impl 'static + ActionHandler + Send,
        _deactivation_handler: impl 'static + DeactivationHandler,
    ) -> Self {
        eprintln!("accesskit: creating Android adapter");
        let app = event_loop.android_app();
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr() as *mut _) }.unwrap();
        let mut env = vm.get_env().unwrap();
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr() as *mut _) };
        // RustyAmp patch: GameActivity keeps its view in mSurfaceView; NativeActivity in
        // mNativeContentView. Try both, then fall back to the window's decor view.
        let mut field = |name: &str, sig: &str| {
            let v = env.get_field(&activity, name, sig).and_then(|v| v.l()).ok().filter(|o| !o.is_null());
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            v
        };
        let view = field("mSurfaceView", "Lcom/google/androidgamesdk/GameActivity$InputEnabledSurfaceView;")
            .or_else(|| field("mNativeContentView", "Landroid/app/NativeActivity$NativeContentView;"))
            .or_else(|| {
                let window = env.call_method(&activity, "getWindow", "()Landroid/view/Window;", &[]).ok()?.l().ok()?;
                env.call_method(&window, "getDecorView", "()Landroid/view/View;", &[]).ok()?.l().ok()
            })
            .expect("no Android view to attach AccessKit to");
        eprintln!("accesskit: attaching to the view");
        let adapter = InjectingAdapter::new(&mut env, &view, activation_handler, action_handler);
        eprintln!("accesskit: adapter ready");
        Self { adapter }
    }

    pub fn update_if_active(&mut self, updater: impl FnOnce() -> TreeUpdate) {
        self.adapter.update_if_active(updater);
    }

    pub fn process_event(&mut self, _window: &Window, _event: &WindowEvent) {}
}
