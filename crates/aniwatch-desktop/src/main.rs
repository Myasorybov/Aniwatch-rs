//! Desktop UI shell (`rust-glass` + Apple DESIGN.md).
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use std::str::FromStr;

use aniwatch_desktop::views::shell::AniwatchApp;
use rust_glass::{Options, WindowIcon, run};
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::prelude::*;

const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/icon-256.png");

fn load_window_icon() -> Option<WindowIcon> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(WindowIcon {
        width,
        height,
        rgba: img.into_raw(),
    })
}

fn default_log_targets() -> Targets {
    Targets::new()
        .with_default(LevelFilter::INFO)
        .with_target("wgpu", LevelFilter::WARN)
        .with_target("wgpu_core", LevelFilter::WARN)
        .with_target("wgpu_hal", LevelFilter::WARN)
        .with_target("naga", LevelFilter::WARN)
        .with_target("blade_graphics", LevelFilter::WARN)
}

fn build_log_targets(rust_log: Option<&str>) -> Targets {
    let Some(spec) = rust_log.map(str::trim).filter(|s| !s.is_empty()) else {
        return default_log_targets();
    };
    let Ok(parsed) = Targets::from_str(spec) else {
        return default_log_targets();
    };

    let max_target = parsed.iter().map(|(_, lvl)| lvl).max();
    let default_lvl = parsed.default_level().unwrap_or(LevelFilter::OFF);
    let has_log_target = parsed.iter().any(|(t, _)| t == "log");

    if let Some(max_lvl) = max_target {
        if max_lvl != LevelFilter::OFF && default_lvl < max_lvl && !has_log_target {
            return parsed.with_target("log", max_lvl);
        }
    }
    parsed
}

fn init_tracing() {
    let filter = build_log_targets(std::env::var("RUST_LOG").ok().as_deref());
    let _ = tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer())
        .with(filter)
        .try_init();
}

fn main() -> Result<(), String> {
    aniwatch_desktop::player::ensure_c_numeric_locale();
    aniwatch_desktop::player::ensure_loopback_no_proxy();
    init_tracing();

    let mut args = std::env::args().skip(1);
    let mut positional = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--capture" {
            let dir = args
                .next()
                .ok_or_else(|| "--capture requires a directory path".to_owned())?;
            let mut app = AniwatchApp::new();
            return app.capture_ui_screens(std::path::Path::new(&dir));
        }
        positional.push(arg);
    }

    let initial_link = aniwatch_desktop::deeplink::extract_cli_link(positional);
    if let Some(ref url) = initial_link {
        if aniwatch_desktop::deeplink::try_forward_to_running_instance(url) {
            return Ok(());
        }
    }
    aniwatch_desktop::deeplink::register_url_scheme_handler();

    let app = AniwatchApp::new_with_link(initial_link);
    let options = Options {
        title: "Aniwatch".into(),
        size: app.saved_window_size(),
        min_size: (960.0, 640.0),
        vsync: true,
        low_power: false,
        icon: load_window_icon(),
        title_bar_follows_theme: true,
        ..Default::default()
    };

    run(options, app)
}

#[cfg(test)]
mod tests {
    use tracing::Level;

    use super::build_log_targets;

    #[test]
    fn default_filter_silences_gpu_and_naga_info() {
        let targets = build_log_targets(None);
        assert!(!targets.would_enable("wgpu_core::device", &Level::INFO));
        assert!(targets.would_enable("wgpu_core::device", &Level::WARN));
        assert!(!targets.would_enable("naga::front::wgsl", &Level::INFO));
        assert!(targets.would_enable("naga::front::wgsl", &Level::WARN));
        assert!(targets.would_enable("aniwatch_desktop::views::player", &Level::INFO));
    }

    #[test]
    fn explicit_rust_log_directives_and_log_bridging() {
        let targets = build_log_targets(Some("aniwatch_desktop=debug,wgpu=warn"));
        assert!(targets.would_enable("aniwatch_desktop::player", &Level::DEBUG));
        assert!(!targets.would_enable("wgpu::backend", &Level::INFO));
        assert!(targets.would_enable("wgpu::backend", &Level::WARN));
        assert!(targets.would_enable("log", &Level::DEBUG));

        let wgpu_info = build_log_targets(Some("wgpu=info"));
        assert!(wgpu_info.would_enable("wgpu::backend", &Level::INFO));
        assert!(wgpu_info.would_enable("log", &Level::INFO));
    }

    #[test]
    fn invalid_rust_log_falls_back_to_default() {
        let targets = build_log_targets(Some("not=a=valid=level"));
        assert!(!targets.would_enable("naga::front::wgsl", &Level::INFO));
        assert!(targets.would_enable("aniwatch_desktop", &Level::INFO));
    }
}
