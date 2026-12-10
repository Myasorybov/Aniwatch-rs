use aniwatch_core::CoreCommand;
use aniwatch_net::{ProxyMode as NetProxyMode, ProxySettings};
use aniwatch_store::{BlobStats, StoredProxyMode};
use aniwatch_types::{AppSettings, CatalogSource, NetHealth, ProxyDiagnostics, ThemeSkin};
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::runtime::CoreBridge;
use crate::theme::Theme;
use crate::upscaler::UpscalerStatus;

#[derive(Clone, Copy, Debug)]
pub struct ThemeSelected(pub ThemeSkin);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProxyMode {
    None,
    System,
    Http,
    Socks5,
}

/// Exact Animori 3-Column Settings screen (`settings.png`) with Proxy Diagnostics.
pub struct SettingsView {
    bridge: CoreBridge,
    theme_skin: ThemeSkin,
    theme: Theme,
    settings: AppSettings,
    blob_stats: BlobStats,
    collection_count: usize,
    net_health: NetHealth,
    proxy_mode: ProxyMode,
    proxy_url: String,
    proxy_url_display: SharedString,
    diagnostics: Option<ProxyDiagnostics>,
    testing_proxy: bool,
    focus_handle: FocusHandle,
}

impl EventEmitter<ThemeSelected> for SettingsView {}

