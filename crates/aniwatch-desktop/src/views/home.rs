use std::time::Duration;

use aniwatch_core::events::PrefetchTarget;
use aniwatch_core::{CoreCommand, ImageTarget};
use aniwatch_types::soa::MediaCardTable;
use aniwatch_types::{HomeSnapshot, LoadPriority, ShelfKind, ViewportRange};
use gpui::prelude::FluentBuilder;
use gpui::{
    AppContext, Context, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    UniformListScrollHandle, Window, div, px, uniform_list,
};

use crate::runtime::CoreBridge;
use crate::theme::Theme;
use crate::views::card::{CardSelected, MediaCardView};

const GRID_COLUMNS: usize = 4;

struct ShelfData {
    kind: ShelfKind,
    title: SharedString,
    table: MediaCardTable,
    cards: Vec<Entity<MediaCardView>>,
}

/// Virtualized Home view with Trending / Seasonal / Popular shelves and viewport reporting.
pub struct HomeView {
    bridge: CoreBridge,
    theme: Theme,
    shelves: Vec<ShelfData>,
    active_shelf: usize,
    from_cache: bool,
    scroll_handle: UniformListScrollHandle,
    last_viewport: Option<ViewportRange>,
    idle_prefetch_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CardSelected> for HomeView {}

impl HomeView {
    pub fn new(bridge: CoreBridge, theme: Theme, _cx: &mut Context<Self>) -> Self {
        Self {
            bridge,
            theme,
            shelves: Vec::new(),
            active_shelf: 0,
            from_cache: true,
            scroll_handle: UniformListScrollHandle::default(),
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

    pub fn apply_snapshot(
        &mut self,
        snapshot: &HomeSnapshot,
        prefer_russian: bool,
        cx: &mut Context<Self>,
    ) {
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
                title: SharedString::from(shelf.title.as_str().to_owned()),
                table: shelf.cards.clone(),
                cards,
            });
        }

        self.shelves = shelves;
        if self.active_shelf >= self.shelves.len() {
            self.active_shelf = 0;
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
        let Some(shelf) = self.shelves.get(self.active_shelf) else {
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

    fn report_viewport(&mut self, visible_rows: std::ops::Range<usize>, cx: &mut Context<Self>) {
        let Some(shelf) = self.shelves.get(self.active_shelf) else {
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

        let active_shelf = self.active_shelf;
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |this, cx| {
                let Some(shelf) = this.shelves.get(active_shelf) else {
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
        let active_idx = self.active_shelf;

        let shelf_tabs = self.shelves.iter().enumerate().map(|(idx, shelf)| {
            let is_active = idx == active_idx;
            div()
                .id(("home-shelf-tab", idx))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .bg(if is_active {
                    theme.accent_muted
                } else {
                    theme.bg_surface
                })
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .text_color(if is_active {
                    theme.text_primary
                } else {
                    theme.text_secondary
                })
                .on_click(cx.listener(move |this, _ev, _win, cx| {
                    if this.active_shelf != idx {
                        this.active_shelf = idx;
                        this.last_viewport = None;
                        this.idle_prefetch_task = None;
                        cx.notify();
                    }
                }))
                .child(shelf.title.clone())
        });

        let cache_label = if self.from_cache {
            SharedString::new_static("Cached")
        } else {
            SharedString::new_static("Live")
        };

        let header = div()
            .w_full()
            .px(px(16.0))
            .pt(px(12.0))
            .pb(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .child(div().flex().items_center().gap(px(8.0)).children(shelf_tabs))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .bg(theme.badge_bg)
                            .text_xs()
                            .text_color(theme.text_secondary)
                            .child(cache_label),
                    )
                    .child(
                        div()
                            .id("home-refresh")
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(theme.bg_surface)
                            .border_1()
                            .border_color(theme.border)
                            .text_xs()
                            .text_color(theme.text_primary)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _ev, _win, _cx| {
                                this.bridge.dispatch(CoreCommand::RefreshHome);
                            }))
                            .child("Refresh"),
                    ),
            );

        let body = if let Some(shelf) = self.shelves.get(active_idx) {
            if shelf.cards.is_empty() {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(theme.text_muted)
                    .child("Shelf is empty.")
            } else {
                let row_count = shelf.cards.len().div_ceil(GRID_COLUMNS);
                let scroll_handle = self.scroll_handle.clone();
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .px(px(16.0))
                    .pb(px(16.0))
                    .child(
                        uniform_list(
                            ("home-grid", active_idx),
                            row_count,
                            cx.processor(|this, range: std::ops::Range<usize>, _win, cx| {
                                this.report_viewport(range.clone(), cx);
                                let Some(shelf) = this.shelves.get(this.active_shelf) else {
                                    return Vec::new();
                                };
                                range
                                    .map(|row_idx| {
                                        let start = row_idx * GRID_COLUMNS;
                                        let end = (start + GRID_COLUMNS).min(shelf.cards.len());
                                        div()
                                            .w_full()
                                            .h(px(324.0))
                                            .flex()
                                            .gap(px(12.0))
                                            .pb(px(12.0))
                                            .children(shelf.cards[start..end].iter().cloned())
                                    })
                                    .collect()
                            }),
                        )
                        .track_scroll(scroll_handle)
                        .size_full(),
                    )
            }
        } else {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme.text_muted)
                .child("Loading home shelves...")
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
