use std::time::Duration;

use aniwatch_core::{CoreCommand, ImageTarget};
use aniwatch_types::soa::MediaCardTable;
use aniwatch_types::{LoadPriority, MediaFormat, SearchFilter, SearchResults, ViewportRange};
use gpui::{
    AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Task, UniformListScrollHandle, Window, div, px, uniform_list,
};
use smallvec::SmallVec;
use smol_str::SmolStr;

use crate::runtime::CoreBridge;
use crate::theme::Theme;
use crate::views::card::{CardSelected, MediaCardView};

const GRID_COLUMNS: usize = 4;
const SEARCH_SURFACE_ID: u16 = 10;

/// Virtualized catalog search view with debounced `Task<()>` cancellation and format chips.
pub struct CatalogView {
    bridge: CoreBridge,
    theme: Theme,
    query: String,
    query_display: SharedString,
    selected_format: Option<MediaFormat>,
    table: MediaCardTable,
    cards: Vec<Entity<MediaCardView>>,
    debounce_task: Option<Task<()>>,
    scroll_handle: UniformListScrollHandle,
    last_viewport: Option<ViewportRange>,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CardSelected> for CatalogView {}

impl CatalogView {
    pub fn new(bridge: CoreBridge, theme: Theme, cx: &mut Context<Self>) -> Self {
        Self {
            bridge,
            theme,
            query: String::new(),
            query_display: SharedString::new_static(""),
            selected_format: None,
            table: MediaCardTable::new(),
            cards: Vec::new(),
            debounce_task: None,
            scroll_handle: UniformListScrollHandle::default(),
            last_viewport: None,
            focus_handle: cx.focus_handle(),
            _subscriptions: Vec::new(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        for card in &self.cards {
            card.update(cx, |c, cx| c.set_theme(theme, cx));
        }
        cx.notify();
    }

    pub fn set_prefer_russian(&mut self, prefer_russian: bool, cx: &mut Context<Self>) {
        for (idx, card) in self.cards.iter().enumerate() {
            if let Some(row) = self.table.get(idx) {
                let title = row.display_title(prefer_russian);
                card.update(cx, |c, cx| c.set_title(title, cx));
            }
        }
        cx.notify();
    }

    pub fn apply_results(
        &mut self,
        results: &SearchResults,
        prefer_russian: bool,
        cx: &mut Context<Self>,
    ) {
        let theme = self.theme;
        let mut subscriptions = Vec::with_capacity(results.cards.len());
        let mut cards = Vec::with_capacity(results.cards.len());
        for idx in 0..results.cards.len() {
            if let Some(row) = results.cards.get(idx) {
                let bridge_clone = self.bridge.clone();
                let entity =
                    cx.new(|_| MediaCardView::from_ref(row, prefer_russian, bridge_clone, theme));
                subscriptions.push(cx.subscribe(
                    &entity,
                    |_this, _emitter, event: &CardSelected, cx| {
                        cx.emit(event.clone());
                    },
                ));
                cards.push(entity);
            }
        }
        self.table = results.cards.clone();
        self.cards = cards;
        self.last_viewport = None;
        self._subscriptions = subscriptions;
        cx.notify();
    }

    pub fn trigger_search_now(&mut self) {
        self.debounce_task = None;
        let filter = SearchFilter {
            query: SmolStr::new(self.query.trim()),
            format: self.selected_format,
            season: None,
            year: None,
            genres: SmallVec::new(),
            page: 1,
        };
        self.bridge.dispatch(CoreCommand::Search(Box::new(filter)));
    }

    fn schedule_debounced_search(&mut self, cx: &mut Context<Self>) {
        let filter = SearchFilter {
            query: SmolStr::new(self.query.trim()),
            format: self.selected_format,
            season: None,
            year: None,
            genres: SmallVec::new(),
            page: 1,
        };
        let bridge = self.bridge.clone();
        self.debounce_task = Some(cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            bridge.dispatch(CoreCommand::Search(Box::new(filter)));
        }));
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let ctrl_u = event.keystroke.modifiers.control && key == "u";
        if key == "backspace" {
            if !self.query.is_empty() {
                self.query.pop();
                self.query_display = SharedString::from(self.query.clone());
                self.schedule_debounced_search(cx);
                cx.notify();
            }
        } else if key == "enter" {
            self.trigger_search_now();
        } else if key == "escape" || ctrl_u {
            if !self.query.is_empty() {
                self.query.clear();
                self.query_display = SharedString::new_static("");
                self.schedule_debounced_search(cx);
                cx.notify();
            }
        } else if !event.keystroke.modifiers.control && !event.keystroke.modifiers.alt {
            if let Some(ch) = &event.keystroke.key_char {
                if !ch.chars().any(char::is_control) {
                    self.query.push_str(ch);
                    self.query_display = SharedString::from(self.query.clone());
                    self.schedule_debounced_search(cx);
                    cx.notify();
                }
            }
        }
    }

