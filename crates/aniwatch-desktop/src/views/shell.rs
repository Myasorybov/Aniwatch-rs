use aniwatch_core::{CoreCommand, CoreEvent};
use aniwatch_types::NetHealth;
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
use crate::theme::{Theme, ThemeMode};
use crate::views::calendar::CalendarView;
use crate::views::card::CardSelected;
use crate::views::catalog::CatalogView;
use crate::views::detail::{DetailBack, DetailView};
use crate::views::home::HomeView;
use crate::views::lists::ListsView;
use crate::views::settings::{SettingsView, ToggleThemeRequested};

actions!(
    aniwatch,
    [
        ToggleTheme,
        NavHome,
        NavCatalog,
        NavLists,
        NavCalendar,
        NavSettings
    ]
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum NavSection {
    Home = 0,
    Catalog = 1,
    MyLists = 2,
    Calendar = 3,
    Settings = 4,
    Detail = 5,
}

impl NavSection {
    #[must_use]
    pub const fn label(self) -> SharedString {
        match self {
            Self::Home => SharedString::new_static("Home"),
            Self::Catalog => SharedString::new_static("Catalog"),
            Self::MyLists => SharedString::new_static("My Lists"),
            Self::Calendar => SharedString::new_static("Calendar"),
            Self::Settings => SharedString::new_static("Settings"),
            Self::Detail => SharedString::new_static("Detail"),
        }
    }

    const SIDEBAR: [Self; 5] = [
        Self::Home,
        Self::Catalog,
        Self::MyLists,
        Self::Calendar,
        Self::Settings,
    ];
}

/// Root desktop shell view: sidebar navigation, top NetHealth bar, and screen router.
pub struct ShellView {
    active_section: NavSection,
    previous_section: NavSection,
    theme_mode: ThemeMode,
    theme: Theme,
    net_health: NetHealth,
    player_state: PlayerState,
    prefer_russian: bool,
    last_error: Option<SharedString>,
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
        let theme_mode = ThemeMode::Dark;
        let theme = Theme::dark();

        let prefer_russian = bridge
            .core()
            .get_settings()
            .map(|s| s.prefer_russian_titles)
            .unwrap_or(true);

        let home_view = cx.new(|cx| HomeView::new(bridge.clone(), theme, cx));
        let catalog_view = cx.new(|cx| CatalogView::new(bridge.clone(), theme, cx));
        let lists_view = cx.new(|cx| ListsView::new(bridge.clone(), theme, prefer_russian, cx));
        let calendar_view = cx.new(|cx| CalendarView::new(bridge.clone(), theme, prefer_russian, cx));
        let detail_view = cx.new(|cx| DetailView::new(bridge.clone(), theme, prefer_russian, cx));
        let settings_view = cx.new(|cx| SettingsView::new(bridge.clone(), theme_mode, theme, cx));

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe(&home_view, |this, _em, ev: &CardSelected, cx| {
            this.open_detail(ev.0, cx);
        }));
        subscriptions.push(cx.subscribe(&catalog_view, |this, _em, ev: &CardSelected, cx| {
            this.open_detail(ev.0, cx);
        }));
        subscriptions.push(cx.subscribe(&lists_view, |this, _em, ev: &CardSelected, cx| {
            this.open_detail(ev.0, cx);
        }));
        subscriptions.push(cx.subscribe(&calendar_view, |this, _em, ev: &CardSelected, cx| {
            this.open_detail(ev.0, cx);
        }));
        subscriptions.push(cx.subscribe(&detail_view, |this, _em, _: &DetailBack, cx| {
            this.active_section = this.previous_section;
            cx.notify();
        }));
        subscriptions.push(cx.subscribe(
            &settings_view,
            |this, _em, _: &ToggleThemeRequested, cx| {
                this.toggle_theme(cx);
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
            theme_mode,
            theme,
            net_health: bridge.core().net_health(),
            player_state: PlayerState::Idle,
            prefer_russian,
            last_error: None,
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
                        v.set_airing(snapshot.airing.clone(), prefer_russian, cx)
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

    fn open_detail(&mut self, media_id: aniwatch_types::MediaId, cx: &mut Context<Self>) {
        if self.active_section != NavSection::Detail {
            self.previous_section = self.active_section;
        }
        self.active_section = NavSection::Detail;
        self.detail_view
            .update(cx, |v, cx| v.open_media(media_id, cx));
        cx.notify();
    }

    pub fn set_section(&mut self, section: NavSection, cx: &mut Context<Self>) {
        if self.active_section != section {
            if section != NavSection::Detail {
                self.previous_section = section;
            }
            self.active_section = section;
            if section == NavSection::Settings {
                if let Ok(stats) = self.bridge.core().blob_stats() {
                    self.settings_view
                        .update(cx, |v, cx| v.set_blob_stats(stats, cx));
                }
            }
            cx.notify();
        }
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.theme_mode = self.theme_mode.toggle();
        self.theme = Theme::for_mode(self.theme_mode);
        let theme = self.theme;
        let mode = self.theme_mode;
        self.home_view.update(cx, |v, cx| v.set_theme(theme, cx));
        self.catalog_view.update(cx, |v, cx| v.set_theme(theme, cx));
        self.lists_view.update(cx, |v, cx| v.set_theme(theme, cx));
        self.calendar_view.update(cx, |v, cx| v.set_theme(theme, cx));
        self.detail_view.update(cx, |v, cx| v.set_theme(theme, cx));
        self.settings_view
            .update(cx, |v, cx| v.set_theme(mode, theme, cx));
        cx.notify();
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let active = self.active_section;

        let nav_items = NavSection::SIDEBAR.into_iter().map(|section| {
            let is_active = section == active;
            div()
                .id(("nav", section as usize))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .bg(if is_active {
                    theme.accent_muted
                } else {
                    theme.bg_sidebar
                })
                .text_color(if is_active {
                    theme.text_primary
                } else {
                    theme.text_secondary
                })
                .text_sm()
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.set_section(section, cx);
                }))
                .child(section.label())
        });

        let theme_label = match self.theme_mode {
            ThemeMode::Dark => SharedString::new_static("Theme: Dark"),
            ThemeMode::Light => SharedString::new_static("Theme: Light"),
        };

        div()
            .w(px(210.0))
            .h_full()
            .bg(theme.bg_sidebar)
            .border_r_1()
            .border_color(theme.border)
            .p(px(12.0))
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .px(px(12.0))
                            .py(px(8.0))
                            .text_base()
                            .text_color(theme.text_primary)
                            .child("Aniwatch"),
                    )
                    .children(nav_items),
            )
            .child(
                div()
                    .id("theme-toggle")
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(6.0))
                    .bg(theme.bg_surface)
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.text_secondary)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.toggle_theme(cx);
                    }))
                    .child(theme_label),
            )
    }

    fn render_topbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let (dot_color, net_label) = if !self.net_health.online {
            (theme.status_offline, SharedString::new_static("Offline"))
        } else if self.net_health.anilist_rate_limited {
            (
                theme.status_warn,
                SharedString::from(format!("429 ({}s)", self.net_health.retry_after_secs)),
            )
        } else {
            (theme.status_online, SharedString::new_static("Online"))
        };

        div()
            .h(px(52.0))
            .w_full()
            .px(px(16.0))
            .bg(theme.bg_surface)
            .border_b_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .id("topbar-search-shortcut")
                    .flex_1()
                    .max_w(px(460.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(theme.bg_app)
                    .border_1()
                    .border_color(theme.border)
                    .text_sm()
                    .text_color(theme.text_muted)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _ev, _win, cx| {
                        this.set_section(NavSection::Catalog, cx);
                    }))
                    .child("Search anime in Catalog..."),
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
                                .rounded(px(4.0))
                                .bg(theme.bg_app)
                                .text_xs()
                                .text_color(theme.status_offline)
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(999.0))
                            .bg(theme.bg_app)
                            .border_1()
                            .border_color(theme.border)
                            .child(div().w(px(8.0)).h(px(8.0)).rounded(px(999.0)).bg(dot_color))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.text_secondary)
                                    .child(net_label),
                            )
                            .when(self.net_health.in_flight > 0, |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.text_muted)
                                        .child(format!("({})", self.net_health.in_flight)),
                                )
                            }),
                    ),
            )
    }

    fn render_now_playing(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theme = self.theme;
        let (status_badge, detail_text) = match &self.player_state {
            PlayerState::Idle => return None,
            PlayerState::Launching => (
                SharedString::new_static("Launching MPV"),
                SharedString::new_static("Сейчас играет: запуск плеера..."),
            ),
            PlayerState::Playing {
                title,
                episode,
                position_sec,
                duration_sec,
            } => (
                SharedString::new_static("Playing"),
                SharedString::from(format!(
                    "Сейчас играет: {title} • Ep {episode}  ({:02}:{:02} / {:02}:{:02})",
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
                SharedString::new_static("Paused"),
                SharedString::from(format!(
                    "Сейчас играет: {title} • Ep {episode}  ({:02}:{:02} / {:02}:{:02})",
                    position_sec / 60,
                    position_sec % 60,
                    duration_sec / 60,
                    duration_sec % 60,
                )),
            ),
            PlayerState::Error(err) => (
                SharedString::new_static("Player Error"),
                SharedString::from(format!("MPV: {err}")),
            ),
        };

        Some(
            div()
                .h(px(40.0))
                .w_full()
                .px(px(16.0))
                .bg(theme.bg_surface)
                .border_t_1()
                .border_color(theme.border)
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
                                .rounded(px(4.0))
                                .bg(theme.accent_muted)
                                .text_xs()
                                .text_color(theme.text_primary)
                                .child(status_badge),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(detail_text),
                        ),
                )
                .child(
                    div()
                        .id("now-playing-stop")
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(4.0))
                        .bg(theme.bg_app)
                        .border_1()
                        .border_color(theme.border)
                        .text_xs()
                        .text_color(theme.status_offline)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _ev, _win, _cx| {
                            this.bridge.stop_player();
                        }))
                        .child("Stop"),
                ),
        )
    }

    fn render_content(&self) -> impl IntoElement {
        match self.active_section {
            NavSection::Home => self.home_view.clone().into_any_element(),
            NavSection::Catalog => self.catalog_view.clone().into_any_element(),
            NavSection::MyLists => self.lists_view.clone().into_any_element(),
            NavSection::Calendar => self.calendar_view.clone().into_any_element(),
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
                this.toggle_theme(cx);
            }))
            .on_action(cx.listener(|this, _: &NavHome, _window, cx| {
                this.set_section(NavSection::Home, cx);
            }))
            .on_action(cx.listener(|this, _: &NavCatalog, _window, cx| {
                this.set_section(NavSection::Catalog, cx);
            }))
            .on_action(cx.listener(|this, _: &NavLists, _window, cx| {
                this.set_section(NavSection::MyLists, cx);
            }))
            .on_action(cx.listener(|this, _: &NavCalendar, _window, cx| {
                this.set_section(NavSection::Calendar, cx);
            }))
            .on_action(cx.listener(|this, _: &NavSettings, _window, cx| {
                this.set_section(NavSection::Settings, cx);
            }))
            .size_full()
            .bg(theme.bg_app)
            .flex()
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex_1()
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
                            .child(self.render_content()),
                    )
                    .when_some(self.render_now_playing(cx), |el, bar| el.child(bar)),
            )
    }
}
