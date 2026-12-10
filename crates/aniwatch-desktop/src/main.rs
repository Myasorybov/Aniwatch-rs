//! Desktop UI shell (`gpui = "0.2.2"`).

mod image_cache;
mod player;
mod runtime;
mod theme;
mod upscaler;
mod views;

use gpui::{App, AppContext, Application, WindowOptions};
use tracing::Level;

use crate::views::shell::ShellView;

fn init_tracing() {
    let level = match std::env::var("RUST_LOG").as_deref() {
        Ok("trace") => Level::TRACE,
        Ok("debug") => Level::DEBUG,
        Ok("warn") => Level::WARN,
        Ok("error") => Level::ERROR,
        _ => Level::INFO,
    };
    let _ = tracing_subscriber::fmt()
        .with_max_level(level)
        .try_init();
}

fn main() {
    init_tracing();

    Application::new().run(|cx: &mut App| {
        cx.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(ShellView::new)
        })
        .expect("open main aniwatch window");
    });
}
