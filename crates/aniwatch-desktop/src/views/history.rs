use std::collections::HashMap;
use std::sync::Arc;

use aniwatch_types::video::WatchHistoryEntry;
use aniwatch_types::{ImageId, ImageKey, ImageVariant, LoadPriority, MediaId};
use gpui::{
    Context, EventEmitter, ImageSource, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, StyledImage, Task,
    UniformListScrollHandle, Window, div, img, px, uniform_list,
};
use tokio_util::sync::CancellationToken;

use crate::image_cache::DecodedImageKey;
use crate::runtime::{CoreBridge, ImageDecodeRequest};
use crate::theme::Theme;
use crate::views::card::CardSelected;

const HISTORY_THUMB_W: u16 = 88;
const HISTORY_THUMB_H: u16 = 124;

/// Virtualized Animori Watch History screen backed by `WatchHistoryEntry`s.
pub struct HistoryView {
    bridge: CoreBridge,
    theme: Theme,
    prefer_russian: bool,
    entries: Vec<WatchHistoryEntry>,
    thumbs: HashMap<MediaId, Arc<RenderImage>>,
    inflight: HashMap<MediaId, (CancellationToken, Task<()>)>,
    scroll_handle: UniformListScrollHandle,
}

impl EventEmitter<CardSelected> for HistoryView {}

impl HistoryView {
    pub fn new(
        bridge: CoreBridge,
        theme: Theme,
        prefer_russian: bool,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            bridge,
            theme,
            prefer_russian,
            entries: Vec::new(),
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

    pub fn set_entries(&mut self, entries: Vec<WatchHistoryEntry>, cx: &mut Context<Self>) {
        self.entries = entries;
        self.cancel_all_thumbs();
        cx.notify();
    }

    fn ensure_thumb(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(item) = self.entries.get(idx) else {
            return;
        };
        let media_id = item.media_id;
        if self.thumbs.contains_key(&media_id) || self.inflight.contains_key(&media_id) {
            return;
        }
        let Some(url) = item.thumb_url.clone() else {
            return;
        };

        let key = DecodedImageKey {
            key: ImageKey {
                id: ImageId::new(media_id.as_nonzero()),
                variant: ImageVariant::Thumb,
            },
            target_width: HISTORY_THUMB_W,
            target_height: HISTORY_THUMB_H,
            upscaled: false,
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
                    target_width: HISTORY_THUMB_W,
                    target_height: HISTORY_THUMB_H,
                    upscale: false,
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
}

impl Drop for HistoryView {
    fn drop(&mut self) {
        self.cancel_all_thumbs();
    }
}

impl Render for HistoryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        if self.entries.is_empty() {
            return div()
                .size_full()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme.faint)
                .child("История просмотров пока пуста.");
        }

        let count = self.entries.len();
        let scroll = self.scroll_handle.clone();
        let prefer_ru = self.prefer_russian;

        div()
            .size_full()
            .min_h_0()
            .p(px(18.0))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(
                        uniform_list(
                            "history-rows",
                            count,
                            cx.processor(move |this, range: std::ops::Range<usize>, _win, cx| {
                                let to_fetch: Vec<usize> = range.clone().collect();
                                if !to_fetch.is_empty() {
                                    let weak = cx.weak_entity();
                                    cx.defer(move |cx| {
                                        let _ = weak.update(cx, |this, cx| {
                                            for idx in to_fetch {
                                                this.ensure_thumb(idx, cx);
                                            }
                                        });
                                    });
                                }

                                range
                                    .filter_map(|idx| {
                                        let item = this.entries.get(idx)?;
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
                                        let title_label = if title.is_empty() {
                                            SharedString::from(format!("Media #{media_id}"))
                                        } else {
                                            SharedString::from(title.to_owned())
                                        };
                                        let raw_title = item.title.clone();
                                        let thumb_url = item.thumb_url.clone();
                                        let ratio = if item.duration_sec > 0 {
                                            (item.position_sec as f32 / item.duration_sec as f32)
                                                .clamp(0.0, 1.0)
                                        } else {
                                            0.0
                                        };
                                        let bar_w = (ratio * 160.0).max(4.0);
                                        let time_str = format!(
                                            "{:02}:{:02} / {:02}:{:02}",
                                            item.position_sec / 60,
                                            item.position_sec % 60,
                                            item.duration_sec / 60,
                                            item.duration_sec % 60,
                                        );

                                        let thumb_el =
                                            if let Some(poster) = this.thumbs.get(&media_id).cloned()
                                            {
                                                div()
                                                    .w(px(44.0))
                                                    .h(px(62.0))
                                                    .rounded(px(8.0))
                                                    .overflow_hidden()
                                                    .child(
                                                        img(ImageSource::Render(poster))
                                                            .w_full()
                                                            .h_full()
                                                            .object_fit(ObjectFit::Cover),
                                                    )
                                            } else {
                                                div()
                                                    .w(px(44.0))
                                                    .h(px(62.0))
                                                    .rounded(px(8.0))
                                                    .bg(theme.panel_2)
                                            };

                                        Some(
                                            div().w_full().h(px(86.0)).pb(px(8.0)).child(
                                                div()
                                                    .id(("hist-row", id_usize))
                                                    .px(px(14.0))
                                                    .py(px(8.0))
                                                    .rounded(px(14.0))
                                                    .bg(theme.panel)
                                                    .border_1()
                                                    .border_color(theme.line_soft)
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap(px(12.0))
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
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(12.0))
                                                            .child(thumb_el)
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .flex_col()
                                                                    .gap(px(4.0))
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
                                                                            .child(format!(
                                                                                "Серия {}",
                                                                                item.episode.get()
                                                                            )),
                                                                    ),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .flex_col()
                                                            .items_end()
                                                            .gap(px(6.0))
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(theme.dim)
                                                                    .child(time_str),
                                                            )
                                                            .child(
                                                                div()
                                                                    .w(px(160.0))
                                                                    .h(px(5.0))
                                                                    .rounded(px(999.0))
                                                                    .bg(theme.panel_2)
                                                                    .overflow_hidden()
                                                                    .child(
                                                                        div()
                                                                            .h_full()
                                                                            .w(px(bar_w))
                                                                            .bg(theme.sakura),
                                                                    ),
                                                            ),
                                                    ),
                                            ),
                                        )
                                    })
                                    .collect()
                            }),
                        )
                        .track_scroll(scroll)
                        .size_full(),
                    ),
            )
    }
}