impl SettingsView {
    pub fn new(
        bridge: CoreBridge,
        theme_skin: ThemeSkin,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = bridge.core().get_settings().unwrap_or_default();
        let blob_stats = bridge.core().blob_stats().unwrap_or(BlobStats {
            count: 0,
            total_bytes: 0,
            max_bytes: 0,
        });
        let collection_count = bridge.core().list_collection().map_or(0, |v| v.len());
        let net_health = bridge.core().net_health();
        let stored_proxy = bridge.core().get_proxy_config().ok();
        let (proxy_mode, proxy_url) = match stored_proxy {
            Some(cfg) => {
                let m = match cfg.mode {
                    StoredProxyMode::None => ProxyMode::None,
                    StoredProxyMode::System => ProxyMode::System,
                    StoredProxyMode::Http => ProxyMode::Http,
                    StoredProxyMode::Socks5 => ProxyMode::Socks5,
                };
                let u = if cfg.url.is_empty() {
                    "http://127.0.0.1:8080".to_owned()
                } else {
                    cfg.url.to_string()
                };
                (m, u)
            }
            None => (ProxyMode::None, "http://127.0.0.1:8080".to_owned()),
        };

        Self {
            bridge,
            theme_skin,
            theme,
            settings,
            blob_stats,
            collection_count,
            net_health,
            proxy_mode,
            proxy_url_display: SharedString::from(proxy_url.clone()),
            proxy_url,
            diagnostics: None,
            testing_proxy: false,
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

    pub fn set_collection_count(&mut self, count: usize, cx: &mut Context<Self>) {
        self.collection_count = count;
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

    pub fn set_diagnostics(&mut self, diag: ProxyDiagnostics, cx: &mut Context<Self>) {
        self.testing_proxy = false;
        self.diagnostics = Some(diag);
        cx.notify();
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

    fn toggle_ncnn_upscale(&mut self, cx: &mut Context<Self>) {
        self.settings.enable_ncnn_upscale = !self.settings.enable_ncnn_upscale;
        self.bridge.clear_l1_cache(cx);
        self.bridge
            .dispatch(CoreCommand::UpdateSettings(Box::new(self.settings)));
        cx.notify();
    }

    fn set_catalog_source(&mut self, source: CatalogSource, cx: &mut Context<Self>) {
        if self.settings.catalog_source != source {
            self.settings.catalog_source = source;
            self.bridge
                .dispatch(CoreCommand::UpdateSettings(Box::new(self.settings)));
            self.bridge.dispatch(CoreCommand::RefreshHome);
            cx.notify();
        }
    }

    fn apply_proxy(&self) {
        let proxy = match self.proxy_mode {
            ProxyMode::None => ProxySettings::none(),
            ProxyMode::System => ProxySettings {
                mode: NetProxyMode::System,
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

        let skin_cards = [
            (ThemeSkin::Dark, "◐ Тёмная"),
            (ThemeSkin::Light, "☀ Светлая"),
            (ThemeSkin::Amoled, "⬤ AMOLED"),
        ]
        .into_iter()
        .enumerate()
        .map(|(idx, (skin, label))| {
            let active = self.theme_skin == skin;
            div()
                .id(("set-skin", idx))
                .flex_1()
                .py(px(10.0))
                .px(px(8.0))
                .rounded(px(12.0))
                .bg(if active {
                    theme.accent_soft
                } else {
                    theme.panel_2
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
        });

        let source_pills = [
            (CatalogSource::Auto, "Авто"),
            (CatalogSource::Shikimori, "Shikimori"),
            (CatalogSource::AniList, "AniList"),
        ]
        .into_iter()
        .enumerate()
        .map(|(idx, (src, label))| {
            let active = self.settings.catalog_source == src;
            div()
                .id(("set-src", idx))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(999.0))
                .bg(if active {
                    theme.accent_soft
                } else {
                    theme.panel_2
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
                .on_click(cx.listener(move |this, _ev, _win, cx| {
                    this.set_catalog_source(src, cx);
                }))
                .child(label)
        });

        let proxy_modes = [
            (ProxyMode::None, "Выкл"),
            (ProxyMode::System, "Системный"),
            (ProxyMode::Http, "HTTP"),
            (ProxyMode::Socks5, "SOCKS5"),
        ]
        .into_iter()
        .enumerate()
        .map(|(idx, (mode, label))| {
            let active = self.proxy_mode == mode;
            div()
                .id(("proxy-mode", idx))
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(999.0))
                .cursor_pointer()
                .bg(if active {
                    theme.accent_soft
                } else {
                    theme.panel_2
                })
                .border_1()
                .border_color(if active {
                    theme.accent
                } else {
                    theme.line_soft
                })
                .text_xs()
                .text_color(theme.text)
                .on_click(cx.listener(move |this, _ev, _win, cx| {
                    this.proxy_mode = mode;
                    cx.notify();
                }))
                .child(label)
        });

        // Column 1: Оформление + Прокси
        let col_1 = div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .p(px(16.0))
                    .rounded(px(18.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(div().text_sm().text_color(theme.text).child("Оформление"))
                    .child(div().flex().gap(px(8.0)).children(skin_cards))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.dim)
                                    .child("Русские названия (animori-data)"),
                            )
                            .child(
                                div()
                                    .id("settings-ru-titles")
                                    .px(px(10.0))
                                    .py(px(4.0))
                                    .rounded(px(999.0))
                                    .bg(theme.accent_soft)
                                    .text_xs()
                                    .text_color(theme.text)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _ev, _win, cx| {
                                        this.toggle_russian_titles(cx);
                                    }))
                                    .child(if self.settings.prefer_russian_titles {
                                        "ВКЛ"
                                    } else {
                                        "ВЫКЛ"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.dim)
                                    .child("Экономия трафика (2 потока)"),
                            )
                            .child(
                                div()
                                    .id("settings-low-bw")
                                    .px(px(10.0))
                                    .py(px(4.0))
                                    .rounded(px(999.0))
                                    .bg(theme.accent_soft)
                                    .text_xs()
                                    .text_color(theme.text)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _ev, _win, cx| {
                                        this.toggle_low_bandwidth(cx);
                                    }))
                                    .child(if low_bw { "ВКЛ" } else { "ВЫКЛ" }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.dim)
                                            .child("Апскейлинг обложек 2× (NCNN)"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.faint)
                                            .child(match self.bridge.upscaler_status() {
                                                UpscalerStatus::Vulkan => "Vulkan GPU",
                                                UpscalerStatus::Cpu => "CPU",
                                                UpscalerStatus::Unavailable => "Модель не найдена",
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .id("settings-ncnn-upscale")
                                    .px(px(10.0))
                                    .py(px(4.0))
                                    .rounded(px(999.0))
                                    .bg(theme.accent_soft)
                                    .text_xs()
                                    .text_color(theme.text)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _ev, _win, cx| {
                                        this.toggle_ncnn_upscale(cx);
                                    }))
                                    .child(if self.settings.enable_ncnn_upscale {
                                        "ВКЛ"
                                    } else {
                                        "ВЫКЛ"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.dim)
                                    .child("Источник каталога"),
                            )
                            .child(div().flex().gap(px(6.0)).children(source_pills)),
                    ),
            )
            .child(
                div()
                    .p(px(16.0))
                    .rounded(px(18.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().text_sm().text_color(theme.text).child("Прокси"))
                    .child(div().flex().flex_wrap().gap(px(6.0)).children(proxy_modes))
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
                            .w_full()
                            .px(px(12.0))
                            .py(px(7.0))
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
                            .flex()
                            .gap(px(8.0))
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
                            )
                            .child(
                                div()
                                    .id("proxy-test-btn")
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(999.0))
                                    .bg(theme.panel_2)
                                    .border_1()
                                    .border_color(theme.line_soft)
                                    .text_xs()
                                    .text_color(theme.text)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _ev, _win, cx| {
                                        this.testing_proxy = true;
                                        this.bridge.dispatch(CoreCommand::TestProxy);
                                        cx.notify();
                                    }))
                                    .child(if self.testing_proxy {
                                        "Проверка..."
                                    } else {
                                        "Проверить сейчас"
                                    }),
                            ),
                    )
                    .when_some(self.diagnostics.as_ref(), |el, diag| {
                        let probe_rows = diag.probes.iter().map(|p| {
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .child(
                                    div()
                                        .text_color(if p.ok { theme.good } else { theme.bad })
                                        .child(SharedString::from(format!(
                                            "{} {}",
                                            if p.ok { "✓" } else { "✗" },
                                            p.name
                                        ))),
                                )
                                .child(
                                    div()
                                        .text_color(theme.dim)
                                        .child(format!("{} ms · {}", p.latency_ms, p.detail)),
                                )
                        });
                        el.child(
                            div()
                                .pt(px(4.0))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .children(probe_rows),
                        )
                    }),
            );

        // Column 2: Данные + О программе
        let col_2 = div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .p(px(16.0))
                    .rounded(px(18.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().text_sm().text_color(theme.text).child("Данные"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.dim)
                            .child(format!("Записей в списке: {}", self.collection_count)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.dim)
                            .child(format!("Постеров сохранено: {}", self.blob_stats.count)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.dim)
                            .child(format!("Занято на диске: {cache_mib:.2} MiB")),
                    )
                    .child(
                        div()
                            .pt(px(4.0))
                            .flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("settings-clear-cache")
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(999.0))
                                    .bg(theme.panel_2)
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
                            )
                            .child(
                                div()
                                    .id("settings-sync-dataset")
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(999.0))
                                    .bg(theme.accent_soft)
                                    .text_xs()
                                    .text_color(theme.text)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _ev, _win, _cx| {
                                        this.bridge.dispatch(CoreCommand::SyncDataset);
                                    }))
                                    .child("Обновить датасет названий"),
                            ),
                    ),
            )
            .child(
                div()
                    .p(px(16.0))
                    .rounded(px(18.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().text_sm().text_color(theme.text).child("О программе"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.dim)
                            .child("Aniwatch-rs v0.1.0"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.faint)
                            .child("Стек: Rust + GPUI 0.2.2 + SQLite WAL + animori-data"),
                    ),
            );

        // Column 3: Сеть и доступность
        let active_src_label = match self.net_health.active_source {
            CatalogSource::Auto => "Авто",
            CatalogSource::AniList => "AniList",
            CatalogSource::Shikimori => "Shikimori",
        };
        let col_3 = div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .p(px(16.0))
                    .rounded(px(18.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.text)
                            .child("Сеть и доступность"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if self.net_health.online {
                                theme.good
                            } else {
                                theme.bad
                            })
                            .child(if self.net_health.online {
                                "Интернет: подключено"
                            } else {
                                "Интернет: офлайн"
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if self.net_health.anilist_blocked {
                                theme.warn
                            } else {
                                theme.dim
                            })
                            .child(if self.net_health.anilist_blocked {
                                "AniList: заблокирован / таймаут (активен фоллбэк)"
                            } else {
                                "AniList: доступен"
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.dim)
                            .child(format!("Активный источник: {active_src_label}")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.dim)
                            .child(format!(
                                "Лимит 429: {} ({}s) · Активных запросов: {}",
                                if self.net_health.anilist_rate_limited {
                                    "да"
                                } else {
                                    "нет"
                                },
                                self.net_health.retry_after_secs,
                                self.net_health.in_flight
                            )),
                    )
                    .child(
                        div()
                            .id("settings-reset-cb")
                            .mt(px(4.0))
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded(px(999.0))
                            .bg(theme.panel_2)
                            .border_1()
                            .border_color(theme.line_soft)
                            .text_xs()
                            .text_color(theme.text)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _ev, _win, _cx| {
                                this.bridge
                                    .dispatch(CoreCommand::ResetAniListCircuitBreaker);
                            }))
                            .child("Сбросить блокировку AniList"),
                    ),
            );

        div()
            .size_full()
            .min_h_0()
            .p(px(18.0))
            .flex()
            .gap(px(14.0))
            .overflow_hidden()
            .child(col_1)
            .child(col_2)
            .child(col_3)
    }
}
