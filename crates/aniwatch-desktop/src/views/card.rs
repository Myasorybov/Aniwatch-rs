use std::sync::Arc;

use aniwatch_types::{MediaCard, MediaFormat, MediaId};
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, Entity, ImageSource, IntoElement, ObjectFit, ParentElement, Render, RenderImage,
    SharedString, Styled, StyledImage, Task, Window, div, img, px,
};

use crate::image_cache::{DecodedImageKey, L1ImageCache, decode_and_resize_to_render_image};
use crate::theme::Theme;

/// Fine-grained card entity so poster decode / hover updates notify only this card.
#[allow(dead_code)]
pub struct MediaCardView {
    pub id: MediaId,
    title: SharedString,
    format_badge: SharedString,
    score_badge: Option<SharedString>,
    episodes_badge: Option<SharedString>,
    poster: Option<Arc<RenderImage>>,
    decode_task: Option<Task<()>>,
    theme: Theme,
}

#[allow(dead_code)]
impl MediaCardView {
    #[must_use]
    pub fn new(card: &MediaCard, theme: Theme) -> Self {
        Self {
            id: card.id,
            title: SharedString::from(card.title.as_str().to_owned()),
            format_badge: format_label(card.format),
            score_badge: card
                .score
                .map(|s| SharedString::from(format!("{:.1}", f32::from(s.get()) / 10.0))),
            episodes_badge: card
                .episodes
                .map(|ep| SharedString::from(format!("{ep} ep"))),
            poster: None,
            decode_task: None,
            theme,
        }
    }

    pub fn update_card(&mut self, card: &MediaCard, cx: &mut Context<Self>) {
        self.id = card.id;
        self.title = SharedString::from(card.title.as_str().to_owned());
        self.format_badge = format_label(card.format);
        self.score_badge = card
            .score
            .map(|s| SharedString::from(format!("{:.1}", f32::from(s.get()) / 10.0)));
        self.episodes_badge = card
            .episodes
            .map(|ep| SharedString::from(format!("{ep} ep")));
        cx.notify();
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn set_poster(&mut self, image: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        self.poster = image;
        self.decode_task = None;
        cx.notify();
    }

    /// Cancels any stale decode task and decodes/resizes raw image bytes off-thread.
    pub fn request_decode_bytes(
        &mut self,
        key: DecodedImageKey,
        raw_bytes: Vec<u8>,
        cache: Entity<L1ImageCache>,
        cx: &mut Context<Self>,
    ) {
        if let Some(hit) = cache.update(cx, |c, _| c.get(&key)) {
            self.set_poster(Some(hit), cx);
            return;
        }

        let target_w = u32::from(key.target_width);
        let target_h = u32::from(key.target_height);

        // Replacing `self.decode_task` drops and cancels any previous in-flight decode.
        self.decode_task = Some(cx.spawn(async move |this, cx| {
            let decoded = cx
                .background_executor()
                .spawn(async move { decode_and_resize_to_render_image(&raw_bytes, target_w, target_h) })
                .await;

            if let Ok(render_img) = decoded {
                let _ = cache.update(cx, |c, cx| {
                    c.insert(key, Arc::clone(&render_img), None, cx);
                });
                let _ = this.update(cx, |view, cx| {
                    view.set_poster(Some(render_img), cx);
                });
            }
        }));
    }

    pub fn cancel_pending(&mut self) {
        self.decode_task = None;
    }
}

impl Render for MediaCardView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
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
            .w(px(176.0))
            .bg(theme.bg_surface)
            .border_1()
            .border_color(theme.border)
            .rounded(px(8.0))
            .overflow_hidden()
            .flex()
            .flex_col()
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

#[allow(dead_code)]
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
