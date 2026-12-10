use aniwatch_core::CoreCommand;
use aniwatch_net::ProxySettings;
use aniwatch_store::BlobStats;
use aniwatch_types::{AppSettings, NetHealth, ThemeSkin};
use gpui::{
    Context, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::runtime::CoreBridge;
use crate::theme::Theme;

#[derive(Clone, Copy, Debug)]
pub struct ThemeSelected(pub ThemeSkin);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProxyMode {
    None,
    System,
    Http,
    Socks5,
}

/// Settings view: theme, disk/L1 cache management, low-bandwidth mode, proxy, and NetHealth.
pub struct SettingsView {
    bridge: CoreBridge,
    theme_skin: ThemeSkin,
    theme: Theme,
    settings: AppSettings,
    blob_stats: BlobStats,
    net_health: NetHealth,
    proxy_mode: ProxyMode,
    proxy_url: String,
    proxy_url_display: SharedString,
    focus_handle: FocusHandle,
}

impl EventEmitter<ThemeSelected> for SettingsView {}

impl SettingsView {
    pub fn new(bridge: CoreBridge, theme_skin: ThemeSkin, theme: Theme, cx: &mut Context<Self>) -> Self {
        let settings = bridge.core().get_settings().unwrap_or_default();
        let blob_stats = bridge.core().blob_stats().unwrap_or(BlobStats {
            count: 0,
            total_bytes: 0,
            max_bytes: 0,
        });
        let net_health = bridge.core().net_health();
        Self {
            bridge,
            theme_skin,
            theme,
            settings,
            blob_stats,
            net_health,
            proxy_mode: ProxyMode::None,
            proxy_url: "http://127.0.0.1:8080".to_owned(),
            proxy_url_display: SharedString::new_static("http://127.0.0.1:8080"),
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn set_theme(&mut self, skin: ThemeSkin, theme: Theme, cx: &mut Context<Self>) {
        self.theme_skin = skin;
        self.theme = theme;
        cx.notify();
    }

    pub fn set_blob_stats(&mut self, stats: BlobStats, cx: &mut Context<Self>) {
        self.blob_stats = stats;
        cx.notify();
    }

    pub fn set_settings(&mut self, settings: AppSettings, cx: &mut Context<Self>) {
        self.settings = settings;
        cx.notify();
    }

    pub fn set_net_health(&mut self, health: NetHealth, cx: &mut Context<Self>) {
        if self.net_health != health {
            self.net_health = health;
            cx.notify();
        }
    }

    fn toggle_russian_titles(&mut self, cx: &mut Context<Self>) {
        self.settings.prefer_russian_titles = !self.settings.prefer_russian_titles;
        self.bridge
            .dispatch(CoreCommand::UpdateSettings(Box::new(self.settings)));
        cx.notify();
    }

    fn toggle_low_bandwidth(&mut self, cx: &mut Context<Self>) {
        let is_low = self.settings.max_concurrent_images <= 2;
        if is_low {
            self.settings.max_concurrent_images = 4;
            self.settings.cover_cache_budget_mib = 256;
        } else {
            self.settings.max_concurrent_images = 2;
            self.settings.cover_cache_budget_mib = 64;
        }
        self.bridge
            .dispatch(CoreCommand::UpdateSettings(Box::new(self.settings)));
        cx.notify();
    }

    fn apply_proxy(&self) {
        let proxy = match self.proxy_mode {
            ProxyMode::None => ProxySettings::none(),
            ProxyMode::System => ProxySettings {
                mode: aniwatch_net::ProxyMode::System,
                username: None,
                password: None,
            },
            ProxyMode::Http => ProxySettings::http(self.proxy_url.as_str()),
            ProxyMode::Socks5 => ProxySettings::socks5(self.proxy_url.as_str()),
        };
        self.bridge.dispatch(CoreCommand::UpdateProxy(Box::new(proxy)));
    }

    fn handle_proxy_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let ctrl_u = event.keystroke.modifiers.control && key == "u";
        if key == "backspace" {
            if !self.proxy_url.is_empty() {
                self.proxy_url.pop();
                self.proxy_url_display = SharedString::from(self.proxy_url.clone());
                cx.notify();
            }
        } else if key == "escape" || ctrl_u {
            if !self.proxy_url.is_empty() {
                self.proxy_url.clear();
                self.proxy_url_display = SharedString::new_static("");
                cx.notify();
            }
        } else if key == "enter" {
            self.apply_proxy();
        } else if !event.keystroke.modifiers.control && !event.keystroke.modifiers.alt {
            if let Some(ch) = &event.keystroke.key_char {
                if !ch.chars().any(char::is_control) {
                    self.proxy_url.push_str(ch);
                    self.proxy_url_display = SharedString::from(self.proxy_url.clone());
                    cx.notify();
                }
            }
        }
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let proxy_focused = self.focus_handle.is_focused(window);
        let low_bw = self.settings.max_concurrent_images <= 2;
        let cache_mib = self.blob_stats.total_bytes as f64 / (1024.0 * 1024.0);

        let proxy_modes = [
            (ProxyMode::None, "None"),
            (ProxyMode::System, "System"),
            (ProxyMode::Http, "HTTP"),
            (ProxyMode::Socks5, "SOCKS5"),
        ];

        let proxy_buttons = proxy_modes.into_iter().enumerate().map(|(idx, (mode, label))| {
            let active = self.proxy_mode == mode;
            div()
                .id(("proxy-mode", idx))
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .bg(if active {
                    theme.accent_soft
                } else {
                    theme.bg
                })
                .border_1()
                .border_color(theme.line_soft)
                .text_xs()
                .text_color(theme.text)
                .on_click(cx.listener(move |this, _ev, _win, cx| {
                    this.proxy_mode = mode;
                    cx.notify();
                }))
                .child(label)
        });

        div()
            .size_full()
            .min_h_0()
            .p(px(24.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .overflow_hidden()
            .child(
                div()
                    .text_lg()
                    .text_color(theme.text)
                    .child("Настройки"),
            )
            .child(
                div()
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line_soft)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.text)
                            .child(match self.theme_skin {
                                ThemeSkin::Dark => "Оформление: Тёмная",
                                ThemeSkin::Light => "Оформление: Светлая",
                                ThemeSkin::Amoled => "Оформление: AMOLED",
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.0))
                            .children(
                                [
                                    (ThemeSkin::Dark, "◐ Тёмная"),
                                    (ThemeSkin::Light, "☀ Светлая"),
                                    (ThemeSkin::Amoled, "⬤ AMOLED"),
                                ]
                                .into_iter()
                                .enumerate()
                                .map(|(idx, (skin, label))| {
                                    let active = self.theme_skin == skin;
                                    div()
                                        .id(("settings-skin", idx))
                                        .px(px(10.0))
                                        .py(px(5.0))
                                        .rounded(px(999.0))
                                        .bg(if active {
                                            theme.accent_soft
                                        } else {
                                            theme.bg
                                        })
                                        .border_1()
                                        .border_color(if active {
                                            theme.accent
                                        } else {
                                            theme.line_soft
                                        })
                                        .text_xs()
                                        .text_color(theme.text)
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |_this, _ev, _win, cx| {
                                            cx.emit(ThemeSelected(skin));
                                        }))
                                        .child(label)
                                }),
                            ),
                    ),
            )
            .child(
                div()
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line_soft)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.text)
                            .child(format!(
                                "Кэш обложек на диске: {:.2} MiB ({} файлов)",
                                cache_mib, self.blob_stats.count
                            )),
                    )
                    .child(
                        div()
                            .id("settings-clear-cache")
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded(px(999.0))
                            .bg(theme.bg)
                            .border_1()
                            .border_color(theme.line_soft)
                            .text_xs()
                            .text_color(theme.bad)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _ev, _win, cx| {
                                this.bridge.clear_l1_cache(cx);
                                this.bridge.dispatch(CoreCommand::ClearCache);
                            }))
                            .child("Очистить кэш"),
                    ),
            )
            .child(
                div()
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line_soft)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.text)
                            .child(if low_bw {
                                "Экономия трафика: ВКЛ (2 потока, 64 MiB)"
                            } else {
                                "Экономия трафика: ВЫКЛ (4 потока, 256 MiB)"
                            }),
                    )
                    .child(
                        div()
                            .id("settings-low-bw")
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded(px(999.0))
                            .bg(theme.accent_soft)
                            .text_xs()
                            .text_color(theme.text)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _ev, _win, cx| {
                                this.toggle_low_bandwidth(cx);
                            }))
                            .child(if low_bw { "Выключить" } else { "Включить" }),
                    ),
            )
            .child(
                div()
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line_soft)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.text)
                            .child(if self.settings.prefer_russian_titles {
                                "Русские названия: ВКЛ (animori-data)"
                            } else {
                                "Русские названия: ВЫКЛ (Romaji / English)"
                            }),
                    )
                    .child(
                        div()
                            .id("settings-ru-titles")
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded(px(999.0))
                            .bg(theme.accent_soft)
                            .text_xs()
                            .text_color(theme.text)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _ev, _win, cx| {
                                this.toggle_russian_titles(cx);
                            }))
                            .child(if self.settings.prefer_russian_titles {
                                "Выключить"
                            } else {
                                "Включить"
                            }),
                    ),
            )
            .child(
                div()
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line_soft)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.text)
                            .child("Настройка прокси"),
                    )
                    .child(div().flex().gap(px(8.0)).children(proxy_buttons))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("proxy-url-input")
                                    .track_focus(&self.focus_handle)
                                    .on_click(cx.listener(|this, _ev, window, _cx| {
                                        window.focus(&this.focus_handle);
                                    }))
                                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _win, cx| {
                                        this.handle_proxy_key(ev, cx);
                                    }))
                                    .flex_1()
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(999.0))
                                    .bg(theme.bg)
                                    .border_1()
                                    .border_color(if proxy_focused {
                                        theme.accent
                                    } else {
                                        theme.line_soft
                                    })
                                    .cursor_text()
                                    .text_xs()
                                    .text_color(theme.text)
                                    .child(self.proxy_url_display.clone()),
                            )
                            .child(
                                div()
                                    .id("proxy-apply")
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(999.0))
                                    .bg(theme.accent)
                                    .text_xs()
                                    .text_color(theme.on_accent)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _ev, _win, _cx| {
                                        this.apply_proxy();
                                    }))
                                    .child("Применить"),
                            ),
                    ),
            )
            .child(
                div()
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line_soft)
                    .text_xs()
                    .text_color(theme.dim)
                    .child(format!(
                        "Состояние сети: online={} | blocked={} | source={:?} | rate_limited={} ({}s) | in_flight={}",
                        self.net_health.online,
                        self.net_health.anilist_blocked,
                        self.net_health.active_source,
                        self.net_health.anilist_rate_limited,
                        self.net_health.retry_after_secs,
                        self.net_health.in_flight
                    )),
            )
    }
}
