use std::collections::HashMap;
use std::sync::Arc;

use aniwatch_core::CoreCommand;
use aniwatch_types::soa::CollectionTable;
use aniwatch_types::{ImageId, ImageKey, ImageVariant, LoadPriority, MediaId, WatchStatus};
use gpui::{
    Context, EventEmitter, ImageSource, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, StyledImage, Task,
    UniformListScrollHandle, Window, div, img, px, uniform_list,
};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::image_cache::DecodedImageKey;
use crate::runtime::{CoreBridge, ImageDecodeRequest};
use crate::theme::Theme;
use crate::views::card::CardSelected;

const LIST_THUMB_W: u16 = 72;
const LIST_THUMB_H: u16 = 100;

/// Offline-first My Lists view backed by SoA `CollectionTable` with cached poster thumbnails.
pub struct ListsView {
    bridge: CoreBridge,
    theme: Theme,
    table: CollectionTable,
    prefer_russian: bool,
    active_tab: Option<WatchStatus>,
    thumbs: HashMap<MediaId, Arc<RenderImage>>,
    inflight: HashMap<MediaId, (CancellationToken, Task<()>)>,
    scroll_handle: UniformListScrollHandle,
}

impl EventEmitter<CardSelected> for ListsView {}

impl ListsView {
    pub fn new(bridge: CoreBridge, theme: Theme, prefer_russian: bool, _cx: &mut Context<Self>) -> Self {
        let table = bridge.core().load_collection_table().unwrap_or_default();
        Self {
            bridge,
            theme,
            table,
            prefer_russian,
            active_tab: Some(WatchStatus::Watching),
            thumbs: HashMap::new(),
            inflight: HashMap::new(),
            scroll_handle: UniformListScrollHandle::default(),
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

    fn filtered_indices(&self) -> Vec<usize> {
        self.table.filter_by_status(self.active_tab)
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

        let key = DecodedImageKey {
            key: ImageKey {
                id: ImageId::new(media_id.as_nonzero()),
                variant: ImageVariant::Thumb,
            },
            target_width: LIST_THUMB_W,
            target_height: LIST_THUMB_H,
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

impl Render for ListsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let active_tab = self.active_tab;

        let tabs: [(Option<WatchStatus>, &'static str); 6] = [
            (None, "All"),
            (Some(WatchStatus::Watching), "Watching"),
            (Some(WatchStatus::Completed), "Completed"),
            (Some(WatchStatus::Planning), "Planned"),
            (Some(WatchStatus::Paused), "Paused"),
            (Some(WatchStatus::Dropped), "Dropped"),
        ];

        let tab_bar = tabs.into_iter().enumerate().map(|(idx, (status_opt, label))| {
            let is_active = active_tab == status_opt;
            div()
                .id(("list-tab", idx))
                .px(px(10.0))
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
                    this.active_tab = status_opt;
                    cx.notify();
                }))
                .child(label)
        });

        let filtered = self.filtered_indices();

        let body = if filtered.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme.text_muted)
                .child("No entries in this list.")
        } else {
            let count = filtered.len();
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
                                    Some(total) => format!("ep {}/{}", row.progress, total),
                                    None => format!("ep {}", row.progress),
                                };
                                let thumb = this.thumbs.get(&media_id).cloned();

                                let thumb_el = if let Some(poster) = thumb {
                                    div()
                                        .w(px(36.0))
                                        .h(px(50.0))
                                        .rounded(px(4.0))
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
                                        .rounded(px(4.0))
                                        .bg(theme.placeholder)
                                };

                                Some(
                                    div().w_full().h(px(74.0)).pb(px(8.0)).child(
                                        div()
                                            .px(px(12.0))
                                            .py(px(8.0))
                                            .rounded(px(8.0))
                                            .bg(theme.bg_surface)
                                            .border_1()
                                            .border_color(theme.border)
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
                                                        move |_this, _ev, _win, cx| {
                                                            cx.emit(CardSelected {
                                                                media_id,
                                                                mal_id,
                                                                title: raw_title.clone(),
                                                                cover_url: None,
                                                            });
                                                        }
                                                    }))
                                                    .child(thumb_el)
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .text_color(theme.text_primary)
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
                                                            .rounded(px(4.0))
                                                            .bg(theme.badge_bg)
                                                            .text_xs()
                                                            .text_color(theme.text_secondary)
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(move |this, _ev, _win, cx| {
                                                                this.set_status(media_id, next_status, cx);
                                                            }))
                                                            .child(status_label(row.status)),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme.text_secondary)
                                                            .child(ep_label),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(("list-inc", id_usize))
                                                            .px(px(8.0))
                                                            .py(px(4.0))
                                                            .rounded(px(4.0))
                                                            .bg(theme.accent_muted)
                                                            .text_xs()
                                                            .text_color(theme.text_primary)
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(move |this, _ev, _win, cx| {
                                                                this.increment_episode(media_id, cx);
                                                            }))
                                                            .child("+1"),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(("list-del", id_usize))
                                                            .px(px(8.0))
                                                            .py(px(4.0))
                                                            .rounded(px(4.0))
                                                            .bg(theme.bg_app)
                                                            .border_1()
                                                            .border_color(theme.border)
                                                            .text_xs()
                                                            .text_color(theme.status_offline)
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(move |this, _ev, _win, cx| {
                                                                this.delete_entry(media_id, cx);
                                                            }))
                                                            .child("Remove"),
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
            .child(div().p(px(16.0)).flex().gap(px(8.0)).children(tab_bar))
            .child(body)
    }
}

const fn status_label(status: WatchStatus) -> SharedString {
    match status {
        WatchStatus::Watching => SharedString::new_static("Watching"),
        WatchStatus::Completed => SharedString::new_static("Completed"),
        WatchStatus::Paused => SharedString::new_static("Paused"),
        WatchStatus::Dropped => SharedString::new_static("Dropped"),
        WatchStatus::Planning => SharedString::new_static("Planned"),
        WatchStatus::Repeating => SharedString::new_static("Repeating"),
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
