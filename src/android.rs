//! Android entry point. NativeActivity loads `librustyamp.so` and calls [`android_main`].
//!
//! * Logging: `log` macros and anything written to stdout/stderr go to logcat (tag "RustyAmp").
//! * Data lives in the app's private storage.
//! * Music access needs a runtime permission (READ_MEDIA_AUDIO on Android 13+,
//!   READ_EXTERNAL_STORAGE before). Once granted, the phone's Music and Download folders are
//!   added to the library and scanned on first run.

use android_activity::AndroidApp;
use jni::objects::{JObject, JValue};
use jni::JavaVM;
use std::io::{BufRead, BufReader};
use std::os::fd::FromRawFd;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

/// The NativeActivity's Java object (a global reference owned by android-activity).
static ACTIVITY: OnceLock<usize> = OnceLock::new();
static APP: OnceLock<AndroidApp> = OnceLock::new();
static ON_DESTROY: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// What to do (save settings) just before the process exits when Android destroys the activity.
pub fn on_destroy(f: impl Fn() + Send + Sync + 'static) {
    let _ = ON_DESTROY.set(Box::new(f));
}

/// Android destroys the activity when the user leaves with Back, and relaunches it for some
/// configuration changes (a rotation that lands while it is starting). NativeActivity's
/// `onDestroy` then waits for `android_main` to return, but winit 0.30 ignores the destroy
/// request and keeps the event loop running, so the app froze. eframe can't be started again in
/// the same process anyway, so save and exit: a relaunch then starts in a fresh process.
fn destroyed() -> ! {
    log::info!("activity destroyed; saving and exiting");
    if let Some(f) = ON_DESTROY.get() {
        f();
    }
    // Stop the foreground service first: if the process dies with it still started, Android
    // counts it as crashed and restarts an empty RustyAmp process (#68).
    playback_service(false, "");
    log::logger().flush();
    // _exit: skip atexit handlers and C++ static destructors (audio), which can block.
    unsafe { libc::_exit(0) }
}

/// logcat logger that also notices winit's destroy notice: winit doesn't pass `onDestroy` on to
/// the app, it only logs that it received it.
struct Logger(android_logger::AndroidLogger);

impl log::Log for Logger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        self.0.enabled(m)
    }
    fn log(&self, r: &log::Record) {
        self.0.log(r);
        if is_destroy_notice(r.target(), &r.args().to_string()) {
            destroyed();
        }
    }
    fn flush(&self) {
        self.0.flush()
    }
}

fn is_destroy_notice(target: &str, msg: &str) -> bool {
    target.starts_with("winit") && msg.contains("onDestroy")
}

/// System bar insets read from the window (left, top, right, bottom), refreshed by a thread.
static INSETS: std::sync::Mutex<[f32; 4]> = std::sync::Mutex::new([0.0; 4]);

/// Ask the decor view for its system window insets (navigation bar, cutouts).
fn read_window_insets() -> jni::errors::Result<[f32; 4]> {
    with_activity(|env, act| {
        let win = env.call_method(act, "getWindow", "()Landroid/view/Window;", &[])?.l()?;
        let decor = env.call_method(&win, "getDecorView", "()Landroid/view/View;", &[])?.l()?;
        let ins = env.call_method(&decor, "getRootWindowInsets", "()Landroid/view/WindowInsets;", &[])?.l()?;
        if ins.is_null() {
            return Ok([0.0; 4]);
        }
        let mut v = [0.0f32; 4];
        for (i, m) in ["getSystemWindowInsetLeft", "getSystemWindowInsetTop", "getSystemWindowInsetRight", "getSystemWindowInsetBottom"].iter().enumerate() {
            v[i] = env.call_method(&ins, *m, "()I", &[])?.i()? as f32;
        }
        Ok(v)
    })
    .map_err(|_| jni::errors::Error::JavaException)
}

/// Space taken by system bars (navigation bar, display cutout) at the window's edges, in
/// physical pixels: left, top, right, bottom.
pub fn safe_insets_px() -> [f32; 4] {
    let polled = *INSETS.lock().unwrap();
    if polled.iter().any(|v| *v > 0.0) {
        return polled;
    }
    let Some(app) = APP.get() else { return [0.0; 4] };
    let Some(win) = app.native_window() else { return [0.0; 4] };
    let (w, h) = (win.width(), win.height());
    let r = app.content_rect();
    if r.right <= r.left || r.bottom <= r.top {
        return [0.0; 4];
    }
    [r.left.max(0) as f32, r.top.max(0) as f32, (w - r.right).max(0) as f32, (h - r.bottom).max(0) as f32]
}

