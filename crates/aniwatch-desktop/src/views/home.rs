use std::time::Duration;

use aniwatch_core::events::PrefetchTarget;
use aniwatch_core::{CoreCommand, ImageTarget};
use aniwatch_types::soa::MediaCardTable;
use aniwatch_types::video::WatchHistoryEntry;
use aniwatch_types::{HomeSnapshot, LoadPriority, ShelfKind, ViewportRange};
use gpui::prelude::FluentBuilder;
use gpui::{
    AppContext, Context, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    UniformListScrollHandle, Window, div, px, uniform_list,
};

use crate::runtime::CoreBridge;
use crate::theme::Theme;
use crate::views::calendar::CalendarView;
use crate::views::card::{CardSelected, MediaCardView};

const GRID_COLUMNS: usize = 4;

struct ShelfData {
    kind: ShelfKind,
    title: SharedString,
    table: MediaCardTable,
    cards: Vec<Entity<MediaCardView>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HomeTab {
    Shelf(usize),
    Calendar,
    Continue,
}

/// Virtualized Russian Animori Home screen with shelf pills, Calendar, and Continue Watching.
pub struct HomeView {
    bridge: CoreBridge,
    theme: Theme,
    prefer_russian: bool,
    shelves: Vec<ShelfData>,
    active_tab: HomeTab,
    from_cache: bool,
    history: Vec<WatchHistoryEntry>,
    calendar_view: Entity<CalendarView>,
    scroll_handle: UniformListScrollHandle,
    continue_scroll: UniformListScrollHandle,
    last_viewport: Option<ViewportRange>,
    idle_prefetch_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CardSelected> for HomeView {}

impl HomeView {
    pub fn new(
        bridge: CoreBridge,
        theme: Theme,
        prefer_russian: bool,
        calendar_view: Entity<CalendarView>,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            bridge,
            theme,
            prefer_russian,
            shelves: Vec::new(),
            active_tab: HomeTab::Shelf(0),
            from_cache: true,
            history: Vec::new(),
            calendar_view,
            scroll_handle: UniformListScrollHandle::default(),
            continue_scroll: UniformListScrollHandle::default(),
            last_viewport: None,
            idle_prefetch_task: None,
            _subscriptions: Vec::new(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        for shelf in &self.shelves {
            for card in &shelf.cards {
                card.update(cx, |c, cx| c.set_theme(theme, cx));
            }
        }
        cx.notify();
    }

    pub fn set_prefer_russian(&mut self, prefer_russian: bool, cx: &mut Context<Self>) {
        self.prefer_russian = prefer_russian;
        for shelf in &self.shelves {
            for (idx, card) in shelf.cards.iter().enumerate() {
                if let Some(row) = shelf.table.get(idx) {
                    let title = row.display_title(prefer_russian);
                    card.update(cx, |c, cx| c.set_title(title, cx));
                }
            }
        }
        cx.notify();
    }

    pub fn set_history(&mut self, history: Vec<WatchHistoryEntry>, cx: &mut Context<Self>) {
        self.history = history;
        if self.active_tab == HomeTab::Continue {
            cx.notify();
        }
    }

    pub fn apply_snapshot(
        &mut self,
        snapshot: &HomeSnapshot,
        prefer_russian: bool,
        cx: &mut Context<Self>,
    ) {
        self.prefer_russian = prefer_russian;
        let theme = self.theme;
        let mut subscriptions = Vec::new();
        let mut shelves = Vec::with_capacity(snapshot.shelves.len());

        for shelf in &snapshot.shelves {
            let mut cards = Vec::with_capacity(shelf.cards.len());
            for idx in 0..shelf.cards.len() {
                if let Some(row) = shelf.cards.get(idx) {
                    let bridge_clone = self.bridge.clone();
                    let entity =
                        cx.new(|_| MediaCardView::from_ref(row, prefer_russian, bridge_clone, theme));
                    subscriptions.push(cx.subscribe(
                        &entity,
                        |this, _emitter, event: &CardSelected, cx| {
                            this.idle_prefetch_task = None;
                            cx.emit(event.clone());
                        },
                    ));
                    cards.push(entity);
                }
            }
            shelves.push(ShelfData {
                kind: shelf.kind,
                title: SharedString::from(shelf_title_ru(shelf.kind, shelf.title.as_str())),
                table: shelf.cards.clone(),
                cards,
            });
        }

        self.shelves = shelves;
        if let HomeTab::Shelf(idx) = self.active_tab {
            if idx >= self.shelves.len() {
                self.active_tab = HomeTab::Shelf(0);
            }
        }
        self.from_cache = snapshot.from_cache;
        self.last_viewport = None;
        self._subscriptions = subscriptions;
        self.schedule_idle_prefetch(cx);
        cx.notify();
    }

    fn schedule_idle_prefetch(&mut self, cx: &mut Context<Self>) {
        self.idle_prefetch_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1000))
                .await;
            let _ = this.update(cx, |home, _cx| {
                home.dispatch_idle_prefetch();
            });
        }));
    }

    fn dispatch_idle_prefetch(&self) {
        let HomeTab::Shelf(active_idx) = self.active_tab else {
            return;
        };
        let Some(shelf) = self.shelves.get(active_idx) else {
            return;
        };
        let count = shelf.table.len().min(3);
        if count == 0 {
            return;
        }
        let targets: Vec<PrefetchTarget> = (0..count)
            .map(|idx| PrefetchTarget {
                media_id: shelf.table.ids[idx],
                mal_id: shelf.table.mal_ids[idx],
                title: shelf.table.titles[idx].clone(),
                cover_url: shelf.table.cover_urls[idx].clone(),
            })
            .collect();
        self.bridge
            .dispatch(CoreCommand::IdlePrefetch(targets.into_boxed_slice()));
    }

    fn report_viewport(
        &mut self,
        shelf_idx: usize,
        visible_rows: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(shelf) = self.shelves.get(shelf_idx) else {
            return;
        };
        let total = shelf.cards.len();
        let visible_start = visible_rows.start.saturating_mul(GRID_COLUMNS).min(total);
        let visible_end = visible_rows.end.saturating_mul(GRID_COLUMNS).min(total);
        let preload_start = visible_rows
            .start
            .saturating_sub(1)
            .saturating_mul(GRID_COLUMNS)
            .min(total);
        let preload_end = visible_rows
            .end
            .saturating_add(2)
            .saturating_mul(GRID_COLUMNS)
            .min(total);

        let Ok(range) = ViewportRange::new(
            shelf.kind as u16,
            visible_start as u32,
            visible_end.max(visible_start) as u32,
            preload_start as u32,
            preload_end.max(preload_start) as u32,
        ) else {
            return;
        };

        if self.last_viewport == Some(range) {
            return;
        }
        self.last_viewport = Some(range);

        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |this, cx| {
                let Some(shelf) = this.shelves.get(shelf_idx) else {
                    return;
                };
                let mut visible_targets: Vec<ImageTarget> =
                    Vec::with_capacity(visible_end.saturating_sub(visible_start));
                for (idx, card) in shelf.cards.iter().enumerate() {
                    if idx >= visible_start && idx < visible_end {
                        card.update(cx, |c, cx| {
                            c.ensure_poster(&this.bridge, LoadPriority::Visible, cx);
                        });
                        visible_targets.push(ImageTarget {
                            media_id: shelf.table.ids[idx],
                            thumb_url: shelf.table.thumb_urls[idx].clone(),
                            cover_url: shelf.table.cover_urls[idx].clone(),
                            banner_url: None,
                        });
                    } else if (idx >= preload_start && idx < visible_start)
                        || (idx >= visible_end && idx < preload_end)
                    {
                        card.update(cx, |c, cx| {
                            c.ensure_poster(&this.bridge, LoadPriority::Preload, cx);
                        });
                    } else {
                        card.update(cx, |c, _| c.cancel_pending());
                    }
                }

                let preload_targets: Vec<ImageTarget> = (preload_start..preload_end)
                    .filter(|&idx| idx < visible_start || idx >= visible_end)
                    .map(|idx| ImageTarget {
                        media_id: shelf.table.ids[idx],
                        thumb_url: shelf.table.thumb_urls[idx].clone(),
                        cover_url: shelf.table.cover_urls[idx].clone(),
                        banner_url: None,
                    })
                    .collect();

                this.bridge
                    .update_viewport(range, &visible_targets, &preload_targets);
            });
        });
    }
}

