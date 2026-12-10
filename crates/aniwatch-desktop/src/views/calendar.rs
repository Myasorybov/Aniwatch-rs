use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use aniwatch_types::soa::AiringTable;
use aniwatch_types::{ImageId, ImageKey, ImageVariant, LoadPriority, MediaId};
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

const CALENDAR_THUMB_W: u16 = 96;
const CALENDAR_THUMB_H: u16 = 136;

enum CalendarRow {
    DayHeader(SharedString),
    Entry(usize),
}

/// Virtualized Airing Calendar grouped by day with off-thread poster thumbnails.
pub struct CalendarView {
    bridge: CoreBridge,
    theme: Theme,
    table: AiringTable,
    prefer_russian: bool,
    rows: Vec<CalendarRow>,
    thumbs: HashMap<MediaId, Arc<RenderImage>>,
    inflight: HashMap<MediaId, (CancellationToken, Task<()>)>,
    scroll_handle: UniformListScrollHandle,
}

impl EventEmitter<CardSelected> for CalendarView {}

impl CalendarView {
    pub fn new(bridge: CoreBridge, theme: Theme, prefer_russian: bool, _cx: &mut Context<Self>) -> Self {
        Self {
            bridge,
            theme,
            table: AiringTable::new(),
            prefer_russian,
            rows: Vec::new(),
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

    pub fn set_airing(&mut self, mut table: AiringTable, prefer_russian: bool, cx: &mut Context<Self>) {
        table.sort_by_airing_at();
        self.prefer_russian = prefer_russian;
        self.table = table;
        self.rebuild_rows();
        self.cancel_all_thumbs();
        cx.notify();
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let now_sec = current_unix_sec();
        let today_day = now_sec.div_euclid(86_400);
        let mut last_bucket: Option<i64> = None;

        for idx in 0..self.table.len() {
            let airing_sec = self.table.airing_at_secs[idx];
            let day_idx = airing_sec.div_euclid(86_400);
            if last_bucket != Some(day_idx) {
                last_bucket = Some(day_idx);
                self.rows
                    .push(CalendarRow::DayHeader(day_label(day_idx - today_day, airing_sec)));
            }
            self.rows.push(CalendarRow::Entry(idx));
        }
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
            target_width: CALENDAR_THUMB_W,
            target_height: CALENDAR_THUMB_H,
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
                    target_width: CALENDAR_THUMB_W,
                    target_height: CALENDAR_THUMB_H,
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

impl Drop for CalendarView {
    fn drop(&mut self) {
        self.cancel_all_thumbs();
    }
}

impl Render for CalendarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        if self.rows.is_empty() {
            return div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme.faint)
                .child("Нет данных о расписании выхода.");
        }

        let now_sec = current_unix_sec();
        let count = self.rows.len();
        let scroll_handle = self.scroll_handle.clone();

        div()
            .size_full()
            .min_h_0()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .overflow_hidden()
            .child(
                div()
                    .text_lg()
                    .text_color(theme.text)
                    .child("Календарь выхода"),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(
                        uniform_list(
                            "calendar-rows",
                            count,
                            cx.processor(move |this, range: std::ops::Range<usize>, _win, cx| {
                                let to_fetch: Vec<usize> = range
                                    .clone()
                                    .filter_map(|r| match this.rows.get(r)? {
                                        CalendarRow::Entry(idx) => Some(*idx),
                                        CalendarRow::DayHeader(_) => None,
                                    })
                                    .collect();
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
                                    .filter_map(|row_idx| match this.rows.get(row_idx)? {
                                        CalendarRow::DayHeader(label) => Some(
                                            div()
                                                .w_full()
                                                .h(px(84.0))
                                                .flex()
                                                .items_end()
                                                .pb(px(6.0))
                                                .text_xs()
                                                .text_color(theme.accent)
                                                .child(label.clone())
                                                .into_any_element(),
                                        ),
                                        CalendarRow::Entry(idx) => {
                                            let idx = *idx;
                                            let entry = this.table.get(idx)?;
                                    let media_id = entry.media_id;
                                    let id_usize = usize::try_from(media_id.get()).unwrap_or(0);
                                    let title = entry.display_title(this.prefer_russian);
                                    let title_label = if title.is_empty() {
                                        SharedString::from(format!("Media #{media_id}"))
                                    } else {
                                        SharedString::from(title.to_owned())
                                    };
                                    let rel = relative_airing_time(entry.airing_at_sec, now_sec);
                                    let thumb = this.thumbs.get(&media_id).cloned();

                                    let thumb_el = if let Some(poster) = thumb {
                                        div()
                                            .w(px(44.0))
                                            .h(px(62.0))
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
                                            .w(px(44.0))
                                            .h(px(62.0))
                                            .rounded(px(6.0))
                                            .bg(theme.panel_2)
                                    };

                                    Some(
                                        div()
                                            .id(("cal-entry", id_usize))
                                            .w_full()
                                            .h(px(84.0))
                                            .pb(px(6.0))
                                            .cursor_pointer()
                                            .on_click(cx.listener({
                                                let raw_title = SmolStr::new(entry.title);
                                                move |_this, _ev, _win, cx| {
                                                    cx.emit(CardSelected {
                                                        media_id,
                                                        mal_id: None,
                                                        title: raw_title.clone(),
                                                        cover_url: None,
                                                    });
                                                }
                                            }))
                                            .child(
                                                div()
                                                    .px(px(10.0))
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
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(10.0))
                                                            .child(thumb_el)
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .flex_col()
                                                                    .gap(px(4.0))
                                                                    .child(
                                                                        div()
                                                                            .text_sm()
                                                                            .text_color(
                                                                                theme.text,
                                                                            )
                                                                            .truncate()
                                                                            .child(title_label),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .px(px(6.0))
                                                                            .py(px(2.0))
                                                                            .rounded(px(4.0))
                                                                            .bg(theme.panel_2)
                                                                            .text_xs()
                                                                            .text_color(
                                                                                theme.dim,
                                                                            )
                                                                            .child(format!(
                                                                                "Серия {}",
                                                                                entry.episode.get()
                                                                            )),
                                                                    ),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme.dim)
                                                            .child(rel),
                                                    ),
                                            )
                                            .into_any_element(),
                                    )
                                }
                            })
                            .collect()
                    }),
                )
                .track_scroll(scroll_handle)
                .size_full(),
                    ),
            )
    }
}

