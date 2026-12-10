use aniwatch_core::{CoreCommand, CoreEvent};
use aniwatch_types::video::WatchHistoryEntry;
use aniwatch_types::{CatalogSource, NetHealth, ThemeSkin};
use gpui::prelude::FluentBuilder;
use gpui::{
    AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    Window, actions, div, px,
};
use tokio::sync::broadcast::error::RecvError;

use crate::image_cache::L1ImageCache;
use crate::player::PlayerState;
use crate::runtime::CoreBridge;
use crate::theme::Theme;
use crate::views::calendar::CalendarView;
use crate::views::card::CardSelected;
use crate::views::catalog::CatalogView;
use crate::views::detail::{DetailBack, DetailView};
use crate::views::home::HomeView;
use crate::views::lists::ListsView;
use crate::views::settings::{SettingsView, ThemeSelected};

actions!(
    aniwatch,
    [
        ToggleTheme,
        NavHome,
        NavLists,
        NavStats,
        NavHistory,
        NavCatalog,
        NavSettings
    ]
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum NavSection {
    Home = 0,
    MyLists = 1,
    Stats = 2,
    History = 3,
    Catalog = 4,
    Settings = 5,
    Detail = 6,
}

impl NavSection {
    #[must_use]
    pub const fn title_ru(self) -> SharedString {
        match self {
            Self::Home => SharedString::new_static("Главная"),
            Self::MyLists => SharedString::new_static("Моё"),
            Self::Stats => SharedString::new_static("Статистика"),
            Self::History => SharedString::new_static("История"),
            Self::Catalog => SharedString::new_static("Поиск"),
            Self::Settings => SharedString::new_static("Настройки"),
            Self::Detail => SharedString::new_static("Тайтл"),
        }
    }

    #[must_use]
    pub const fn icon(self) -> SharedString {
        match self {
            Self::Home => SharedString::new_static("⌂"),
            Self::MyLists => SharedString::new_static("≡"),
            Self::Stats => SharedString::new_static("▥"),
            Self::History => SharedString::new_static("◷"),
            Self::Catalog => SharedString::new_static("⌕"),
            Self::Settings => SharedString::new_static("⚙"),
            Self::Detail => SharedString::new_static("◈"),
        }
    }

    const SIDEBAR: [Self; 6] = [
        Self::Home,
        Self::MyLists,
        Self::Stats,
        Self::History,
        Self::Catalog,
        Self::Settings,
    ];
}

/// Root desktop shell view: slim Animori icon rail, top header, and screen router.
pub struct ShellView {
    active_section: NavSection,
    previous_section: NavSection,
    theme_skin: ThemeSkin,
    theme: Theme,
    net_health: NetHealth,
    player_state: PlayerState,
    prefer_russian: bool,
    last_error: Option<SharedString>,
    watch_history: Vec<WatchHistoryEntry>,
    focus_handle: FocusHandle,
    bridge: CoreBridge,
    home_view: Entity<HomeView>,
    catalog_view: Entity<CatalogView>,
    lists_view: Entity<ListsView>,
    calendar_view: Entity<CalendarView>,
    detail_view: Entity<DetailView>,
    settings_view: Entity<SettingsView>,
    _event_pump: Task<()>,
    _player_pump: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl ShellView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let image_cache = cx.new(|_| L1ImageCache::with_defaults());
        let bridge = CoreBridge::start(image_cache).expect("start aniwatch-core bridge");
        let app_settings = bridge.core().get_settings().unwrap_or_default();
        let theme_skin = app_settings.theme_skin;
        let theme = Theme::for_skin(theme_skin);
        let prefer_russian = app_settings.prefer_russian_titles;

        let calendar_view = cx.new(|cx| CalendarView::new(bridge.clone(), theme, prefer_russian, cx));
        let home_view =
            cx.new(|cx| HomeView::new(bridge.clone(), theme, prefer_russian, calendar_view.clone(), cx));
        let catalog_view = cx.new(|cx| CatalogView::new(bridge.clone(), theme, cx));
        let lists_view = cx.new(|cx| ListsView::new(bridge.clone(), theme, prefer_russian, cx));
        let detail_view = cx.new(|cx| DetailView::new(bridge.clone(), theme, prefer_russian, cx));
        let settings_view = cx.new(|cx| SettingsView::new(bridge.clone(), theme_skin, theme, cx));

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe(&home_view, |this, _em, ev: &CardSelected, cx| {
            this.open_detail(ev.clone(), cx);
        }));
        subscriptions.push(cx.subscribe(&catalog_view, |this, _em, ev: &CardSelected, cx| {
            this.open_detail(ev.clone(), cx);
        }));
        subscriptions.push(cx.subscribe(&lists_view, |this, _em, ev: &CardSelected, cx| {
            this.open_detail(ev.clone(), cx);
        }));
        subscriptions.push(cx.subscribe(&calendar_view, |this, _em, ev: &CardSelected, cx| {
            this.open_detail(ev.clone(), cx);
        }));
        subscriptions.push(cx.subscribe(&detail_view, |this, _em, _: &DetailBack, cx| {
            this.active_section = this.previous_section;
            cx.notify();
        }));
        subscriptions.push(cx.subscribe(
            &settings_view,
            |this, _em, ev: &ThemeSelected, cx| {
                this.set_theme_skin(ev.0, cx);
            },
        ));

        let mut rx = bridge.subscribe();
        let event_pump = cx.spawn(async move |this, cx| {
            loop {
                match rx.recv().await {
                    Ok(event) => {
                        let res = this.update(cx, |shell, cx| {
                            shell.handle_core_event(event, cx);
                        });
                        if res.is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        tracing::warn!(skipped, "UI event pump lagged");
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        });

        let mut player_rx = bridge.subscribe_player();
        let player_pump = cx.spawn(async move |this, cx| {
            while player_rx.changed().await.is_ok() {
                let state = player_rx.borrow().clone();
                let res = this.update(cx, |shell, cx| {
                    shell.player_state = state;
                    cx.notify();
                });
                if res.is_err() {
                    break;
                }
            }
        });

        bridge.dispatch(CoreCommand::LoadHome);
        bridge.dispatch(CoreCommand::LoadAiringSchedule);

        Self {
            active_section: NavSection::Home,
            previous_section: NavSection::Home,
            theme_skin,
            theme,
            net_health: bridge.core().net_health(),
            player_state: PlayerState::Idle,
            prefer_russian,
            last_error: None,
            watch_history: Vec::new(),
            focus_handle: cx.focus_handle(),
            bridge,
            home_view,
            catalog_view,
            lists_view,
            calendar_view,
            detail_view,
            settings_view,
            _event_pump: event_pump,
            _player_pump: player_pump,
            _subscriptions: subscriptions,
        }
    }

    fn handle_core_event(&mut self, event: CoreEvent, cx: &mut Context<Self>) {
        match event {
            CoreEvent::HomeUpdated(snapshot) => {
                let mut notify_shell = self.last_error.take().is_some();
                if self.net_health != snapshot.net_health {
                    self.net_health = snapshot.net_health;
                    notify_shell = true;
                }
                if notify_shell {
                    cx.notify();
                }
                let prefer_russian = self.prefer_russian;
                if !snapshot.airing.is_empty() {
                    self.calendar_view.update(cx, |v, cx| {
                        v.set_airing(snapshot.airing.clone(), prefer_russian, cx);
                    });
                }
                self.home_view
                    .update(cx, |v, cx| v.apply_snapshot(&snapshot, prefer_russian, cx));
            }
            CoreEvent::SearchLoaded(results) => {
                if self.last_error.take().is_some() {
                    cx.notify();
                }
                let prefer_russian = self.prefer_russian;
                self.catalog_view
                    .update(cx, |v, cx| v.apply_results(&results, prefer_russian, cx));
            }
            CoreEvent::MediaLoaded(detail) => {
                if self.last_error.take().is_some() {
                    cx.notify();
                }
                self.detail_view
                    .update(cx, |v, cx| v.apply_detail(&detail, cx));
            }
            CoreEvent::CollectionUpdated(table) => {
                let prefer_russian = self.prefer_russian;
                self.lists_view
                    .update(cx, |v, cx| v.set_table(*table, prefer_russian, cx));
            }
            CoreEvent::AiringLoaded(table) => {
                let prefer_russian = self.prefer_russian;
                self.calendar_view
                    .update(cx, |v, cx| v.set_airing(*table, prefer_russian, cx));
            }
            CoreEvent::CacheCleared(stats) => {
                self.settings_view
                    .update(cx, |v, cx| v.set_blob_stats(stats, cx));
            }
            CoreEvent::SettingsUpdated(settings) => {
                let prefer_ru = settings.prefer_russian_titles;
                self.prefer_russian = prefer_ru;
                if self.theme_skin != settings.theme_skin {
                    self.apply_theme_skin(settings.theme_skin, cx);
                }
                self.home_view
                    .update(cx, |v, cx| v.set_prefer_russian(prefer_ru, cx));
                self.catalog_view
                    .update(cx, |v, cx| v.set_prefer_russian(prefer_ru, cx));
                self.lists_view
                    .update(cx, |v, cx| v.set_prefer_russian(prefer_ru, cx));
                self.calendar_view
                    .update(cx, |v, cx| v.set_prefer_russian(prefer_ru, cx));
                self.detail_view
                    .update(cx, |v, cx| v.set_prefer_russian(prefer_ru, cx));
                self.settings_view
                    .update(cx, |v, cx| v.set_settings(*settings, cx));
            }
            CoreEvent::VideoSourcesLoaded {
                media_id,
                translations,
                episodes,
            } => {
                self.detail_view.update(cx, |v, cx| {
                    v.apply_video_sources(media_id, &translations, *episodes, cx);
                });
            }
            CoreEvent::StreamResolved {
                media_id,
                episode,
                stream,
            } => {
                self.detail_view.update(cx, |v, cx| {
                    v.apply_resolved_stream(media_id, episode, &stream, cx);
                });
            }
            CoreEvent::DatasetSynced { .. } => {
                self.bridge.dispatch(CoreCommand::LoadHome);
            }
            CoreEvent::WatchHistoryLoaded(items) => {
                let list = items.to_vec();
                self.watch_history = list.clone();
                self.home_view
                    .update(cx, |v, cx| v.set_history(list, cx));
                if self.active_section == NavSection::History {
                    cx.notify();
                }
            }
            CoreEvent::ProxyDiagnostics(_diag) => {}
            CoreEvent::NetHealthChanged(health) => {
                if self.net_health != health {
                    self.net_health = health;
                    self.settings_view
                        .update(cx, |v, cx| v.set_net_health(health, cx));
                    cx.notify();
                }
            }
            CoreEvent::Error(msg) => {
                self.last_error = Some(SharedString::from(msg.as_str().to_owned()));
                cx.notify();
            }
            CoreEvent::ImageReady { .. } => {}
        }
    }

    fn open_detail(&mut self, req: CardSelected, cx: &mut Context<Self>) {
        if self.active_section != NavSection::Detail {
            self.previous_section = self.active_section;
        }
        self.active_section = NavSection::Detail;
        self.detail_view.update(cx, |v, cx| v.open_media(req, cx));
        cx.notify();
    }

    pub fn set_section(&mut self, section: NavSection, cx: &mut Context<Self>) {
        if self.active_section != section {
            if section != NavSection::Detail {
                self.previous_section = section;
            }
            self.active_section = section;
            match section {
                NavSection::Settings => {
                    if let Ok(stats) = self.bridge.core().blob_stats() {
                        self.settings_view
                            .update(cx, |v, cx| v.set_blob_stats(stats, cx));
                    }
                }
                NavSection::History => {
                    self.bridge.dispatch(CoreCommand::LoadWatchHistory);
                }
                _ => {}
            }
            cx.notify();
        }
    }

    fn apply_theme_skin(&mut self, skin: ThemeSkin, cx: &mut Context<Self>) {
        self.theme_skin = skin;
        self.theme = Theme::for_skin(skin);
        let theme = self.theme;
        self.home_view.update(cx, |v, cx| v.set_theme(theme, cx));
        self.catalog_view.update(cx, |v, cx| v.set_theme(theme, cx));
        self.lists_view.update(cx, |v, cx| v.set_theme(theme, cx));
        self.calendar_view.update(cx, |v, cx| v.set_theme(theme, cx));
        self.detail_view.update(cx, |v, cx| v.set_theme(theme, cx));
        self.settings_view
            .update(cx, |v, cx| v.set_theme(skin, theme, cx));
        cx.notify();
    }

    pub fn set_theme_skin(&mut self, skin: ThemeSkin, cx: &mut Context<Self>) {
        if self.theme_skin == skin {
            return;
        }
        self.apply_theme_skin(skin, cx);
        let mut settings = self.bridge.core().get_settings().unwrap_or_default();
        settings.theme_skin = skin;
        self.bridge
            .dispatch(CoreCommand::UpdateSettings(Box::new(settings)));
    }

    pub fn cycle_theme_skin(&mut self, cx: &mut Context<Self>) {
        let next = match self.theme_skin {
            ThemeSkin::Dark => ThemeSkin::Light,
            ThemeSkin::Light => ThemeSkin::Amoled,
            ThemeSkin::Amoled => ThemeSkin::Dark,
        };
        self.set_theme_skin(next, cx);
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let active = self.active_section;

        let nav_items = NavSection::SIDEBAR.into_iter().map(|section| {
            let is_active = section == active;
            div()
                .id(("nav", section as usize))
                .w_full()
                .py(px(8.0))
                .px(px(4.0))
                .rounded(px(12.0))
                .cursor_pointer()
                .bg(if is_active {
                    theme.accent_soft
                } else {
                    theme.glass
                })
                .border_1()
                .border_color(if is_active {
                    theme.accent
                } else {
                    theme.glass
                })
                .flex()
                .flex_col()
                .items_center()
                .gap(px(2.0))
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.set_section(section, cx);
                }))
                .child(
                    div()
                        .text_sm()
                        .text_color(if is_active { theme.accent } else { theme.dim })
                        .child(section.icon()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(if is_active { theme.text } else { theme.faint })
                        .child(section.title_ru()),
                )
        });

        div()
            .w(px(76.0))
            .h_full()
            .bg(theme.glass)
            .border_r_1()
            .border_color(theme.line_soft)
            .px(px(6.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.0))
            .child(
                div()
                    .w(px(42.0))
                    .h(px(42.0))
                    .rounded(px(999.0))
                    .bg(theme.panel_2)
                    .border_1()
                    .border_color(theme.sakura)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_base()
                    .text_color(theme.sakura)
                    .child("🌸"),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(nav_items),
            )
    }

    fn render_topbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let (dot_color, net_label) = if !self.net_health.online {
            (theme.bad, SharedString::new_static("Офлайн"))
        } else if self.net_health.anilist_rate_limited {
            (
                theme.warn,
                SharedString::from(format!("429 ({}s)", self.net_health.retry_after_secs)),
            )
        } else if self.net_health.active_source == CatalogSource::Shikimori
            || self.net_health.anilist_blocked
        {
            (theme.good, SharedString::new_static("Shikimori"))
        } else {
            (theme.good, SharedString::new_static("Online"))
        };

        let skin_buttons = [
            (ThemeSkin::Dark, "◐"),
            (ThemeSkin::Light, "☀"),
            (ThemeSkin::Amoled, "⬤"),
        ]
        .into_iter()
        .enumerate()
        .map(|(idx, (skin, icon))| {
            let active = self.theme_skin == skin;
            div()
                .id(("hdr-skin", idx))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(999.0))
                .cursor_pointer()
                .bg(if active {
                    theme.accent_soft
                } else {
                    theme.panel
                })
                .text_xs()
                .text_color(if active { theme.text } else { theme.dim })
                .on_click(cx.listener(move |this, _ev, _win, cx| {
                    this.set_theme_skin(skin, cx);
                }))
                .child(icon)
        });

        div()
            .h(px(56.0))
            .w_full()
            .px(px(18.0))
            .bg(theme.bg_2)
            .border_b_1()
            .border_color(theme.line_soft)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .when(self.active_section == NavSection::Detail, |el| {
                        el.child(
                            div()
                                .id("hdr-back")
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(999.0))
                                .bg(theme.panel)
                                .border_1()
                                .border_color(theme.line_soft)
                                .text_xs()
                                .text_color(theme.text)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _ev, _win, cx| {
                                    this.active_section = this.previous_section;
                                    cx.notify();
                                }))
                                .child("‹ Назад"),
                        )
                    })
                    .child(
                        div()
                            .text_base()
                            .text_color(theme.text)
                            .child(self.active_section.title_ru()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .when_some(self.last_error.clone(), |el, err| {
                        el.child(
                            div()
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(999.0))
                                .bg(theme.panel)
                                .text_xs()
                                .text_color(theme.bad)
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(999.0))
                            .bg(theme.panel)
                            .border_1()
                            .border_color(theme.line_soft)
                            .child(div().w(px(7.0)).h(px(7.0)).rounded(px(999.0)).bg(dot_color))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.dim)
                                    .child(net_label),
                            )
                            .when(self.net_health.in_flight > 0, |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.faint)
                                        .child(format!("({})", self.net_health.in_flight)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .p(px(2.0))
                            .rounded(px(999.0))
                            .bg(theme.panel)
                            .border_1()
                            .border_color(theme.line_soft)
                            .children(skin_buttons),
                    )
                    .child(
                        div()
                            .id("hdr-refresh")
                            .w(px(30.0))
                            .h(px(30.0))
                            .rounded(px(999.0))
                            .bg(theme.panel)
                            .border_1()
                            .border_color(theme.line_soft)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_sm()
                            .text_color(theme.text)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _ev, _win, _cx| {
                                this.bridge.dispatch(CoreCommand::RefreshHome);
                                this.bridge.dispatch(CoreCommand::LoadAiringSchedule);
                            }))
                            .child("↻"),
                    ),
            )
    }

    fn render_now_playing(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theme = self.theme;
        let (status_badge, detail_text) = match &self.player_state {
            PlayerState::Idle => return None,
            PlayerState::Launching => (
                SharedString::new_static("Запуск MPV"),
                SharedString::new_static("Сейчас играет: запуск плеера..."),
            ),
            PlayerState::Playing {
                title,
                episode,
                position_sec,
                duration_sec,
            } => (
                SharedString::new_static("Играет"),
                SharedString::from(format!(
                    "Сейчас играет: {title} • Серия {episode}  ({:02}:{:02} / {:02}:{:02})",
                    position_sec / 60,
                    position_sec % 60,
                    duration_sec / 60,
                    duration_sec % 60,
                )),
            ),
            PlayerState::Paused {
                title,
                episode,
                position_sec,
                duration_sec,
            } => (
                SharedString::new_static("Пауза"),
                SharedString::from(format!(
                    "Сейчас играет: {title} • Серия {episode}  ({:02}:{:02} / {:02}:{:02})",
                    position_sec / 60,
                    position_sec % 60,
                    duration_sec / 60,
                    duration_sec % 60,
                )),
            ),
            PlayerState::Error(err) => (
                SharedString::new_static("Ошибка MPV"),
                SharedString::from(format!("MPV: {err}")),
            ),
        };

        Some(
            div()
                .h(px(40.0))
                .w_full()
                .px(px(16.0))
                .bg(theme.panel)
                .border_t_1()
                .border_color(theme.line_soft)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded(px(999.0))
                                .bg(theme.accent_soft)
                                .text_xs()
                                .text_color(theme.text)
                                .child(status_badge),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.text)
                                .truncate()
                                .child(detail_text),
                        ),
                )
                .child(
                    div()
                        .id("now-playing-stop")
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(999.0))
                        .bg(theme.bg)
                        .border_1()
                        .border_color(theme.line_soft)
                        .text_xs()
                        .text_color(theme.bad)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _ev, _win, _cx| {
                            this.bridge.stop_player();
                        }))
                        .child("Стоп"),
                ),
        )
    }

    fn render_stats_stub(&self) -> impl IntoElement {
        let theme = self.theme;
        div()
            .size_full()
            .p(px(24.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_base()
                    .text_color(theme.text)
                    .child("Статистика просмотров"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.dim)
                    .child("Сводка по часам, оценкам и жанрам будет добавлена на следующем этапе."),
            )
    }

    fn render_history_stub(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        if self.watch_history.is_empty() {
            return div()
                .size_full()
                .p(px(24.0))
                .text_sm()
                .text_color(theme.faint)
                .child("История просмотров пока пуста.");
        }

        let prefer_ru = self.prefer_russian;
        let rows = self.watch_history.iter().take(25).map(|item| {
            let media_id = item.media_id;
            let id_usize = usize::try_from(media_id.get()).unwrap_or(0);
            let title = if prefer_ru {
                item.russian_title
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(item.title.as_str())
            } else {
                item.title.as_str()
            };
            let raw_title = item.title.clone();
            let thumb_url = item.thumb_url.clone();
            div()
                .id(("hist-item", id_usize))
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(12.0))
                .bg(theme.panel)
                .border_1()
                .border_color(theme.line_soft)
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .on_click(cx.listener(move |this, _ev, _win, cx| {
                    this.open_detail(
                        CardSelected {
                            media_id,
                            mal_id: None,
                            title: raw_title.clone(),
                            cover_url: thumb_url.clone(),
                        },
                        cx,
                    );
                }))
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.text)
                        .child(SharedString::from(title.to_owned())),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.dim)
                        .child(format!("Серия {}", item.episode.get())),
                )
        });

        div()
            .size_full()
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(rows)
    }

    fn render_content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        match self.active_section {
            NavSection::Home => self.home_view.clone().into_any_element(),
            NavSection::MyLists => self.lists_view.clone().into_any_element(),
            NavSection::Stats => self.render_stats_stub().into_any_element(),
            NavSection::History => self.render_history_stub(cx).into_any_element(),
            NavSection::Catalog => self.catalog_view.clone().into_any_element(),
            NavSection::Settings => self.settings_view.clone().into_any_element(),
            NavSection::Detail => self.detail_view.clone().into_any_element(),
        }
    }
}

impl Focusable for ShellView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ShellView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        div()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &ToggleTheme, _window, cx| {
                this.cycle_theme_skin(cx);
            }))
            .on_action(cx.listener(|this, _: &NavHome, _window, cx| {
                this.set_section(NavSection::Home, cx);
            }))
            .on_action(cx.listener(|this, _: &NavLists, _window, cx| {
                this.set_section(NavSection::MyLists, cx);
            }))
            .on_action(cx.listener(|this, _: &NavStats, _window, cx| {
                this.set_section(NavSection::Stats, cx);
            }))
            .on_action(cx.listener(|this, _: &NavHistory, _window, cx| {
                this.set_section(NavSection::History, cx);
            }))
            .on_action(cx.listener(|this, _: &NavCatalog, _window, cx| {
                this.set_section(NavSection::Catalog, cx);
            }))
            .on_action(cx.listener(|this, _: &NavSettings, _window, cx| {
                this.set_section(NavSection::Settings, cx);
            }))
            .size_full()
            .bg(theme.bg)
            .flex()
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_topbar(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .child(self.render_content(cx)),
                    )
                    .when_some(self.render_now_playing(cx), |el, bar| el.child(bar)),
            )
    }
}
