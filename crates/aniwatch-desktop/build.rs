fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_NCNN_UPSCALE");
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_EMBEDDED_MPV");
    if std::env::var_os("CARGO_FEATURE_NCNN_UPSCALE").is_some() {
        println!("cargo:rustc-link-lib=ncnn");
    }
    if std::env::var_os("CARGO_FEATURE_EMBEDDED_MPV").is_some() {
        println!("cargo:rustc-link-lib=mpv");
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
            println!("cargo:rustc-link-lib=EGL");
            println!("cargo:rustc-link-lib=GL");
        }
    }
}
