use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use aniwatch_core::CoreCommand;
use aniwatch_types::soa::EpisodeTable;
use aniwatch_types::video::{ResolvedStream, TranslationOption, VideoQuality, VideoSourceKind};
use aniwatch_types::{
    CollectionEntry, EpisodeNumber, ImageVariant, LoadPriority, MediaDetail, MediaFormat, MediaId,
    SafeImageUrl, WatchStatus,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, EventEmitter, ImageSource, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, StyledImage, Task,
    UniformListScrollHandle, Window, div, img, px, uniform_list,
};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::player::MpvLaunchRequest;
use crate::runtime::{CoreBridge, ImageDecodeRequest};
use crate::theme::Theme;
use crate::views::card::CardSelected;

#[derive(Clone, Copy, Debug)]
pub struct DetailBack;

/// Animori Title Hero + Watch Panel + Franchise/Characters strips.
pub struct DetailView {
    bridge: CoreBridge,
    theme: Theme,
    prefer_russian: bool,
    loading_id: Option<MediaId>,
    detail: Option<MediaDetail>,
    poster: Option<Arc<RenderImage>>,
    decode_task: Option<Task<()>>,
    cancel_token: Option<CancellationToken>,
    edit_status: WatchStatus,
    edit_progress: u16,
    in_collection: bool,

    // Watch panel state
    sources_loading: bool,
    sources_dispatched_for: Option<MediaId>,
    translations: Vec<TranslationOption>,
    episodes: EpisodeTable,
    selected_source: VideoSourceKind,
    selected_translation: Option<SmolStr>,
    selected_quality: VideoQuality,
    selected_episode: u16,
    episodes_scroll: UniformListScrollHandle,
}

impl EventEmitter<DetailBack> for DetailView {}
impl EventEmitter<CardSelected> for DetailView {}

impl DetailView {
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
            loading_id: None,
            detail: None,
            poster: None,
            decode_task: None,
            cancel_token: None,
            edit_status: WatchStatus::Planning,
            edit_progress: 0,
            in_collection: false,
            sources_loading: false,
            sources_dispatched_for: None,
            translations: Vec::new(),
            episodes: EpisodeTable::new(),
            selected_source: VideoSourceKind::Aniliberty,
            selected_translation: None,
            selected_quality: VideoQuality::Q1080,
            selected_episode: 1,
            episodes_scroll: UniformListScrollHandle::default(),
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

    pub fn open_media(&mut self, req: CardSelected, cx: &mut Context<Self>) {
        self.cancel_pending();
        self.loading_id = Some(req.media_id);
        self.detail = None;
        self.poster = None;
        self.translations.clear();
        self.episodes = EpisodeTable::new();
        self.selected_translation = None;
        self.sources_loading = true;
        self.sources_dispatched_for = Some(req.media_id);
        self.selected_episode = 1;

        if let Ok(entries) = self.bridge.core().list_collection() {
            if let Some(existing) = entries.into_iter().find(|e| e.media_id == req.media_id) {
                self.edit_status = existing.status;
                self.edit_progress = existing.progress;
                self.in_collection = true;
                self.selected_episode = existing.progress.saturating_add(1).max(1);
            } else {
                self.edit_status = WatchStatus::Planning;
                self.edit_progress = 0;
                self.in_collection = false;
            }
        }

        self.bridge.dispatch(CoreCommand::LoadDetail(req.media_id));
        if !req.title.is_empty() {
            self.bridge.dispatch(CoreCommand::LoadVideoSources {
                media_id: req.media_id,
                mal_id: req.mal_id,
                title: req.title,
            });
        } else {
            self.sources_dispatched_for = None;
        }
        if let Some(cover_url) = req.cover_url {
            self.spawn_cover_decode(req.media_id, ImageVariant::Cover, cover_url, cx);
        }
        cx.notify();
    }

