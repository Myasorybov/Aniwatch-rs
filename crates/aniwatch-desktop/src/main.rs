//! Desktop UI shell (`gpui = "0.2.2"`).

mod image_cache;
mod theme;
mod views;

use gpui::{App, AppContext, Application, WindowOptions};

use crate::views::shell::ShellView;

fn main() {
    let _ = aniwatch_core::core_crate_ready();

    Application::new().run(|cx: &mut App| {
        cx.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(ShellView::new)
        })
        .expect("open main aniwatch window");
    });
}