fn current_unix_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn day_label(delta_days: i64, unix_sec: i64) -> SharedString {
    match delta_days {
        d if d < 0 => SharedString::new_static("Earlier"),
        0 => SharedString::new_static("Today"),
        1 => SharedString::new_static("Tomorrow"),
        _ => {
            // Unix epoch 1970-01-01 was a Thursday (index 3 in Mon=0..Sun=6).
            let weekday = (unix_sec.div_euclid(86_400) + 3).rem_euclid(7);
            match weekday {
                0 => SharedString::new_static("Monday"),
                1 => SharedString::new_static("Tuesday"),
                2 => SharedString::new_static("Wednesday"),
                3 => SharedString::new_static("Thursday"),
                4 => SharedString::new_static("Friday"),
                5 => SharedString::new_static("Saturday"),
                _ => SharedString::new_static("Sunday"),
            }
        }
    }
}

#[must_use]
pub fn relative_airing_time(airing_at_sec: i64, now_sec: i64) -> SharedString {
    let diff = airing_at_sec - now_sec;
    if diff <= 0 {
        return SharedString::new_static("вышла");
    }
    let mins = diff / 60;
    if mins < 60 {
        return SharedString::from(format!("через {} мин", mins.max(1)));
    }
    let hours = mins / 60;
    if hours < 48 {
        return SharedString::from(format!("через {hours} ч"));
    }
    let days = hours / 24;
    SharedString::from(format!("через {days} д"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_time_formats_past_minutes_hours_days() {
        assert_eq!(relative_airing_time(100, 200).as_ref(), "вышла");
        assert_eq!(relative_airing_time(1000, 100).as_ref(), "через 15 мин");
        assert_eq!(relative_airing_time(7300, 100).as_ref(), "через 2 ч");
        assert_eq!(relative_airing_time(260_000, 100).as_ref(), "через 3 д");
    }
}