    fn spawn_cover_decode(
        &mut self,
        media_id: MediaId,
        variant: ImageVariant,
        url: SafeImageUrl,
        cx: &mut Context<Self>,
    ) {
        self.cancel_pending();
        let cancel = CancellationToken::new();
        self.cancel_token = Some(cancel.clone());
        let bridge = self.bridge.clone();
        let cache = bridge.image_cache().clone();

        let upscale = bridge
            .core()
            .get_settings()
            .is_ok_and(|s| s.enable_ncnn_upscale);
        self.decode_task = Some(cx.spawn(async move |this, cx| {
            let decoded = bridge
                .fetch_and_decode_image(ImageDecodeRequest {
                    media_id,
                    variant,
                    url,
                    priority: LoadPriority::Visible,
                    target_width: 392,
                    target_height: 568,
                    upscale,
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
            } else {
                let _ = this.update(cx, |view, _cx| {
                    view.decode_task = None;
                    view.cancel_token = None;
                });
            }
        }));
    }

    pub fn apply_detail(&mut self, detail: &MediaDetail, cx: &mut Context<Self>) {
        self.loading_id = None;
        self.detail = Some(detail.clone());
        if !self.in_collection {
            if let Some(status) = detail.card.watch_status {
                self.edit_status = status;
            }
        }

        if self.sources_dispatched_for != Some(detail.card.id) {
            self.sources_loading = true;
            self.sources_dispatched_for = Some(detail.card.id);
            self.bridge.dispatch(CoreCommand::LoadVideoSources {
                media_id: detail.card.id,
                mal_id: detail.card.mal_id,
                title: detail.card.title.clone(),
            });
        }

        if self.poster.is_none() && self.decode_task.is_none() {
            if let Some((variant, url)) = detail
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
            {
                self.spawn_cover_decode(detail.card.id, variant, url, cx);
            }
        }
        cx.notify();
    }

    pub fn apply_video_sources(
        &mut self,
        media_id: MediaId,
        translations: &[TranslationOption],
        episodes: EpisodeTable,
        cx: &mut Context<Self>,
    ) {
        if self.detail.as_ref().is_none_or(|d| d.card.id != media_id) {
            return;
        }
        self.sources_loading = false;
        self.translations = translations.to_vec();
        self.episodes = episodes;

        if !self
            .translations
            .iter()
            .any(|t| t.kind == self.selected_source)
        {
            if let Some(first) = self.translations.first() {
                self.selected_source = first.kind;
            }
        }

        let current_valid = self.selected_translation.as_ref().is_some_and(|id| {
            self.translations
                .iter()
                .any(|t| t.kind == self.selected_source && &t.id == id)
        });
        if !current_valid {
            self.selected_translation = self
                .translations
                .iter()
                .find(|t| t.kind == self.selected_source)
                .map(|t| t.id.clone());
        }

        if !self.episodes.is_empty() && self.episodes.find_by_number(self.selected_episode).is_none()
        {
            self.selected_episode = self.episodes.numbers[0];
        }
        self.prefetch_selected_stream();
        cx.notify();
    }

    fn prefetch_selected_stream(&self) {
        let Some(media_id) = self
            .detail
            .as_ref()
            .map(|d| d.card.id)
            .or(self.loading_id)
        else {
            return;
        };
        let Some(tr_id) = &self.selected_translation else {
            return;
        };
        let Ok(ep) = EpisodeNumber::try_from(self.selected_episode) else {
            return;
        };
        self.bridge.dispatch(CoreCommand::PrefetchStream {
            media_id,
            source: self.selected_source,
            translation_id: tr_id.clone(),
            episode: ep,
            quality: self.selected_quality,
        });
    }

    pub fn apply_resolved_stream(
        &mut self,
        media_id: MediaId,
        episode: EpisodeNumber,
        stream: &ResolvedStream,
        _cx: &mut Context<Self>,
    ) {
        let Some(detail) = &self.detail else {
            return;
        };
        if detail.card.id != media_id {
            return;
        }

        let resume_sec = self
            .episodes
            .find_by_number(episode.get())
            .and_then(|idx| self.episodes.get(idx))
            .filter(|ep| !ep.watched && ep.position_sec > 0)
            .map_or(0, |ep| ep.position_sec);

        let title = display_detail_title(detail, self.prefer_russian);
        self.bridge.play_in_mpv(MpvLaunchRequest {
            media_id,
            episode: episode.get(),
            title: SmolStr::new(title),
            url: stream.url.clone(),
            resume_sec,
            referer: stream.referer.clone(),
        });
    }

    fn select_source(&mut self, source: VideoSourceKind, cx: &mut Context<Self>) {
        if self.selected_source == source {
            return;
        }
        self.selected_source = source;
        self.selected_translation = self
            .translations
            .iter()
            .find(|t| t.kind == source)
            .map(|t| t.id.clone());

        if let (Some(detail), Some(tr_id)) = (&self.detail, &self.selected_translation) {
            self.sources_loading = true;
            self.bridge.dispatch(CoreCommand::SelectTranslation {
                media_id: detail.card.id,
                source,
                translation_id: tr_id.clone(),
            });
        }
        cx.notify();
    }

    fn select_translation(&mut self, tr_id: SmolStr, cx: &mut Context<Self>) {
        if self.selected_translation.as_ref() == Some(&tr_id) {
            return;
        }
        self.selected_translation = Some(tr_id.clone());
        if let Some(detail) = &self.detail {
            self.sources_loading = true;
            self.bridge.dispatch(CoreCommand::SelectTranslation {
                media_id: detail.card.id,
                source: self.selected_source,
                translation_id: tr_id,
            });
        }
        cx.notify();
    }

    fn play_episode(&self, ep_num: u16) {
        let Some(detail) = &self.detail else {
            return;
        };
        let Some(tr_id) = &self.selected_translation else {
            return;
        };
        let Ok(ep) = EpisodeNumber::try_from(ep_num) else {
            return;
        };
        self.bridge.dispatch(CoreCommand::ResolveStream {
            media_id: detail.card.id,
            source: self.selected_source,
            translation_id: tr_id.clone(),
            episode: ep,
            quality: self.selected_quality,
        });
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

        let Some(detail) = &self.detail else {
            let msg = match self.loading_id {
                Some(id) => format!("Загрузка деталей #{id}..."),
                None => "Выберите аниме для просмотра деталей.".to_owned(),
            };
            return div()
                .size_full()
                .min_h_0()
                .p(px(20.0))
                .flex()
                .flex_col()
                .gap(px(16.0))
                .overflow_hidden()
                .child(div().text_sm().text_color(theme.faint).child(msg));
        };

        let poster_el = if let Some(poster) = &self.poster {
            div()
                .w(px(196.0))
                .h(px(284.0))
                .rounded(px(14.0))
                .overflow_hidden()
                .border_1()
                .border_color(theme.line_soft)
                .child(
                    img(ImageSource::Render(Arc::clone(poster)))
                        .w_full()
                        .h_full()
                        .object_fit(ObjectFit::Cover),
                )
        } else {
            div()
                .w(px(196.0))
                .h(px(284.0))
                .rounded(px(14.0))
                .bg(theme.panel_2)
                .border_1()
                .border_color(theme.line_soft)
        };

        let al_badge = detail
            .card
            .score
            .map(|s| SharedString::from(format!("AL {:.1}", f32::from(s.get()) / 10.0)));
        let sh_badge = detail
            .shiki_score
            .map(|s| SharedString::from(format!("SH {:.1}", f32::from(s.get()) / 10.0)));

        let left_col = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.0))
            .child(poster_el)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when_some(al_badge, |el, badge| {
                        el.child(
                            div()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(999.0))
                                .bg(theme.panel_2)
                                .border_1()
                                .border_color(theme.line_soft)
                                .text_xs()
                                .text_color(theme.text)
                                .child(badge),
                        )
                    })
                    .when_some(sh_badge, |el, badge| {
                        el.child(
                            div()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(999.0))
                                .bg(theme.accent_soft)
                                .text_xs()
                                .text_color(theme.text)
                                .child(badge),
                        )
                    }),
            );

        let title_str =
            SharedString::from(display_detail_title(detail, self.prefer_russian).to_owned());
        let romaji_sub = SharedString::from(detail.card.title.as_str().to_owned());
        let native_sub = detail
            .native_title
            .as_ref()
            .map(|s| SharedString::from(s.as_str().to_owned()));

        let mut meta_pills: Vec<SharedString> = Vec::new();
        meta_pills.push(format_label_ru(detail.card.format));
        if let Some(y) = detail.card.year {
            meta_pills.push(SharedString::from(y.to_string()));
        }
        if let Some(eps) = detail.card.episodes {
            meta_pills.push(SharedString::from(format!("Серий: {eps}")));
        }
        if let Some(mins) = detail.duration_mins {
            meta_pills.push(SharedString::from(format!("{mins} мин")));
        }

        let meta_els = meta_pills.into_iter().map(|pill| {
            div()
                .px(px(9.0))
                .py(px(3.0))
                .rounded(px(999.0))
                .bg(theme.panel_2)
                .border_1()
                .border_color(theme.line_soft)
                .text_xs()
                .text_color(theme.dim)
                .child(pill)
        });

        let genre_els = detail.card.genres.iter().take(5).map(|g| {
            div()
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(999.0))
                .bg(theme.accent_soft)
                .text_xs()
                .text_color(theme.text)
                .child(SharedString::from(g.as_str().to_owned()))
        });

        let studio_els = detail.studios.iter().take(2).map(|st| {
            div()
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(999.0))
                .bg(theme.panel_2)
                .text_xs()
                .text_color(theme.faint)
                .child(SharedString::from(st.as_str().to_owned()))
        });

        let selected_ep = self.selected_episode;
        let next_st = next_watch_status(self.edit_status);

        let middle_col = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_2xl()
                    .text_color(theme.text)
                    .child(title_str),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .text_xs()
                    .text_color(theme.dim)
                    .child(romaji_sub)
                    .when_some(native_sub, |el, nat| el.child(nat)),
            )
            .child(div().flex().flex_wrap().gap(px(6.0)).children(meta_els))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(genre_els)
                    .children(studio_els),
            )
            .child(
                div()
                    .pt(px(8.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("hero-watch-btn")
                            .px(px(16.0))
                            .py(px(8.0))
                            .rounded(px(999.0))
                            .bg(theme.accent)
                            .text_xs()
                            .text_color(theme.on_accent)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _ev, _win, _cx| {
                                this.play_episode(selected_ep);
                            }))
                            .child(format!("▶ Смотреть (Серия {selected_ep})")),
                    )
                    .child(
                        div()
                            .id("hero-status-cycle")
                            .px(px(12.0))
                            .py(px(8.0))
                            .rounded(px(999.0))
                            .bg(theme.panel_2)
                            .border_1()
                            .border_color(theme.line_soft)
                            .text_xs()
                            .text_color(theme.text)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _ev, _win, cx| {
                                this.edit_status = next_st;
                                this.save_collection(cx);
                            }))
                            .child(if self.in_collection {
                                status_label_ru(self.edit_status)
                            } else {
                                SharedString::new_static("+ Добавить в список")
                            }),
                    )
                    .child(
                        div()
                            .id("hero-ep-inc")
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(999.0))
                            .bg(theme.panel_2)
                            .border_1()
                            .border_color(theme.line_soft)
                            .text_xs()
                            .text_color(theme.text)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _ev, _win, cx| {
                                this.edit_progress = this.edit_progress.saturating_add(1);
                                this.save_collection(cx);
                            }))
                            .child(format!("+1 (эп. {})", self.edit_progress)),
                    ),
            );

        let ids_footer = match detail.card.mal_id {
            Some(mal) => format!("AniList #{} · MAL #{}", detail.card.id, mal),
            None => format!("AniList #{}", detail.card.id),
        };

        let right_col = div()
            .w(px(280.0))
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().text_sm().text_color(theme.text).child("Описание"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.dim)
                            .child(SharedString::from(detail.description.as_ref().to_owned())),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.faint)
                    .child(ids_footer),
            );

        let hero_card = div()
            .w_full()
            .rounded(px(20.0))
            .overflow_hidden()
            .border_1()
            .border_color(theme.line)
            .bg(theme.panel)
            .relative()
            .when_some(self.poster.clone(), |el, bg_img| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .opacity(0.14)
                        .child(
                            img(ImageSource::Render(bg_img))
                                .w_full()
                                .h_full()
                                .object_fit(ObjectFit::Cover),
                        ),
                )
            })
            .child(
                div()
                    .w_full()
                    .p(px(18.0))
                    .bg(theme.veil)
                    .flex()
                    .gap(px(18.0))
                    .child(left_col)
                    .child(middle_col)
                    .child(right_col),
            );

        // Watch panel
        let mut available_sources: Vec<(VideoSourceKind, &'static str)> = Vec::with_capacity(2);
        if self
            .translations
            .iter()
            .any(|t| t.kind == VideoSourceKind::Aniliberty && t.episodes_count > 0)
        {
            available_sources.push((VideoSourceKind::Aniliberty, "Aniliberty"));
        }
        if self
            .translations
            .iter()
            .any(|t| t.kind == VideoSourceKind::Kodik && t.episodes_count > 0)
        {
            available_sources.push((VideoSourceKind::Kodik, "Kodik"));
        }

        let source_tabs = available_sources
            .into_iter()
            .enumerate()
            .map(|(idx, (kind, label))| {
                let active = self.selected_source == kind;
                div()
                    .id(("src-tab", idx))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(999.0))
                    .cursor_pointer()
                    .bg(if active {
                        theme.accent_soft
                    } else {
                        theme.panel_2
                    })
                    .border_1()
                    .border_color(if active {
                        theme.accent
                    } else {
                        theme.line_soft
                    })
                    .text_xs()
                    .text_color(theme.text)
                    .on_click(cx.listener(move |this, _ev, _win, cx| {
                        this.select_source(kind, cx);
                    }))
                    .child(label)
            });

        let tr_chips: Vec<_> = self
            .translations
            .iter()
            .filter(|t| t.kind == self.selected_source)
            .enumerate()
            .map(|(idx, tr)| {
                let active = self.selected_translation.as_ref() == Some(&tr.id);
                let tr_id = tr.id.clone();
                let label = SharedString::from(format!("{} ({})", tr.title, tr.episodes_count));
                div()
                    .id(("tr-chip", idx))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(999.0))
                    .cursor_pointer()
                    .bg(if active {
                        theme.accent_soft
                    } else {
                        theme.bg
                    })
                    .border_1()
                    .border_color(theme.line_soft)
                    .text_xs()
                    .text_color(theme.text)
                    .on_click(cx.listener(move |this, _ev, _win, cx| {
                        this.select_translation(tr_id.clone(), cx);
                    }))
                    .child(label)
            })
            .collect();

        let quality_chips = [
            (VideoQuality::Q1080, "1080p"),
            (VideoQuality::Q720, "720p"),
            (VideoQuality::Q480, "480p"),
        ]
        .into_iter()
        .enumerate()
        .map(|(idx, (q, label))| {
            let active = self.selected_quality == q;
            div()
                .id(("q-chip", idx))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(999.0))
                .cursor_pointer()
                .bg(if active {
                    theme.accent_soft
                } else {
                    theme.bg
                })
                .border_1()
                .border_color(theme.line_soft)
                .text_xs()
                .text_color(theme.text)
                .on_click(cx.listener(move |this, _ev, _win, cx| {
                    this.selected_quality = q;
                    this.prefetch_selected_stream();
                    cx.notify();
                }))
                .child(label)
        });

        let episodes_body = if self.sources_loading && self.translations.is_empty() {
            div()
                .p(px(12.0))
                .text_xs()
                .text_color(theme.faint)
                .child("Поиск озвучек...")
        } else if !self.sources_loading && self.translations.is_empty() {
            div()
                .p(px(12.0))
                .text_xs()
                .text_color(theme.faint)
                .child("Озвучки не найдены")
        } else if self.sources_loading && self.episodes.is_empty() {
            div()
                .p(px(12.0))
                .text_xs()
                .text_color(theme.faint)
                .child("Поиск серий...")
        } else if self.episodes.is_empty() {
            div()
                .p(px(12.0))
                .text_xs()
                .text_color(theme.faint)
                .child("Серии не найдены")
        } else {
            let ep_count = self.episodes.len();
            let scroll = self.episodes_scroll.clone();
            div().flex_1().min_h_0().w_full().overflow_hidden().child(
                uniform_list(
                    "detail-episodes",
                    ep_count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _win, cx| {
                        range
                            .filter_map(|idx| {
                                let ep = this.episodes.get(idx)?;
                                let num = ep.number;
                                let active = num == selected_ep;
                                let title_txt = if ep.title.is_empty() {
                                    SharedString::from(format!("Серия {num}"))
                                } else {
                                    SharedString::from(format!("{num}. {}", ep.title))
                                };
                                let progress_txt = if ep.watched {
                                    SharedString::new_static("✓ просмотрено")
                                } else if ep.position_sec > 0 {
                                    SharedString::from(format!(
                                        "{} / {}",
                                        format_mmss(ep.position_sec),
                                        format_mmss(ep.duration_sec)
                                    ))
                                } else {
                                    SharedString::new_static("")
                                };

                                Some(
                                    div().w_full().h(px(36.0)).pb(px(4.0)).child(
                                        div()
                                            .id(("ep-row", usize::from(num)))
                                            .px(px(10.0))
                                            .py(px(6.0))
                                            .rounded(px(8.0))
                                            .cursor_pointer()
                                            .bg(if active {
                                                theme.accent_soft
                                            } else {
                                                theme.panel_2
                                            })
                                            .border_1()
                                            .border_color(theme.line_soft)
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .text_xs()
                                            .text_color(theme.text)
                                            .on_click(cx.listener(move |this, _ev, _win, cx| {
                                                this.selected_episode = num;
                                                this.play_episode(num);
                                                cx.notify();
                                            }))
                                            .child(title_txt)
                                            .child(
                                                div()
                                                    .text_color(theme.dim)
                                                    .child(progress_txt),
                                            ),
                                    ),
                                )
                            })
                            .collect()
                    }),
                )
                .track_scroll(scroll)
                .size_full(),
            )
        };

        let related_items: Vec<_> = detail
            .related
            .iter()
            .take(6)
            .enumerate()
            .map(|(idx, rel)| {
                let media_id = rel.id;
                let mal_id = rel.mal_id;
                let title = rel.title.clone();
                let thumb = rel.thumb_url.clone();
                div()
                    .id(("rel-chip", idx))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(10.0))
                    .bg(theme.panel_2)
                    .border_1()
                    .border_color(theme.line_soft)
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .on_click(cx.listener(move |_this, _ev, _win, cx| {
                        cx.emit(CardSelected {
                            media_id,
                            mal_id,
                            title: title.clone(),
                            cover_url: thumb.clone(),
                        });
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.text)
                            .child(SharedString::from(rel.title.as_str().to_owned())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.faint)
                            .child(SharedString::from(rel.relation.as_str().to_owned())),
                    )
            })
            .collect();

        let char_items: Vec<_> = detail
            .characters
            .iter()
            .take(6)
            .map(|ch| {
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(10.0))
                    .bg(theme.panel_2)
                    .border_1()
                    .border_color(theme.line_soft)
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.text)
                            .child(SharedString::from(ch.name.as_str().to_owned())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.faint)
                            .child(SharedString::from(ch.role.as_str().to_owned())),
                    )
            })
            .collect();

        div()
            .size_full()
            .min_h_0()
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .overflow_hidden()
            .child(hero_card)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .p(px(14.0))
                    .rounded(px(16.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().text_sm().text_color(theme.text).child("Просмотр"))
                                    .children(source_tabs),
                            )
                            .child(div().flex().gap(px(6.0)).children(quality_chips)),
                    )
                    .child(div().flex().flex_wrap().gap(px(6.0)).children(tr_chips))
                    .child(episodes_body),
            )
            .when(!related_items.is_empty() || !char_items.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .gap(px(12.0))
                        .when(!related_items.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex_1()
                                    .p(px(12.0))
                                    .rounded(px(14.0))
                                    .bg(theme.panel)
                                    .border_1()
                                    .border_color(theme.line)
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(div().text_xs().text_color(theme.dim).child("Франшиза"))
                                    .child(div().flex().flex_wrap().gap(px(6.0)).children(related_items)),
                            )
                        })
                        .when(!char_items.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex_1()
                                    .p(px(12.0))
                                    .rounded(px(14.0))
                                    .bg(theme.panel)
                                    .border_1()
                                    .border_color(theme.line)
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(div().text_xs().text_color(theme.dim).child("Персонажи"))
                                    .child(div().flex().flex_wrap().gap(px(6.0)).children(char_items)),
                            )
                        }),
                )
            })
    }
}

fn display_detail_title(detail: &MediaDetail, prefer_russian: bool) -> &str {
    if prefer_russian {
        if let Some(ru) = &detail.russian_title {
            if !ru.is_empty() {
                return ru.as_str();
            }
        }
    }
    detail.card.title.as_str()
}

fn format_mmss(secs: u32) -> String {
    let mins = secs / 60;
    let rem = secs % 60;
    format!("{mins:02}:{rem:02}")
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

const fn status_label_ru(status: WatchStatus) -> SharedString {
    match status {
        WatchStatus::Watching => SharedString::new_static("Смотрю"),
        WatchStatus::Planning => SharedString::new_static("В планах"),
        WatchStatus::Completed => SharedString::new_static("Просмотрено"),
        WatchStatus::Paused => SharedString::new_static("Отложено"),
        WatchStatus::Dropped => SharedString::new_static("Брошено"),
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
