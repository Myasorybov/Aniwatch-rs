use std::sync::Arc;
use std::time::Duration;

use aniwatch_core::events::PrefetchTarget;
use aniwatch_core::{CoreCommand, ImageTarget};
use aniwatch_types::soa::MediaCardRef;
use aniwatch_types::{
    ImageId, ImageKey, ImageVariant, LoadPriority, MalId, MediaFormat, MediaId, SafeImageUrl,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, EventEmitter, ImageSource, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, StyledImage, Task,
    Window, div, img, px,
};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::image_cache::DecodedImageKey;
use crate::runtime::{CoreBridge, ImageDecodeRequest};
use crate::theme::Theme;

const CARD_DECODE_WIDTH: u16 = 344;
const CARD_DECODE_HEIGHT: u16 = 496;
const HOVER_PREFETCH_DEBOUNCE_MS: u64 = 120;

#[derive(Clone, Debug)]
pub struct CardSelected {
    pub media_id: MediaId,
    pub mal_id: Option<MalId>,
    pub title: SmolStr,
    pub cover_url: Option<SafeImageUrl>,
}

/// Fine-grained Animori full-bleed poster tile (`172x304`px).
pub struct MediaCardView {
    pub id: MediaId,
    mal_id: Option<MalId>,
    raw_title: SmolStr,
    title: SharedString,
    subtitle: SharedString,
    score_badge: Option<SharedString>,
    episodes_badge: Option<SharedString>,
    image_target: ImageTarget,
    poster: Option<Arc<RenderImage>>,
    decode_task: Option<Task<()>>,
    hover_prefetch_task: Option<Task<()>>,
    cancel_token: Option<CancellationToken>,
    bridge: CoreBridge,
    theme: Theme,
}

impl EventEmitter<CardSelected> for MediaCardView {}

impl MediaCardView {
    #[must_use]
    pub fn from_ref(
        card: MediaCardRef<'_>,
        prefer_russian: bool,
        bridge: CoreBridge,
        theme: Theme,
    ) -> Self {
        let display_title = card.display_title(prefer_russian);
        let fmt_ru = format_label_ru(card.format);
        let subtitle = match card.year {
            Some(year) => SharedString::from(format!("{fmt_ru} · {year}")),
            None => fmt_ru,
        };
        Self {
            id: card.id,
            mal_id: card.mal_id,
            raw_title: SmolStr::new(card.title),
            title: SharedString::from(display_title.to_owned()),
            subtitle,
            score_badge: card
                .score
                .map(|s| SharedString::from(format!("★ {:.1}", f32::from(s.get()) / 10.0))),
            episodes_badge: card
                .episodes
                .map(|ep| SharedString::from(format!("{ep} эп."))),
            image_target: ImageTarget {
                media_id: card.id,
                thumb_url: card.thumb_url.cloned(),
                cover_url: card.cover_url.cloned(),
                banner_url: None,
            },
            poster: None,
            decode_task: None,
            hover_prefetch_task: None,
            cancel_token: None,
            bridge,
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

        let upscale = bridge
            .core()
            .get_settings()
            .is_ok_and(|s| s.enable_ncnn_upscale);
        let key = DecodedImageKey {
            key: ImageKey {
                id: ImageId::new(self.id.as_nonzero()),
                variant,
            },
            target_width: CARD_DECODE_WIDTH,
            target_height: CARD_DECODE_HEIGHT,
            upscaled: upscale,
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
                    upscale,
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
        self.hover_prefetch_task = None;
    }

    fn dispatch_hover_prefetch(&self) {
        self.bridge
            .dispatch(CoreCommand::PrefetchMedia(Box::new(PrefetchTarget {
                media_id: self.id,
                mal_id: self.mal_id,
                title: self.raw_title.clone(),
                cover_url: self.image_target.cover_url.clone(),
            })));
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

        let poster_img = if let Some(poster) = &self.poster {
            img(ImageSource::Render(Arc::clone(poster)))
                .w_full()
                .h_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element()
        } else {
            div()
                .w_full()
                .h_full()
                .bg(theme.panel_2)
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(theme.faint)
                .child("...")
                .into_any_element()
        };

        let poster_box = div()
            .w_full()
            .h(px(248.0))
            .rounded(px(14.0))
            .border_1()
            .border_color(theme.line_soft)
            .overflow_hidden()
            .relative()
            .child(poster_img)
            .when_some(self.score_badge.clone(), |el, score| {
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
                        .child(score),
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
                            .child(self.episodes_badge.clone().unwrap_or_else(|| SharedString::new_static(""))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.sakura)
                            .child("▶"),
                    ),
            );

        div()
            .id(("media-card", usize::try_from(self.id.get()).unwrap_or(0)))
            .w(px(172.0))
            .h(px(304.0))
            .cursor_pointer()
            .flex()
            .flex_col()
            .on_hover(cx.listener(|this, hovered: &bool, _win, cx| {
                if *hovered {
                    this.hover_prefetch_task = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(HOVER_PREFETCH_DEBOUNCE_MS))
                            .await;
                        let _ = this.update(cx, |card, _cx| {
                            card.dispatch_hover_prefetch();
                        });
                    }));
                } else {
                    this.hover_prefetch_task = None;
                }
            }))
            .on_click(cx.listener(|this, _event, _window, cx| {
                this.hover_prefetch_task = None;
                cx.emit(CardSelected {
                    media_id: this.id,
                    mal_id: this.mal_id,
                    title: this.raw_title.clone(),
                    cover_url: this.image_target.cover_url.clone(),
                });
            }))
            .child(poster_box)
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
                            .child(self.title.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.dim)
                            .truncate()
                            .child(self.subtitle.clone()),
                    ),
            )
    }
}

const fn format_label_ru(format: MediaFormat) -> SharedString {
    match format {
        MediaFormat::Tv => SharedString::new_static("ТВ"),
        MediaFormat::TvShort => SharedString::new_static("Короткометр."),
        MediaFormat::Movie => SharedString::new_static("Фильм"),
        MediaFormat::Special => SharedString::new_static("Спешл"),
        MediaFormat::Ova => SharedString::new_static("OVA"),
        MediaFormat::Ona => SharedString::new_static("ONA"),
        MediaFormat::Music => SharedString::new_static("Клип"),
        MediaFormat::Unknown => SharedString::new_static("Аниме"),
    }
}