    fn report_viewport(&mut self, visible_rows: std::ops::Range<usize>, cx: &mut Context<Self>) {
        let total = self.cards.len();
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
            SEARCH_SURFACE_ID,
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
                let mut visible_targets: Vec<ImageTarget> =
                    Vec::with_capacity(visible_end.saturating_sub(visible_start));
                for (idx, card) in this.cards.iter().enumerate() {
                    if idx >= visible_start && idx < visible_end {
                        card.update(cx, |c, cx| {
                            c.ensure_poster(&this.bridge, LoadPriority::Visible, cx);
                        });
                        visible_targets.push(ImageTarget {
                            media_id: this.table.ids[idx],
                            thumb_url: this.table.thumb_urls[idx].clone(),
                            cover_url: this.table.cover_urls[idx].clone(),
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
                        media_id: this.table.ids[idx],
                        thumb_url: this.table.thumb_urls[idx].clone(),
                        cover_url: this.table.cover_urls[idx].clone(),
                        banner_url: None,
                    })
                    .collect();

                this.bridge
                    .update_viewport(range, &visible_targets, &preload_targets);
            });
        });
    }
}

impl Focusable for CatalogView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CatalogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let selected_fmt = self.selected_format;
        let search_focused = self.focus_handle.is_focused(window);

        let formats: [(Option<MediaFormat>, &'static str); 6] = [
            (None, "All"),
            (Some(MediaFormat::Tv), "TV"),
            (Some(MediaFormat::Movie), "Movie"),
            (Some(MediaFormat::Ova), "OVA"),
            (Some(MediaFormat::Ona), "ONA"),
            (Some(MediaFormat::Special), "Special"),
        ];

        let chips = formats.into_iter().enumerate().map(|(idx, (fmt_opt, label))| {
            let active = selected_fmt == fmt_opt;
            div()
                .id(("catalog-fmt", idx))
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .bg(if active {
                    theme.accent_muted
                } else {
                    theme.bg_surface
                })
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .text_color(if active {
                    theme.text_primary
                } else {
                    theme.text_secondary
                })
                .on_click(cx.listener(move |this, _ev, _win, cx| {
                    this.selected_format = fmt_opt;
                    this.trigger_search_now();
                    cx.notify();
                }))
                .child(label)
        });

        let search_text = if self.query_display.is_empty() {
            SharedString::new_static("Click here and type to search AniList...")
        } else {
            self.query_display.clone()
        };

        let controls = div()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("catalog-search-input")
                            .track_focus(&self.focus_handle)
                            .on_click(cx.listener(|this, _ev, window, _cx| {
                                window.focus(&this.focus_handle);
                            }))
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _win, cx| {
                                this.handle_key_down(ev, cx);
                            }))
                            .flex_1()
                            .px(px(12.0))
                            .py(px(8.0))
                            .rounded(px(6.0))
                            .bg(theme.bg_surface)
                            .border_1()
                            .border_color(if search_focused {
                                theme.accent
                            } else {
                                theme.border
                            })
                            .cursor_text()
                            .text_sm()
                            .text_color(if self.query_display.is_empty() {
                                theme.text_muted
                            } else {
                                theme.text_primary
                            })
                            .child(search_text),
                    )
                    .child(
                        div()
                            .id("catalog-search-btn")
                            .px(px(14.0))
                            .py(px(8.0))
                            .rounded(px(6.0))
                            .bg(theme.accent)
                            .text_xs()
                            .text_color(theme.text_primary)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _ev, _win, _cx| {
                                this.trigger_search_now();
                            }))
                            .child("Search"),
                    ),
            )
            .child(div().flex().items_center().gap(px(6.0)).children(chips));

        let body = if self.cards.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme.text_muted)
                .child("Type a query or choose a format filter to search.")
        } else {
            let row_count = self.cards.len().div_ceil(GRID_COLUMNS);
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
                        "catalog-grid",
                        row_count,
                        cx.processor(|this, range: std::ops::Range<usize>, _win, cx| {
                            this.report_viewport(range.clone(), cx);
                            range
                                .map(|row_idx| {
                                    let start = row_idx * GRID_COLUMNS;
                                    let end = (start + GRID_COLUMNS).min(this.cards.len());
                                    div()
                                        .w_full()
                                        .h(px(324.0))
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
        };

        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(controls)
            .child(body)
    }
}