#[no_mangle]
fn android_main(app: AndroidApp) {
    let config = android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("RustyAmp");
    if log::set_boxed_logger(Box::new(Logger(android_logger::AndroidLogger::new(config)))).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    std::panic::set_hook(Box::new(|p| log::error!("panic: {p}")));
    redirect_stdio();

    let _ = ACTIVITY.set(app.activity_as_ptr() as usize);
    let _ = APP.set(app.clone());
    if let Some(dir) = app.internal_data_path() {
        std::env::set_var("RUSTYAMP_DATA_DIR", dir);
    }
    match native_library_dir() {
        Ok(d) => std::env::set_var("RUSTYAMP_TOOLS_DIR", d),
        Err(e) => log::warn!("native library dir: {e:#}"),
    }
    log::info!("ffmpeg: {:?}", crate::util::ffmpeg());
    log::info!("RustyAmp {} starting; data in {}", env!("CARGO_PKG_VERSION"), crate::util::data_dir().display());

    std::thread::spawn(|| loop {
        // Insets change on rotation and when the navigation bar mode changes.
        if let Ok(v) = read_window_insets() {
            *INSETS.lock().unwrap() = v;
        }
        std::thread::sleep(Duration::from_millis(1000));
    });
    std::thread::spawn(|| {
        if let Err(e) = media_permission_then_scan() {
            log::warn!("music permission/scan: {e:#}");
        }
    });

    if let Err(e) = crate::ui::run_android(app) {
        log::error!("UI exited with error: {e:#}");
    }
    // eframe runs once per process: a second activity in this process (Android creates the new
    // one before destroying the old, e.g. on a relaunch) gets "EventLoop can't be recreated" and
    // would sit frozen. Exit instead, so Android starts the activity again in a fresh process.
    destroyed();
}

/// Send stdout and stderr (eprintln!, panics before the logger) to logcat.
fn redirect_stdio() {
    let mut fds = [0i32; 2];
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return;
        }
        libc::dup2(fds[1], 1);
        libc::dup2(fds[1], 2);
    }
    let read = unsafe { std::fs::File::from_raw_fd(fds[0]) };
    std::thread::spawn(move || {
        for line in BufReader::new(read).lines().map_while(Result::ok) {
            log::info!("{line}");
        }
    });
}

fn with_activity<T>(f: impl FnOnce(&mut jni::JNIEnv, &JObject) -> jni::errors::Result<T>) -> anyhow::Result<T> {
    let ctx = ndk_context::android_context();
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }?;
    // ndk-context's context is the Application; permissions need the Activity.
    let ptr = ACTIVITY.get().copied().map(|p| p as *mut std::ffi::c_void).unwrap_or(ctx.context());
    let activity = unsafe { JObject::from_raw(ptr.cast()) };
    let mut env = vm.attach_current_thread()?;
    let r = f(&mut env, &activity);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    Ok(r?)
}

/// Open a web page in the browser (ACTION_VIEW).
pub fn open_url(url: &str) -> anyhow::Result<()> {
    with_activity(|env, act| {
        let s = env.new_string(url)?;
        let uri = env
            .call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[(&s).into()])?
            .l()?;
        let action = env.new_string("android.intent.action.VIEW")?;
        let intent = env.new_object("android/content/Intent", "(Ljava/lang/String;Landroid/net/Uri;)V", &[(&action).into(), (&uri).into()])?;
        env.call_method(act, "startActivity", "(Landroid/content/Intent;)V", &[(&intent).into()])?;
        Ok(())
    })
}

/// Where Android unpacked lib/<abi>/*.so, including the bundled ffmpeg and ffprobe programs.
fn native_library_dir() -> anyhow::Result<String> {
    with_activity(|env, act| {
        let info = env.call_method(act, "getApplicationInfo", "()Landroid/content/pm/ApplicationInfo;", &[])?.l()?;
        let dir = env.get_field(&info, "nativeLibraryDir", "Ljava/lang/String;")?.l()?;
        let s: String = env.get_string(&dir.into())?.into();
        Ok(s)
    })
}

fn sdk_int() -> i32 {
    with_activity(|env, _| env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?.i()).unwrap_or(0)
}

const NOTIFY: &str = "android.permission.POST_NOTIFICATIONS";

