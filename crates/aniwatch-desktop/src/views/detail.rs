use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use aniwatch_core::CoreCommand;
use aniwatch_types::{CollectionEntry, ImageVariant, LoadPriority, MediaDetail, MediaId, WatchStatus};
use gpui::{
    Context, EventEmitter, ImageSource, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, StyledImage, Task,
    Window, div, img, px,
};
use tokio_util::sync::CancellationToken;

use crate::runtime::{CoreBridge, ImageDecodeRequest};
use crate::theme::Theme;

#[derive(Clone, Copy, Debug)]
pub struct DetailBack;

/// Media detail view with cover `RenderImage`, metadata, and My List editor.
pub struct DetailView {
    bridge: CoreBridge,
    theme: Theme,
    loading_id: Option<MediaId>,
    detail: Option<MediaDetail>,
    poster: Option<Arc<RenderImage>>,
    decode_task: Option<Task<()>>,
    cancel_token: Option<CancellationToken>,
    edit_status: WatchStatus,
    edit_progress: u16,
    in_collection: bool,
}

impl EventEmitter<DetailBack> for DetailView {}

impl DetailView {
    pub fn new(bridge: CoreBridge, theme: Theme, _cx: &mut Context<Self>) -> Self {
        Self {
            bridge,
            theme,
            loading_id: None,
            detail: None,
            poster: None,
            decode_task: None,
            cancel_token: None,
            edit_status: WatchStatus::Planning,
            edit_progress: 0,
            in_collection: false,
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn open_media(&mut self, media_id: MediaId, cx: &mut Context<Self>) {
        self.cancel_pending();
        self.loading_id = Some(media_id);
        self.detail = None;
        self.poster = None;
        if let Ok(entries) = self.bridge.core().list_collection() {
            if let Some(existing) = entries.into_iter().find(|e| e.media_id == media_id) {
                self.edit_status = existing.status;
                self.edit_progress = existing.progress;
                self.in_collection = true;
            } else {
                self.edit_status = WatchStatus::Planning;
                self.edit_progress = 0;
                self.in_collection = false;
            }
        }
        self.bridge.dispatch(CoreCommand::LoadDetail(media_id));
        cx.notify();
    }

    pub fn apply_detail(&mut self, detail: &MediaDetail, cx: &mut Context<Self>) {
        self.loading_id = None;
        self.detail = Some(detail.clone());
        if !self.in_collection {
            if let Some(status) = detail.card.watch_status {
                self.edit_status = status;
            }
        }

        let Some((variant, url)) = detail
            .card
            .cover_url
            .clone()
            .map(|u| (ImageVariant::Cover, u))
            .or_else(|| {
                detail
                    .card
                    .thumb_url
                    .clone()
                    .map(|u| (ImageVariant::Thumb, u))
            })
        else {
            cx.notify();
            return;
        };

        self.cancel_pending();
        let cancel = CancellationToken::new();
        self.cancel_token = Some(cancel.clone());
        let media_id = detail.card.id;
        let bridge = self.bridge.clone();
        let cache = bridge.image_cache().clone();

        self.decode_task = Some(cx.spawn(async move |this, cx| {
            let decoded = bridge
                .fetch_and_decode_image(ImageDecodeRequest {
                    media_id,
                    variant,
                    url,
                    priority: LoadPriority::Visible,
                    target_width: 440,
                    target_height: 620,
                    cancel,
                })
                .await;
            if let Some((key, render_img)) = decoded {
                let _ = cache.update(cx, |c, cx| {
                    c.insert(key, Arc::clone(&render_img), None, cx);
                });
                let _ = this.update(cx, |view, cx| {
                    view.poster = Some(render_img);
                    view.decode_task = None;
                    view.cancel_token = None;
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }

    fn save_collection(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else {
            return;
        };
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        let entry = CollectionEntry {
            media_id: detail.card.id,
            mal_id: detail.card.mal_id,
            status: self.edit_status,
            progress: self.edit_progress,
            score: detail.card.score,
            updated_at_ms: now_ms,
        };
        self.in_collection = true;
        self.bridge
            .dispatch(CoreCommand::UpsertCollection(Box::new(entry)));
        cx.notify();
    }

    fn remove_collection(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else {
            return;
        };
        self.in_collection = false;
        self.bridge
            .dispatch(CoreCommand::DeleteCollection(detail.card.id));
        cx.notify();
    }

    fn cancel_pending(&mut self) {
        if let Some(token) = self.cancel_token.take() {
            token.cancel();
        }
        self.decode_task = None;
    }
}

impl Drop for DetailView {
    fn drop(&mut self) {
        self.cancel_pending();
    }
}

impl Render for DetailView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;

        let back_btn = div()
            .id("detail-back")
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .bg(theme.bg_surface)
            .border_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.text_primary)
            .cursor_pointer()
            .on_click(cx.listener(|_this, _ev, _win, cx| {
                cx.emit(DetailBack);
            }))
            .child("<- Back");

        let Some(detail) = &self.detail else {
            let msg = match self.loading_id {
                Some(id) => format!("Loading details for Media #{id}..."),
                None => "Select an anime card to view details.".to_owned(),
            };
            return div()
                .flex_1()
                .h_full()
                .p(px(20.0))
                .flex()
                .flex_col()
                .gap(px(16.0))
                .child(div().flex().child(back_btn))
                .child(div().text_sm().text_color(theme.text_muted).child(msg));
        };

        let cover = if let Some(poster) = &self.poster {
            div()
                .w(px(220.0))
                .h(px(310.0))
                .rounded(px(8.0))
                .overflow_hidden()
                .border_1()
                .border_color(theme.border)
                .child(
                    img(ImageSource::Render(Arc::clone(poster)))
                        .w_full()
                        .h_full()
                        .object_fit(ObjectFit::Cover),
                )
        } else {
            div()
                .w(px(220.0))
                .h(px(310.0))
                .rounded(px(8.0))
                .bg(theme.placeholder)
                .border_1()
                .border_color(theme.border)
        };

        let statuses = [
            WatchStatus::Watching,
            WatchStatus::Planning,
            WatchStatus::Completed,
            WatchStatus::Paused,
            WatchStatus::Dropped,
        ];

        let status_buttons = statuses.into_iter().enumerate().map(|(idx, status)| {
            let selected = self.edit_status == status;
            div()
                .id(("detail-status", idx))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .bg(if selected {
                    theme.accent_muted
                } else {
                    theme.bg_surface
                })
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .text_color(theme.text_primary)
                .on_click(cx.listener(move |this, _ev, _win, cx| {
                    this.edit_status = status;
                    cx.notify();
                }))
                .child(watch_status_label(status))
        });

        let score_text = detail
            .card
            .score
            .map_or_else(|| "N/A".to_owned(), |s| format!("{:.1}", f32::from(s.get()) / 10.0));
        let eps_text = detail
            .card
            .episodes
            .map_or_else(|| "?".to_owned(), |e| e.to_string());

        div()
            .flex_1()
            .h_full()
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(div().flex().child(back_btn))
            .child(
                div()
                    .flex()
                    .gap(px(20.0))
                    .child(cover)
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .text_xl()
                                    .text_color(theme.text_primary)
                                    .child(SharedString::from(detail.card.title.as_str().to_owned())),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.text_secondary)
                                    .child(format!("Score: {score_text}  |  Episodes: {eps_text}")),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.text_secondary)
                                    .child(SharedString::from(detail.description.as_ref().to_owned())),
                            )
                            .child(
                                div()
                                    .pt(px(8.0))
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.0))
                                    .children(status_buttons),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .id("detail-ep-dec")
                                            .px(px(8.0))
                                            .py(px(4.0))
                                            .rounded(px(4.0))
                                            .bg(theme.bg_surface)
                                            .border_1()
                                            .border_color(theme.border)
                                            .text_xs()
                                            .text_color(theme.text_primary)
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _ev, _win, cx| {
                                                this.edit_progress = this.edit_progress.saturating_sub(1);
                                                cx.notify();
                                            }))
                                            .child("-1"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.text_primary)
                                            .child(format!("Episode: {}", self.edit_progress)),
                                    )
                                    .child(
                                        div()
                                            .id("detail-ep-inc")
                                            .px(px(8.0))
                                            .py(px(4.0))
                                            .rounded(px(4.0))
                                            .bg(theme.bg_surface)
                                            .border_1()
                                            .border_color(theme.border)
                                            .text_xs()
                                            .text_color(theme.text_primary)
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _ev, _win, cx| {
                                                this.edit_progress = this.edit_progress.saturating_add(1);
                                                cx.notify();
                                            }))
                                            .child("+1"),
                                    )
                                    .child(
                                        div()
                                            .id("detail-save")
                                            .px(px(12.0))
                                            .py(px(6.0))
                                            .rounded(px(6.0))
                                            .bg(theme.accent)
                                            .text_xs()
                                            .text_color(theme.text_primary)
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _ev, _win, cx| {
                                                this.save_collection(cx);
                                            }))
                                            .child(if self.in_collection {
                                                "Update List"
                                            } else {
                                                "Add to List"
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("detail-remove")
                                            .px(px(10.0))
                                            .py(px(6.0))
                                            .rounded(px(6.0))
                                            .bg(theme.bg_surface)
                                            .border_1()
                                            .border_color(theme.border)
                                            .text_xs()
                                            .text_color(theme.status_offline)
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _ev, _win, cx| {
                                                this.remove_collection(cx);
                                            }))
                                            .child("Remove"),
                                    ),
                            ),
                    ),
            )
    }
}

const fn watch_status_label(status: WatchStatus) -> SharedString {
    match status {
        WatchStatus::Watching => SharedString::new_static("Watching"),
        WatchStatus::Planning => SharedString::new_static("Planned"),
        WatchStatus::Completed => SharedString::new_static("Completed"),
        WatchStatus::Paused => SharedString::new_static("Paused"),
        WatchStatus::Dropped => SharedString::new_static("Dropped"),
        WatchStatus::Repeating => SharedString::new_static("Repeating"),
    }
}
