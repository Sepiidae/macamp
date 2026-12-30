// Android: cpal's Oboe backend is C++, built against the NDK's static C++ runtime, which then
// has to be linked into librustyamp.so explicitly.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-lib=c++_static");
        println!("cargo:rustc-link-lib=c++abi");
    }
}