impl Render for HomeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let active_tab = self.active_tab;

        let shelf_pills = self.shelves.iter().enumerate().map(|(idx, shelf)| {
            let is_active = active_tab == HomeTab::Shelf(idx);
            div()
                .id(("home-shelf-tab", idx))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(999.0))
                .cursor_pointer()
                .bg(if is_active {
                    theme.accent_soft
                } else {
                    theme.panel
                })
                .border_1()
                .border_color(if is_active {
                    theme.accent
                } else {
                    theme.line_soft
                })
                .text_xs()
                .text_color(if is_active {
                    theme.text
                } else {
                    theme.dim
                })
                .on_click(cx.listener(move |this, _ev, _win, cx| {
                    if this.active_tab != HomeTab::Shelf(idx) {
                        this.active_tab = HomeTab::Shelf(idx);
                        this.last_viewport = None;
                        this.idle_prefetch_task = None;
                        cx.notify();
                    }
                }))
                .child(shelf.title.clone())
        });

        let cal_active = active_tab == HomeTab::Calendar;
        let cont_active = active_tab == HomeTab::Continue;

        let cache_label = if self.from_cache {
            SharedString::new_static("Кэш")
        } else {
            SharedString::new_static("Свежее")
        };

        let header = div()
            .w_full()
            .px(px(18.0))
            .pt(px(14.0))
            .pb(px(10.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .children(shelf_pills)
                    .child(
                        div()
                            .id("home-tab-calendar")
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded(px(999.0))
                            .cursor_pointer()
                            .bg(if cal_active {
                                theme.accent_soft
                            } else {
                                theme.panel
                            })
                            .border_1()
                            .border_color(if cal_active {
                                theme.accent
                            } else {
                                theme.line_soft
                            })
                            .text_xs()
                            .text_color(if cal_active { theme.text } else { theme.dim })
                            .on_click(cx.listener(|this, _ev, _win, cx| {
                                this.active_tab = HomeTab::Calendar;
                                this.idle_prefetch_task = None;
                                this.bridge.dispatch(CoreCommand::LoadAiringSchedule);
                                cx.notify();
                            }))
                            .child("Календарь выхода"),
                    )
                    .child(
                        div()
                            .id("home-tab-continue")
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded(px(999.0))
                            .cursor_pointer()
                            .bg(if cont_active {
                                theme.accent_soft
                            } else {
                                theme.panel
                            })
                            .border_1()
                            .border_color(if cont_active {
                                theme.accent
                            } else {
                                theme.line_soft
                            })
                            .text_xs()
                            .text_color(if cont_active { theme.text } else { theme.dim })
                            .on_click(cx.listener(|this, _ev, _win, cx| {
                                this.active_tab = HomeTab::Continue;
                                this.idle_prefetch_task = None;
                                this.bridge.dispatch(CoreCommand::LoadWatchHistory);
                                cx.notify();
                            }))
                            .child("Продолжить просмотр"),
                    ),
            )
            .child(
                div()
                    .px(px(9.0))
                    .py(px(3.0))
                    .rounded(px(999.0))
                    .bg(theme.panel_2)
                    .border_1()
                    .border_color(theme.line_soft)
                    .text_xs()
                    .text_color(theme.faint)
                    .child(cache_label),
            );

        let body = match active_tab {
            HomeTab::Calendar => div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(self.calendar_view.clone())
                .into_any_element(),
            HomeTab::Continue => {
                if self.history.is_empty() {
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(theme.faint)
                        .child("Нет незавершённых серий.")
                        .into_any_element()
                } else {
                    let count = self.history.len();
                    let scroll = self.continue_scroll.clone();
                    let prefer_ru = self.prefer_russian;
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .px(px(18.0))
                        .pb(px(16.0))
                        .child(
                            uniform_list(
                                "home-continue-list",
                                count,
                                cx.processor(move |this, range: std::ops::Range<usize>, _win, cx| {
                                    range
                                        .filter_map(|idx| {
                                            let item = this.history.get(idx)?;
                                            let media_id = item.media_id;
                                            let id_usize =
                                                usize::try_from(media_id.get()).unwrap_or(0);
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
                                            let pos_m = item.position_sec / 60;
                                            let pos_s = item.position_sec % 60;
                                            let dur_m = item.duration_sec / 60;
                                            let dur_s = item.duration_sec % 60;

                                            Some(
                                                div().w_full().h(px(64.0)).pb(px(8.0)).child(
                                                    div()
                                                        .id(("cont-row", id_usize))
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
                                                        .on_click(cx.listener(
                                                            move |_this, _ev, _win, cx| {
                                                                cx.emit(CardSelected {
                                                                    media_id,
                                                                    mal_id: None,
                                                                    title: raw_title.clone(),
                                                                    cover_url: thumb_url.clone(),
                                                                });
                                                            },
                                                        ))
                                                        .child(
                                                            div()
                                                                .text_sm()
                                                                .text_color(theme.text)
                                                                .truncate()
                                                                .child(SharedString::from(
                                                                    title.to_owned(),
                                                                )),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(theme.dim)
                                                                .child(format!(
                                                                    "Серия {} · {pos_m:02}:{pos_s:02} / {dur_m:02}:{dur_s:02}",
                                                                    item.episode.get()
                                                                )),
                                                        ),
                                                ),
                                            )
                                        })
                                        .collect()
                                }),
                            )
                            .track_scroll(scroll)
                            .size_full(),
                        )
                        .into_any_element()
                }
            }
            HomeTab::Shelf(active_idx) => {
                if let Some(shelf) = self.shelves.get(active_idx) {
                    if shelf.cards.is_empty() {
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_sm()
                            .text_color(theme.faint)
                            .child("Полка пуста.")
                            .into_any_element()
                    } else {
                        let row_count = shelf.cards.len().div_ceil(GRID_COLUMNS);
                        let scroll_handle = self.scroll_handle.clone();
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .px(px(18.0))
                            .pb(px(16.0))
                            .child(
                                uniform_list(
                                    ("home-grid", active_idx),
                                    row_count,
                                    cx.processor(
                                        move |this, range: std::ops::Range<usize>, _win, cx| {
                                            this.report_viewport(active_idx, range.clone(), cx);
                                            let Some(shelf) = this.shelves.get(active_idx) else {
                                                return Vec::new();
                                            };
                                            range
                                                .map(|row_idx| {
                                                    let start = row_idx * GRID_COLUMNS;
                                                    let end =
                                                        (start + GRID_COLUMNS).min(shelf.cards.len());
                                                    div()
                                                        .w_full()
                                                        .h(px(316.0))
                                                        .flex()
                                                        .gap(px(14.0))
                                                        .pb(px(12.0))
                                                        .children(
                                                            shelf.cards[start..end].iter().cloned(),
                                                        )
                                                })
                                                .collect()
                                        },
                                    ),
                                )
                                .track_scroll(scroll_handle)
                                .size_full(),
                            )
                            .into_any_element()
                    }
                } else {
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(theme.faint)
                        .child("Загрузка каталога...")
                        .into_any_element()
                }
            }
        };

        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .when(true, |el| el.child(body))
    }
}

fn shelf_title_ru(kind: ShelfKind, raw: &str) -> String {
    match kind {
        ShelfKind::Airing => "Сейчас выходит".to_owned(),
        ShelfKind::Trending => "В тренде".to_owned(),
        ShelfKind::Top => "Топ по оценке".to_owned(),
        ShelfKind::Genre | ShelfKind::Recommended => raw.to_owned(),
    }
}
