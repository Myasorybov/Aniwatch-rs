use std::collections::HashMap;
use std::sync::Arc;

use aniwatch_core::CoreCommand;
use aniwatch_types::soa::CollectionTable;
use aniwatch_types::{ImageId, ImageKey, ImageVariant, LoadPriority, MediaId, WatchStatus};
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, EventEmitter, FocusHandle, Focusable, ImageSource, InteractiveElement, IntoElement,
    KeyDownEvent, ObjectFit, ParentElement, Render, RenderImage, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Task, UniformListScrollHandle, Window, div,
    img, px, uniform_list,
};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::image_cache::DecodedImageKey;
use crate::runtime::{CoreBridge, ImageDecodeRequest};
use crate::theme::Theme;
use crate::views::card::CardSelected;

const LIST_THUMB_W: u16 = 344;
const LIST_THUMB_H: u16 = 496;
const GRID_COLUMNS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListSort {
    Score,
    Title,
    Updated,
}

impl ListSort {
    const fn next(self) -> Self {
        match self {
            Self::Score => Self::Title,
            Self::Title => Self::Updated,
            Self::Updated => Self::Score,
        }
    }

    const fn label(self) -> SharedString {
        match self {
            Self::Score => SharedString::new_static("⇅ По оценке"),
            Self::Title => SharedString::new_static("⇅ По названию"),
            Self::Updated => SharedString::new_static("⇅ По обновлению"),
        }
    }
}

/// Offline-first My Lists view matching Animori `lists.jpg` (grid/list, search, sort, counts).
pub struct ListsView {
    bridge: CoreBridge,
    theme: Theme,
    table: CollectionTable,
    prefer_russian: bool,
    active_tab: Option<WatchStatus>,
    search_query: String,
    search_display: SharedString,
    sort_mode: ListSort,
    grid_mode: bool,
    thumbs: HashMap<MediaId, Arc<RenderImage>>,
    inflight: HashMap<MediaId, (CancellationToken, Task<()>)>,
    scroll_handle: UniformListScrollHandle,
    focus_handle: FocusHandle,
}

impl EventEmitter<CardSelected> for ListsView {}

