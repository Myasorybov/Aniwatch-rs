use std::sync::Arc;

use aniwatch_core::ImageTarget;
use aniwatch_types::soa::MediaCardRef;
use aniwatch_types::{ImageId, ImageKey, ImageVariant, LoadPriority, MediaFormat, MediaId};
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, EventEmitter, ImageSource, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, StyledImage, Task,
    Window, div, img, px,
};
use tokio_util::sync::CancellationToken;

use crate::image_cache::DecodedImageKey;
use crate::runtime::{CoreBridge, ImageDecodeRequest};
use crate::theme::Theme;

const CARD_DECODE_WIDTH: u16 = 352;
const CARD_DECODE_HEIGHT: u16 = 480;

#[derive(Clone, Copy, Debug)]
pub struct CardSelected(pub MediaId);

/// Fine-grained card entity so poster decode / hover updates notify only this card.
pub struct MediaCardView {
    pub id: MediaId,
    title: SharedString,
    format_badge: SharedString,
    score_badge: Option<SharedString>,
    episodes_badge: Option<SharedString>,
    image_target: ImageTarget,
    poster: Option<Arc<RenderImage>>,
    decode_task: Option<Task<()>>,
    cancel_token: Option<CancellationToken>,
    theme: Theme,
}

impl EventEmitter<CardSelected> for MediaCardView {}

impl MediaCardView {
    #[must_use]
    pub fn from_ref(card: MediaCardRef<'_>, prefer_russian: bool, theme: Theme) -> Self {
        let display_title = card.display_title(prefer_russian);
        Self {
            id: card.id,
            title: SharedString::from(display_title.to_owned()),
            format_badge: format_label(card.format),
            score_badge: card
                .score
                .map(|s| SharedString::from(format!("{:.1}", f32::from(s.get()) / 10.0))),
            episodes_badge: card
                .episodes
                .map(|ep| SharedString::from(format!("{ep} ep"))),
            image_target: ImageTarget {
                media_id: card.id,
                thumb_url: card.thumb_url.cloned(),
                cover_url: card.cover_url.cloned(),
                banner_url: None,
            },
            poster: None,
            decode_task: None,
            cancel_token: None,
            theme,
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn set_title(&mut self, title: &str, cx: &mut Context<Self>) {
        self.title = SharedString::from(title.to_owned());
        cx.notify();
    }

    pub fn set_poster(&mut self, image: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        self.poster = image;
        self.decode_task = None;
        self.cancel_token = None;
        cx.notify();
    }

    /// Requests the card's poster via `CoreBridge` (L1 -> L2 BlobStore -> L3 Net),
    /// preferring the smallest variant (`Thumb` -> `Cover`) first.
    pub fn ensure_poster(
        &mut self,
        bridge: &CoreBridge,
        priority: LoadPriority,
        cx: &mut Context<Self>,
    ) {
        if self.poster.is_some() || self.decode_task.is_some() {
            return;
        }

        let Some((variant, url)) = self
            .image_target
            .thumb_url
            .clone()
            .map(|u| (ImageVariant::Thumb, u))
            .or_else(|| {
                self.image_target
                    .cover_url
                    .clone()
                    .map(|u| (ImageVariant::Cover, u))
            })
        else {
            return;
        };

        let key = DecodedImageKey {
            key: ImageKey {
                id: ImageId::new(self.id.as_nonzero()),
                variant,
            },
            target_width: CARD_DECODE_WIDTH,
            target_height: CARD_DECODE_HEIGHT,
        };

        let cache = bridge.image_cache().clone();
        if let Some(hit) = cache.update(cx, |c, _| c.get(&key)) {
            self.poster = Some(hit);
            cx.notify();
            return;
        }

        let cancel = CancellationToken::new();
        self.cancel_token = Some(cancel.clone());
        let media_id = self.id;
        let bridge = bridge.clone();

        self.decode_task = Some(cx.spawn(async move |this, cx| {
            let decoded = bridge
                .fetch_and_decode_image(ImageDecodeRequest {
                    media_id,
                    variant,
                    url,
                    priority,
                    target_width: CARD_DECODE_WIDTH,
                    target_height: CARD_DECODE_HEIGHT,
                    cancel,
                })
                .await;

            if let Some((decoded_key, render_img)) = decoded {
                let _ = cache.update(cx, |c, cx| {
                    c.insert(decoded_key, Arc::clone(&render_img), None, cx);
                });
                let _ = this.update(cx, |view, cx| {
                    view.set_poster(Some(render_img), cx);
                });
            } else {
                let _ = this.update(cx, |view, _cx| {
                    view.decode_task = None;
                    view.cancel_token = None;
                });
            }
        }));
    }

    pub fn cancel_pending(&mut self) {
        if let Some(token) = self.cancel_token.take() {
            token.cancel();
        }
        self.decode_task = None;
    }
}

impl Drop for MediaCardView {
    fn drop(&mut self) {
        self.cancel_pending();
    }
}

impl Render for MediaCardView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;

        let cover = if let Some(poster) = &self.poster {
            div().w_full().h(px(240.0)).overflow_hidden().child(
                img(ImageSource::Render(Arc::clone(poster)))
                    .w_full()
                    .h_full()
                    .object_fit(ObjectFit::Cover),
            )
        } else {
            div()
                .w_full()
                .h(px(240.0))
                .bg(theme.placeholder)
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(theme.text_muted)
                .child("...")
        };

        div()
            .id(("media-card", usize::try_from(self.id.get()).unwrap_or(0)))
            .w(px(176.0))
            .h(px(312.0))
            .bg(theme.bg_surface)
            .border_1()
            .border_color(theme.border)
            .rounded(px(8.0))
            .overflow_hidden()
            .cursor_pointer()
            .flex()
            .flex_col()
            .on_click(cx.listener(|this, _event, _window, cx| {
                cx.emit(CardSelected(this.id));
            }))
            .child(cover)
            .child(
                div()
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.text_primary)
                            .truncate()
                            .child(self.title.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .text_color(theme.text_secondary)
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(theme.badge_bg)
                                    .child(self.format_badge.clone()),
                            )
                            .when_some(self.score_badge.clone(), |el, score| {
                                el.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(theme.accent_muted)
                                        .text_color(theme.text_primary)
                                        .child(score),
                                )
                            })
                            .when_some(self.episodes_badge.clone(), |el, eps| el.child(eps)),
                    ),
            )
    }
}

const fn format_label(format: MediaFormat) -> SharedString {
    match format {
        MediaFormat::Tv => SharedString::new_static("TV"),
        MediaFormat::TvShort => SharedString::new_static("Short"),
        MediaFormat::Movie => SharedString::new_static("Movie"),
        MediaFormat::Special => SharedString::new_static("Special"),
        MediaFormat::Ova => SharedString::new_static("OVA"),
        MediaFormat::Ona => SharedString::new_static("ONA"),
        MediaFormat::Music => SharedString::new_static("Music"),
        MediaFormat::Unknown => SharedString::new_static("Anime"),
    }
}