fn media_permissions() -> Vec<&'static str> {
    if sdk_int() >= 33 {
        // Notifications: the playback service's "Playing" notification (tap to return).
        vec!["android.permission.READ_MEDIA_AUDIO", "android.permission.READ_MEDIA_VIDEO", NOTIFY]
    } else {
        vec!["android.permission.READ_EXTERNAL_STORAGE"]
    }
}

fn granted(perm: &str) -> bool {
    with_activity(|env, act| {
        let p = env.new_string(perm)?;
        let r = env.call_method(act, "checkSelfPermission", "(Ljava/lang/String;)I", &[JValue::Object(&p)])?.i()?;
        Ok(r == 0)
    })
    .unwrap_or(false)
}

fn request(perms: &[&str]) -> anyhow::Result<()> {
    with_activity(|env, act| {
        let arr = env.new_object_array(perms.len() as i32, "java/lang/String", JObject::null())?;
        for (i, p) in perms.iter().enumerate() {
            let s = env.new_string(p)?;
            env.set_object_array_element(&arr, i as i32, s)?;
        }
        env.call_method(act, "requestPermissions", "([Ljava/lang/String;I)V", &[JValue::Object(&arr), JValue::Int(1)])?;
        Ok(())
    })
}

fn media_permission_then_scan() -> anyhow::Result<()> {
    let perms = media_permissions();
    let main = perms[0];
    let asked = !granted(main);
    if asked {
        // Give the window a moment to appear so the system dialog shows over it.
        std::thread::sleep(Duration::from_millis(800));
        request(&perms)?;
        // Wait for the user's answer (up to 10 minutes).
        let mut waited = 0;
        while !granted(main) {
            std::thread::sleep(Duration::from_millis(500));
            waited += 1;
            if waited > 1200 {
                anyhow::bail!("music permission not granted");
            }
        }
    }
    log::info!("music permission granted");
    if !asked && sdk_int() >= 33 && !granted(NOTIFY) {
        // Installs from before the playback service: ask once more (Android stops showing the
        // dialog after it has been declined twice).
        let _ = request(&[NOTIFY]);
    }
    let mut lib = crate::library::Library::open_default()?;
    if lib.folders().is_empty() {
        for d in ["/storage/emulated/0/Music", "/storage/emulated/0/Download"] {
            if Path::new(d).is_dir() {
                lib.add_folder(Path::new(d))?;
            }
        }
    }
    let report = lib.scan_all(&mut |_, _| {})?;
    log::info!("library scan: {}", serde_json::to_string(&report).unwrap_or_default());
    let _ = crate::control::call("library_changed", serde_json::json!({}));
    Ok(())
}

/// Android's "Remove animations" accessibility setting (animator duration scale 0).
pub fn animations_off() -> bool {
    with_activity(|env, act| {
        let resolver = env.call_method(act, "getContentResolver", "()Landroid/content/ContentResolver;", &[])?.l()?;
        let key = env.new_string("animator_duration_scale")?;
        let scale = env
            .call_static_method(
                "android/provider/Settings$Global",
                "getFloat",
                "(Landroid/content/ContentResolver;Ljava/lang/String;F)F",
                &[(&resolver).into(), (&key).into(), 1.0f32.into()],
            )?
            .f()?;
        Ok(scale == 0.0)
    })
    .unwrap_or(false)
}

/// Start (with the track title for its notification) or stop the media-playback foreground
/// service that keeps Android from suspending RustyAmp while it plays with the screen off.
pub fn playback_service(on: bool, title: &str) {
    let r = with_activity(|env, act| {
        // App classes aren't visible to FindClass on native threads; use the app's class loader.
        let loader = env.call_method(act, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?.l()?;
        let name = env.new_string("io.github.rustyamp.PlaybackService")?;
        let cls = env.call_method(&loader, "loadClass", "(Ljava/lang/String;)Ljava/lang/Class;", &[(&name).into()])?.l()?;
        let intent = env.new_object("android/content/Intent", "(Landroid/content/Context;Ljava/lang/Class;)V", &[act.into(), (&cls).into()])?;
        if on {
            let key = env.new_string("title")?;
            let val = env.new_string(title)?;
            env.call_method(&intent, "putExtra", "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;", &[(&key).into(), (&val).into()])?;
            env.call_method(act, "startForegroundService", "(Landroid/content/Intent;)Landroid/content/ComponentName;", &[(&intent).into()])?;
        } else {
            env.call_method(act, "stopService", "(Landroid/content/Intent;)Z", &[(&intent).into()])?;
        }
        Ok(())
    });
    if let Err(e) = r {
        log::warn!("playback service ({}): {e:#}", if on { "start" } else { "stop" });
    }
}