impl ListsView {
    pub fn new(
        bridge: CoreBridge,
        theme: Theme,
        prefer_russian: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = bridge.core().load_collection_table().unwrap_or_default();
        Self {
            bridge,
            theme,
            table,
            prefer_russian,
            active_tab: None,
            search_query: String::new(),
            search_display: SharedString::new_static(""),
            sort_mode: ListSort::Updated,
            grid_mode: true,
            thumbs: HashMap::new(),
            inflight: HashMap::new(),
            scroll_handle: UniformListScrollHandle::default(),
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn set_prefer_russian(&mut self, prefer_russian: bool, cx: &mut Context<Self>) {
        if self.prefer_russian != prefer_russian {
            self.prefer_russian = prefer_russian;
            cx.notify();
        }
    }

    pub fn set_table(
        &mut self,
        table: CollectionTable,
        prefer_russian: bool,
        cx: &mut Context<Self>,
    ) {
        self.table = table;
        self.prefer_russian = prefer_russian;
        self.cancel_all_thumbs();
        cx.notify();
    }

    fn status_counts(&self) -> [usize; 7] {
        let mut counts = [0usize; 7];
        counts[0] = self.table.len();
        for &st in &self.table.statuses {
            let slot = match st {
                WatchStatus::Watching => 1,
                WatchStatus::Repeating => 2,
                WatchStatus::Planning => 3,
                WatchStatus::Completed => 4,
                WatchStatus::Paused => 5,
                WatchStatus::Dropped => 6,
            };
            counts[slot] += 1;
        }
        counts
    }

    fn filtered_indices(&self) -> Vec<usize> {
        let q = self.search_query.trim().to_lowercase();
        let mut indices = self.table.filter_by_status(self.active_tab);
        if !q.is_empty() {
            indices.retain(|&idx| {
                let Some(row) = self.table.get(idx) else {
                    return false;
                };
                row.title.to_lowercase().contains(&q)
                    || row
                        .russian_title
                        .is_some_and(|ru| ru.to_lowercase().contains(&q))
            });
        }

        match self.sort_mode {
            ListSort::Score => {
                indices.sort_by(|&a, &b| {
                    let sa = self.table.scores[a].map_or(0, |s| s.get());
                    let sb = self.table.scores[b].map_or(0, |s| s.get());
                    sb.cmp(&sa)
                });
            }
            ListSort::Title => {
                let prefer_ru = self.prefer_russian;
                indices.sort_by(|&a, &b| {
                    let ta = self
                        .table
                        .get(a)
                        .map_or("", |r| r.display_title(prefer_ru));
                    let tb = self
                        .table
                        .get(b)
                        .map_or("", |r| r.display_title(prefer_ru));
                    ta.cmp(tb)
                });
            }
            ListSort::Updated => {
                indices.sort_by(|&a, &b| {
                    self.table.updated_at_ms[b].cmp(&self.table.updated_at_ms[a])
                });
            }
        }
        indices
    }

    fn ensure_thumb(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(row) = self.table.get(idx) else {
            return;
        };
        let media_id = row.media_id;
        if self.thumbs.contains_key(&media_id) || self.inflight.contains_key(&media_id) {
            return;
        }
        let Some(url) = row.thumb_url.cloned() else {
            return;
        };

        let upscale = self
            .bridge
            .core()
            .get_settings()
            .is_ok_and(|s| s.enable_ncnn_upscale);
        let key = DecodedImageKey {
            key: ImageKey {
                id: ImageId::new(media_id.as_nonzero()),
                variant: ImageVariant::Thumb,
            },
            target_width: LIST_THUMB_W,
            target_height: LIST_THUMB_H,
            upscaled: upscale,
        };
        let cache = self.bridge.image_cache().clone();
        if let Some(hit) = cache.update(cx, |c, _| c.get(&key)) {
            self.thumbs.insert(media_id, hit);
            return;
        }

        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        let bridge = self.bridge.clone();
        let task = cx.spawn(async move |this, cx| {
            let decoded = bridge
                .fetch_and_decode_image(ImageDecodeRequest {
                    media_id,
                    variant: ImageVariant::Thumb,
                    url,
                    priority: LoadPriority::Visible,
                    target_width: LIST_THUMB_W,
                    target_height: LIST_THUMB_H,
                    upscale,
                    cancel: cancel_clone,
                })
                .await;

            if let Some((decoded_key, render_img)) = decoded {
                let _ = cache.update(cx, |c, cx| {
                    c.insert(decoded_key, Arc::clone(&render_img), None, cx);
                });
                let _ = this.update(cx, |view, cx| {
                    view.inflight.remove(&media_id);
                    view.thumbs.insert(media_id, render_img);
                    cx.notify();
                });
            } else {
                let _ = this.update(cx, |view, _cx| {
                    view.inflight.remove(&media_id);
                });
            }
        });
        self.inflight.insert(media_id, (cancel, task));
    }

    fn cancel_all_thumbs(&mut self) {
        for (_, (cancel, _)) in self.inflight.drain() {
            cancel.cancel();
        }
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let ctrl_u = event.keystroke.modifiers.control && key == "u";
        if key == "backspace" {
            if !self.search_query.is_empty() {
                self.search_query.pop();
                self.search_display = SharedString::from(self.search_query.clone());
                cx.notify();
            }
        } else if key == "escape" || ctrl_u {
            if !self.search_query.is_empty() {
                self.search_query.clear();
                self.search_display = SharedString::new_static("");
                cx.notify();
            }
        } else if !event.keystroke.modifiers.control && !event.keystroke.modifiers.alt {
            if let Some(ch) = &event.keystroke.key_char {
                if !ch.chars().any(char::is_control) {
                    self.search_query.push_str(ch);
                    self.search_display = SharedString::from(self.search_query.clone());
                    cx.notify();
                }
            }
        }
    }

    fn increment_episode(&mut self, media_id: MediaId, cx: &mut Context<Self>) {
        if let Some(idx) = self.table.find_index(media_id) {
            self.table.progress[idx] = self.table.progress[idx].saturating_add(1);
            let status = self.table.statuses[idx];
            let progress = self.table.progress[idx];
            self.bridge.dispatch(CoreCommand::SetWatchStatus {
                media_id,
                status,
                progress,
            });
            cx.notify();
        }
    }

    fn set_status(&mut self, media_id: MediaId, status: WatchStatus, cx: &mut Context<Self>) {
        if let Some(idx) = self.table.find_index(media_id) {
            self.table.statuses[idx] = status;
            let progress = self.table.progress[idx];
            self.bridge.dispatch(CoreCommand::SetWatchStatus {
                media_id,
                status,
                progress,
            });
            cx.notify();
        }
    }

    fn delete_entry(&mut self, media_id: MediaId, cx: &mut Context<Self>) {
        self.bridge.dispatch(CoreCommand::DeleteCollection(media_id));
        if let Some(idx) = self.table.find_index(media_id) {
            self.table.media_ids.remove(idx);
            self.table.mal_ids.remove(idx);
            self.table.statuses.remove(idx);
            self.table.progress.remove(idx);
            self.table.scores.remove(idx);
            self.table.updated_at_ms.remove(idx);
            self.table.episodes.remove(idx);
            self.table.titles.remove(idx);
            self.table.russian_titles.remove(idx);
            self.table.thumb_urls.remove(idx);
            cx.notify();
        }
    }
}

impl Drop for ListsView {
    fn drop(&mut self) {
        self.cancel_all_thumbs();
    }
}

impl Focusable for ListsView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ListsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let active_tab = self.active_tab;
        let search_focused = self.focus_handle.is_focused(window);
        let counts = self.status_counts();

        let tabs: [(Option<WatchStatus>, &'static str, usize); 7] = [
            (None, "Все", counts[0]),
            (Some(WatchStatus::Watching), "Смотрю", counts[1]),
            (Some(WatchStatus::Repeating), "Пересматриваю", counts[2]),
            (Some(WatchStatus::Planning), "В планах", counts[3]),
            (Some(WatchStatus::Completed), "Просмотрено", counts[4]),
            (Some(WatchStatus::Paused), "Отложено", counts[5]),
            (Some(WatchStatus::Dropped), "Брошено", counts[6]),
        ];

        let tab_bar = tabs.into_iter().enumerate().map(|(idx, (status_opt, label, count))| {
            let is_active = active_tab == status_opt;
            div()
                .id(("list-tab", idx))
                .px(px(12.0))
                .py(px(5.0))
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
                .text_color(if is_active { theme.text } else { theme.dim })
                .on_click(cx.listener(move |this, _ev, _win, cx| {
                    this.active_tab = status_opt;
                    cx.notify();
                }))
                .child(format!("{label} {count}"))
        });

        let search_text = if self.search_display.is_empty() {
            SharedString::new_static("⌕ Поиск по своему списку")
        } else {
            self.search_display.clone()
        };

        let top_controls = div()
            .px(px(18.0))
            .pt(px(14.0))
            .pb(px(10.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("lists-search-input")
                            .track_focus(&self.focus_handle)
                            .on_click(cx.listener(|this, _ev, window, _cx| {
                                window.focus(&this.focus_handle);
                            }))
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _win, cx| {
                                this.handle_key_down(ev, cx);
                            }))
                            .flex_1()
                            .px(px(14.0))
                            .py(px(8.0))
                            .rounded(px(999.0))
                            .bg(theme.panel)
                            .border_1()
                            .border_color(if search_focused {
                                theme.accent
                            } else {
                                theme.line_soft
                            })
                            .cursor_text()
                            .text_xs()
                            .text_color(if self.search_display.is_empty() {
                                theme.faint
                            } else {
                                theme.text
                            })
                            .child(search_text),
                    )
                    .child(
                        div()
                            .id("lists-sort-btn")
                            .px(px(12.0))
                            .py(px(8.0))
                            .rounded(px(999.0))
                            .bg(theme.panel)
                            .border_1()
                            .border_color(theme.line_soft)
                            .text_xs()
                            .text_color(theme.dim)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _ev, _win, cx| {
                                this.sort_mode = this.sort_mode.next();
                                cx.notify();
                            }))
                            .child(self.sort_mode.label()),
                    )
                    .child(
                        div()
                            .flex()
                            .rounded(px(999.0))
                            .bg(theme.panel)
                            .border_1()
                            .border_color(theme.line_soft)
                            .overflow_hidden()
                            .child(
                                div()
                                    .id("lists-view-grid")
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .cursor_pointer()
                                    .bg(if self.grid_mode {
                                        theme.accent_soft
                                    } else {
                                        theme.panel
                                    })
                                    .text_xs()
                                    .text_color(if self.grid_mode {
                                        theme.text
                                    } else {
                                        theme.dim
                                    })
                                    .on_click(cx.listener(|this, _ev, _win, cx| {
                                        this.grid_mode = true;
                                        cx.notify();
                                    }))
                                    .child("Сетка"),
                            )
                            .child(
                                div()
                                    .id("lists-view-list")
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .cursor_pointer()
                                    .bg(if !self.grid_mode {
                                        theme.accent_soft
                                    } else {
                                        theme.panel
                                    })
                                    .text_xs()
                                    .text_color(if !self.grid_mode {
                                        theme.text
                                    } else {
                                        theme.dim
                                    })
                                    .on_click(cx.listener(|this, _ev, _win, cx| {
                                        this.grid_mode = false;
                                        cx.notify();
                                    }))
                                    .child("Список"),
                            ),
                    ),
            )
            .child(div().flex().flex_wrap().gap(px(6.0)).children(tab_bar));

        let filtered = self.filtered_indices();

        let body = if filtered.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme.faint)
                .child("Список пуст.")
        } else if self.grid_mode {
            let row_count = filtered.len().div_ceil(GRID_COLUMNS);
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
                        "lists-grid",
                        row_count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _win, cx| {
                            let to_fetch: Vec<usize> = range
                                .clone()
                                .flat_map(|row_idx| {
                                    let s = row_idx * GRID_COLUMNS;
                                    let e = (s + GRID_COLUMNS).min(filtered.len());
                                    filtered[s..e].iter().copied()
                                })
                                .collect();
                            if !to_fetch.is_empty() {
                                let weak = cx.weak_entity();
                                cx.defer(move |cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        for entry_idx in to_fetch {
                                            this.ensure_thumb(entry_idx, cx);
                                        }
                                    });
                                });
                            }

                            range
                                .map(|row_idx| {
                                    let start = row_idx * GRID_COLUMNS;
                                    let end = (start + GRID_COLUMNS).min(filtered.len());
                                    let tiles = filtered[start..end].iter().filter_map(|&entry_idx| {
                                        let row = this.table.get(entry_idx)?;
                                        let media_id = row.media_id;
                                        let id_usize = usize::try_from(media_id.get()).unwrap_or(0);
                                        let display_title = row.display_title(this.prefer_russian);
                                        let title_label = if display_title.is_empty() {
                                            SharedString::from(format!("Media #{media_id}"))
                                        } else {
                                            SharedString::from(display_title.to_owned())
                                        };
                                        let ep_label = match row.episodes {
                                            Some(total) => format!("{} / {} эп.", row.progress, total),
                                            None => format!("{} эп.", row.progress),
                                        };
                                        let score_badge = row.score.map(|s| {
                                            SharedString::from(format!(
                                                "★ {:.1}",
                                                f32::from(s.get()) / 10.0
                                            ))
                                        });
                                        let thumb = this.thumbs.get(&media_id).cloned();
                                        let poster_img = if let Some(poster) = thumb {
                                            img(ImageSource::Render(poster))
                                                .w_full()
                                                .h_full()
                                                .object_fit(ObjectFit::Cover)
                                                .into_any_element()
                                        } else {
                                            div()
                                                .w_full()
                                                .h_full()
                                                .bg(theme.panel_2)
                                                .into_any_element()
                                        };

                                        let mal_id = row.mal_id;
                                        let raw_title = SmolStr::new(row.title);
                                        let cover_url = row.thumb_url.cloned();
                                        let st_label = status_label_ru(row.status);

                                        Some(
                                            div()
                                                .id(("list-tile", id_usize))
                                                .w(px(172.0))
                                                .h(px(304.0))
                                                .cursor_pointer()
                                                .flex()
                                                .flex_col()
                                                .on_click(cx.listener(move |_this, _ev, _win, cx| {
                                                    cx.emit(CardSelected {
                                                        media_id,
                                                        mal_id,
                                                        title: raw_title.clone(),
                                                        cover_url: cover_url.clone(),
                                                    });
                                                }))
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .h(px(248.0))
                                                        .rounded(px(14.0))
                                                        .border_1()
                                                        .border_color(theme.line_soft)
                                                        .overflow_hidden()
                                                        .relative()
                                                        .child(poster_img)
                                                        .when_some(score_badge, |el, sc| {
                                                            el.child(
                                                                div()
                                                                    .absolute()
                                                                    .top(px(8.0))
                                                                    .left(px(8.0))
                                                                    .px(px(7.0))
                                                                    .py(px(2.0))
                                                                    .rounded(px(999.0))
                                                                    .bg(theme.veil)
                                                                    .text_xs()
                                                                    .text_color(theme.text)
                                                                    .child(sc),
                                                            )
                                                        })
                                                        .child(
                                                            div()
                                                                .absolute()
                                                                .bottom_0()
                                                                .left_0()
                                                                .right_0()
                                                                .px(px(8.0))
                                                                .py(px(6.0))
                                                                .bg(theme.veil)
                                                                .flex()
                                                                .items_center()
                                                                .justify_between()
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .text_color(theme.text)
                                                                        .child(ep_label),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .text_color(theme.sakura)
                                                                        .child("▶"),
                                                                ),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .pt(px(6.0))
                                                        .px(px(2.0))
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(2.0))
                                                        .child(
                                                            div()
                                                                .text_sm()
                                                                .text_color(theme.text)
                                                                .truncate()
                                                                .child(title_label),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(theme.dim)
                                                                .child(st_label),
                                                        ),
                                                ),
                                        )
                                    });

                                    div()
                                        .w_full()
                                        .h(px(316.0))
                                        .flex()
                                        .gap(px(14.0))
                                        .pb(px(12.0))
                                        .children(tiles)
                                })
                                .collect()
                        }),
                    )
                    .track_scroll(scroll_handle)
                    .size_full(),
                )
        } else {
            let count = filtered.len();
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
                        "lists-rows",
                        count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _win, cx| {
                            let to_fetch: Vec<usize> = range
                                .clone()
                                .filter_map(|r| filtered.get(r).copied())
                                .collect();
                            if !to_fetch.is_empty() {
                                let weak = cx.weak_entity();
                                cx.defer(move |cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        for entry_idx in to_fetch {
                                            this.ensure_thumb(entry_idx, cx);
                                        }
                                    });
                                });
                            }
                            range
                                .filter_map(|row_idx| {
                                    let entry_idx = *filtered.get(row_idx)?;
                                    let row = this.table.get(entry_idx)?;
                                    let media_id = row.media_id;
                                    let next_status = next_watch_status(row.status);
                                    let id_usize = usize::try_from(media_id.get()).unwrap_or(0);
                                    let display_title = row.display_title(this.prefer_russian);
                                    let title_label = if display_title.is_empty() {
                                        SharedString::from(format!("Media #{media_id}"))
                                    } else {
                                        SharedString::from(display_title.to_owned())
                                    };
                                    let ep_label = match row.episodes {
                                        Some(total) => format!("{} / {} эп.", row.progress, total),
                                        None => format!("{} эп.", row.progress),
                                    };
                                    let thumb = this.thumbs.get(&media_id).cloned();

                                    let thumb_el = if let Some(poster) = thumb {
                                        div()
                                            .w(px(36.0))
                                            .h(px(50.0))
                                            .rounded(px(6.0))
                                            .overflow_hidden()
                                            .child(
                                                img(ImageSource::Render(poster))
                                                    .w_full()
                                                    .h_full()
                                                    .object_fit(ObjectFit::Cover),
                                            )
                                    } else {
                                        div()
                                            .w(px(36.0))
                                            .h(px(50.0))
                                            .rounded(px(6.0))
                                            .bg(theme.panel_2)
                                    };

                                    Some(
                                        div().w_full().h(px(74.0)).pb(px(8.0)).child(
                                            div()
                                                .px(px(12.0))
                                                .py(px(8.0))
                                                .rounded(px(12.0))
                                                .bg(theme.panel)
                                                .border_1()
                                                .border_color(theme.line_soft)
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(12.0))
                                                .child(
                                                    div()
                                                        .id(("list-open", id_usize))
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(10.0))
                                                        .cursor_pointer()
                                                        .on_click(cx.listener({
                                                            let mal_id = row.mal_id;
                                                            let raw_title = SmolStr::new(row.title);
                                                            let cover_url = row.thumb_url.cloned();
                                                            move |_this, _ev, _win, cx| {
                                                                cx.emit(CardSelected {
                                                                    media_id,
                                                                    mal_id,
                                                                    title: raw_title.clone(),
                                                                    cover_url: cover_url.clone(),
                                                                });
                                                            }
                                                        }))
                                                        .child(thumb_el)
                                                        .child(
                                                            div()
                                                                .text_sm()
                                                                .text_color(theme.text)
                                                                .truncate()
                                                                .child(title_label),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(8.0))
                                                        .child(
                                                            div()
                                                                .id(("list-status", id_usize))
                                                                .px(px(8.0))
                                                                .py(px(4.0))
                                                                .rounded(px(999.0))
                                                                .bg(theme.panel_2)
                                                                .text_xs()
                                                                .text_color(theme.dim)
                                                                .cursor_pointer()
                                                                .on_click(cx.listener(
                                                                    move |this, _ev, _win, cx| {
                                                                        this.set_status(
                                                                            media_id,
                                                                            next_status,
                                                                            cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .child(status_label_ru(row.status)),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(theme.dim)
                                                                .child(ep_label),
                                                        )
                                                        .child(
                                                            div()
                                                                .id(("list-inc", id_usize))
                                                                .px(px(8.0))
                                                                .py(px(4.0))
                                                                .rounded(px(999.0))
                                                                .bg(theme.accent_soft)
                                                                .text_xs()
                                                                .text_color(theme.text)
                                                                .cursor_pointer()
                                                                .on_click(cx.listener(
                                                                    move |this, _ev, _win, cx| {
                                                                        this.increment_episode(
                                                                            media_id, cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .child("+1"),
                                                        )
                                                        .child(
                                                            div()
                                                                .id(("list-del", id_usize))
                                                                .px(px(8.0))
                                                                .py(px(4.0))
                                                                .rounded(px(999.0))
                                                                .bg(theme.bg)
                                                                .border_1()
                                                                .border_color(theme.line_soft)
                                                                .text_xs()
                                                                .text_color(theme.bad)
                                                                .cursor_pointer()
                                                                .on_click(cx.listener(
                                                                    move |this, _ev, _win, cx| {
                                                                        this.delete_entry(
                                                                            media_id, cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .child("Удалить"),
                                                        ),
                                                ),
                                        ),
                                    )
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
            .child(top_controls)
            .child(body)
    }
}

const fn status_label_ru(status: WatchStatus) -> SharedString {
    match status {
        WatchStatus::Watching => SharedString::new_static("Смотрю"),
        WatchStatus::Completed => SharedString::new_static("Просмотрено"),
        WatchStatus::Paused => SharedString::new_static("Отложено"),
        WatchStatus::Dropped => SharedString::new_static("Брошено"),
        WatchStatus::Planning => SharedString::new_static("В планах"),
        WatchStatus::Repeating => SharedString::new_static("Пересматриваю"),
    }
}

const fn next_watch_status(status: WatchStatus) -> WatchStatus {
    match status {
        WatchStatus::Planning => WatchStatus::Watching,
        WatchStatus::Watching => WatchStatus::Completed,
        WatchStatus::Completed => WatchStatus::Paused,
        WatchStatus::Paused => WatchStatus::Dropped,
        WatchStatus::Dropped | WatchStatus::Repeating => WatchStatus::Planning,
    }
}
