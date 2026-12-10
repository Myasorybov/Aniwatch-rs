fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_NCNN_UPSCALE");
    if std::env::var_os("CARGO_FEATURE_NCNN_UPSCALE").is_some() {
        println!("cargo:rustc-link-lib=ncnn");
    }
}
