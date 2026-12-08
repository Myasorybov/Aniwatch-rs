use aniwatch_types::{MediaCard, NetHealth, ViewportRange};
use gpui::prelude::FluentBuilder;
use gpui::{
    AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, UniformListScrollHandle,
    Window, actions, div, px, uniform_list,
};

use crate::image_cache::L1ImageCache;
use crate::theme::{Theme, ThemeMode};
use crate::views::card::MediaCardView;

const GRID_COLUMNS: usize = 4;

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
        }
    }

    const ALL: [Self; 5] = [
        Self::Home,
        Self::Catalog,
        Self::MyLists,
        Self::Calendar,
        Self::Settings,
    ];
}

/// Root desktop shell view: sidebar navigation, top search + net health bar,
/// and virtualized content area.
pub struct ShellView {
    active_section: NavSection,
    theme_mode: ThemeMode,
    theme: Theme,
    search_query: SharedString,
    net_health: NetHealth,
    focus_handle: FocusHandle,
    cards: Vec<Entity<MediaCardView>>,
    scroll_handle: UniformListScrollHandle,
    last_reported_viewport: Option<ViewportRange>,
    #[allow(dead_code)]
    image_cache: Entity<L1ImageCache>,
}

impl ShellView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let image_cache = cx.new(|_| L1ImageCache::with_defaults());
        Self {
            active_section: NavSection::Home,
            theme_mode: ThemeMode::Dark,
            theme: Theme::dark(),
            search_query: SharedString::new_static(""),
            net_health: NetHealth {
                online: true,
                anilist_rate_limited: false,
                retry_after_secs: 0,
                in_flight: 0,
            },
            focus_handle: cx.focus_handle(),
            cards: Vec::new(),
            scroll_handle: UniformListScrollHandle::default(),
            last_reported_viewport: None,
            image_cache,
        }
    }

    pub fn set_section(&mut self, section: NavSection, cx: &mut Context<Self>) {
        if self.active_section != section {
            self.active_section = section;
            self.last_reported_viewport = None;
            cx.notify();
        }
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.theme_mode = self.theme_mode.toggle();
        self.theme = Theme::for_mode(self.theme_mode);
        let theme = self.theme;
        for card in &self.cards {
            card.update(cx, |c, cx| c.set_theme(theme, cx));
        }
        cx.notify();
    }

    #[allow(dead_code)]
    pub fn set_net_health(&mut self, health: NetHealth, cx: &mut Context<Self>) {
        if self.net_health != health {
            self.net_health = health;
            cx.notify();
        }
    }

    #[allow(dead_code)]
    pub fn set_cards(&mut self, cards: &[MediaCard], cx: &mut Context<Self>) {
        let theme = self.theme;
        self.cards = cards
            .iter()
            .map(|card| cx.new(|_| MediaCardView::new(card, theme)))
            .collect();
        self.last_reported_viewport = None;
        cx.notify();
    }

    #[allow(dead_code)]
    #[must_use]
    pub fn image_cache(&self) -> &Entity<L1ImageCache> {
        &self.image_cache
    }

    fn record_viewport_range(&mut self, visible_rows: std::ops::Range<usize>) {
        let visible_start = (visible_rows.start.saturating_mul(GRID_COLUMNS)) as u32;
        let visible_end = (visible_rows.end.saturating_mul(GRID_COLUMNS)).min(self.cards.len()) as u32;
        let preload_start = (visible_rows.start.saturating_sub(1).saturating_mul(GRID_COLUMNS)) as u32;
        let preload_end = (visible_rows.end.saturating_add(2).saturating_mul(GRID_COLUMNS))
            .min(self.cards.len()) as u32;

        if let Ok(range) = ViewportRange::new(
            self.active_section as u16,
            visible_start,
            visible_end.max(visible_start),
            preload_start,
            preload_end.max(preload_start),
        ) {
            if self.last_reported_viewport != Some(range) {
                self.last_reported_viewport = Some(range);
            }
        }
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let active = self.active_section;

        let nav_items = NavSection::ALL.into_iter().map(|section| {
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

    fn render_topbar(&self) -> impl IntoElement {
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

        let search_display = if self.search_query.is_empty() {
            SharedString::new_static("Search anime...")
        } else {
            self.search_query.clone()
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
                    .flex_1()
                    .max_w(px(460.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(theme.bg_app)
                    .border_1()
                    .border_color(theme.border)
                    .text_sm()
                    .text_color(if self.search_query.is_empty() {
                        theme.text_muted
                    } else {
                        theme.text_primary
                    })
                    .child(search_display),
            )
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
            )
    }

    fn render_content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        match self.active_section {
            NavSection::Home | NavSection::Catalog => {
                if self.cards.is_empty() {
                    return div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(theme.text_muted)
                        .child("No items loaded yet — waiting for aniwatch-core snapshot.");
                }

                let row_count = self.cards.len().div_ceil(GRID_COLUMNS);
                let scroll_handle = self.scroll_handle.clone();

                div().flex_1().h_full().p(px(16.0)).child(
                    uniform_list(
                        "media-grid",
                        row_count,
                        cx.processor(|this, range: std::ops::Range<usize>, _window, _cx| {
                            this.record_viewport_range(range.clone());
                            range
                                .map(|row_idx| {
                                    let start = row_idx * GRID_COLUMNS;
                                    let end = (start + GRID_COLUMNS).min(this.cards.len());
                                    div()
                                        .flex()
                                        .gap(px(12.0))
                                        .pb(px(12.0))
                                        .children(this.cards[start..end].iter().cloned())
                                })
                                .collect()
                        }),
                    )
                    .track_scroll(scroll_handle)
                    .size_full(),
                )
            }
            section => div()
                .flex_1()
                .p(px(24.0))
                .text_base()
                .text_color(theme.text_primary)
                .child(section.label()),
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
                    .child(self.render_topbar())
                    .child(self.render_content(cx)),
            )
    }
}
