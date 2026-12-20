use aniwatch_types::{ImageVariant, LoadPriority};
use rust_glass::prelude::*;

use crate::image_cache::DecodedImageKey;

use crate::theme::{ApplePalette, AppleType, SPACE_LG, SPACE_MD, SPACE_SM};

use super::DetailView;

const WATCH_STATUS_OPTIONS: [(aniwatch_types::WatchStatus, &str); 6] = [
    (aniwatch_types::WatchStatus::Watching, "Смотрю"),
    (aniwatch_types::WatchStatus::Planning, "В планах"),
    (aniwatch_types::WatchStatus::Completed, "Просмотрено"),
    (aniwatch_types::WatchStatus::Repeating, "Пересматриваю"),
    (aniwatch_types::WatchStatus::Paused, "Отложено"),
    (aniwatch_types::WatchStatus::Dropped, "Брошено"),
];

type Texture = (ImageId, u32, u32);

pub fn warm_detail_header_textures(
    detail: &aniwatch_types::MediaDetail,
    priority: aniwatch_types::LoadPriority,
    cache: &mut crate::image_cache::L1ImageCache,
    bridge: &crate::runtime::CoreBridge,
) -> (Option<Texture>, Option<Texture>) {
    warm_detail_header_textures_for_width(detail, priority, 1600.0, cache, bridge)
}

pub fn warm_detail_header_textures_for_width(
    detail: &aniwatch_types::MediaDetail,
    priority: aniwatch_types::LoadPriority,
    viewport_w: f32,
    cache: &mut crate::image_cache::L1ImageCache,
    bridge: &crate::runtime::CoreBridge,
) -> (Option<Texture>, Option<Texture>) {
    let banner = detail.banner_url.as_ref().and_then(|url| {
        bridge.cached_image(
            cache,
            DecodedImageKey::banner_for_width(url, viewport_w),
            Some(url),
            priority,
        )
    });
    let cover = detail
        .card
        .cover_url
        .as_ref()
        .or(detail.card.thumb_url.as_ref());
    let key = DecodedImageKey::new(detail.card.id, ImageVariant::Cover, 520, 756);
    let poster = bridge.cached_image(cache, key, cover, priority);
    (banner, poster)
}

pub(super) fn draw_hero(
    view: &mut DetailView,
    ui: &mut Ui,
    bridge: &crate::runtime::CoreBridge,
    cache: &mut crate::image_cache::L1ImageCache,
    pal: ApplePalette,
) -> super::DetailAction {
    let mut action = super::DetailAction::None;
    let Some(ref detail) = view.detail else {
        if view.detail_loading {
            ui.padded(vec2(SPACE_LG, 100.0), |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.space(SPACE_SM);
                    ui.styled_text("Загрузка тайтла…", AppleType::body(), pal.ink_muted);
                });
            });
        } else {
            let err_msg = view.detail_error.clone();
            let mut retry = false;
            ui.with_max_width(1140.0, |ui| {
                ui.padded(vec2(SPACE_LG, 48.0), |ui| {
                    ui.card(|ui| {
                        ui.padded(vec2(SPACE_LG, SPACE_LG), |ui| {
                            ui.styled_text(
                                "Не удалось загрузить тайтл",
                                AppleType::body_strong(),
                                pal.ink,
                            );
                            ui.space(4.0);
                            ui.styled_text(
                                err_msg
                                    .as_deref()
                                    .unwrap_or("Проверьте подключение или отключите VPN и попробуйте снова."),
                                AppleType::caption(),
                                pal.ink_muted,
                            );
                            ui.space(SPACE_SM);
                            if ui.add(Button::new("Повторить").small()).clicked() {
                                retry = true;
                            }
                        });
                    });
                });
            });
            if retry {
                view.retry_detail(bridge);
            }
        }
        return action;
    };

    let media_id = detail.card.id;
    let mal_id = detail.card.mal_id;
    let banner_rect = Rect::from_min_size(ui.cursor, vec2(ui.available_width(), 336.0));
    ui.space(36.0);

    let (banner_tex, poster_tex) = warm_detail_header_textures_for_width(
        detail,
        LoadPriority::Visible,
        banner_rect.width(),
        cache,
        bridge,
    );

    {
        let mut p = ui.painter();
        p.fill(banner_rect, 0.0, pal.tile_1);
        if let Some((img_id, iw, ih)) = banner_tex {
            p.image(
                banner_rect,
                0.0,
                img_id,
                crate::theme::cover_uv(iw, ih, banner_rect),
                Color::WHITE,
            );
        } else if let Some((img_id, iw, ih)) = poster_tex {
            p.image(
                banner_rect,
                0.0,
                img_id,
                crate::theme::cover_uv(iw, ih, banner_rect),
                Color::WHITE.alpha(0.36),
            );
        }
        p.gradient(
            banner_rect,
            0.0,
            pal.canvas.alpha(0.42),
            pal.canvas.alpha(0.88),
            vec2(1.0, 0.0),
        );
        p.gradient(
            banner_rect,
            0.0,
            pal.canvas.alpha(0.24),
            pal.canvas,
            vec2(0.0, 1.0),
        );
    }

    let title = detail
        .russian_title
        .as_deref()
        .filter(|s| view.prefer_russian && !s.is_empty())
        .unwrap_or(detail.card.title.as_str())
        .to_owned();
    let subtitle = if view.prefer_russian && detail.russian_title.is_some() {
        Some(detail.card.title.as_str().to_owned())
    } else {
        detail.native_title.as_deref().map(str::to_owned)
    };

    let mut meta_parts = Vec::new();
    if let Some(s) = detail.card.score {
        meta_parts.push(format!("AniList ★ {:.1}", f32::from(s.get()) / 10.0));
    }
    if let Some(s) = detail.shiki_score {
        meta_parts.push(format!("Shikimori ★ {:.1}", f32::from(s.get()) / 10.0));
    }
    if let Some(y) = detail.card.year {
        meta_parts.push(y.to_string());
    }
    if let Some(ep) = detail.card.episodes {
        meta_parts.push(format!("{ep} эп."));
    }
    if let Some(mins) = detail.duration_mins {
        meta_parts.push(format!("{mins} мин"));
    }
    if detail.is_adult {
        meta_parts.push("18+".to_owned());
    }
    let meta_str = meta_parts.join("  ·  ");

    let primary_watch = view.primary_watch_target();
    let max_ep = detail.card.episodes.unwrap_or(999).max(1) as i32;

    ui.with_max_width(1140.0, |ui| {
        ui.padded(vec2(SPACE_LG, 0.0), |ui| {
            ui.horizontal(|ui| {
                ui.spacing = SPACE_LG;
                // Poster slot
                let poster_rect = ui.allocate(vec2(190.0, 276.0));
                {
                    let mut p = ui.painter();
                    crate::theme::draw_product_shadow(
                        &mut p,
                        poster_rect,
                        crate::theme::RADIUS_CARD_ART,
                        pal,
                    );
                    if let Some((img_id, iw, ih)) = poster_tex {
                        p.image(
                            poster_rect,
                            crate::theme::RADIUS_CARD_ART,
                            img_id,
                            crate::theme::cover_uv(iw, ih, poster_rect),
                            Color::WHITE,
                        );
                    } else {
                        p.fill(poster_rect, crate::theme::RADIUS_CARD_ART, pal.tile_2);
                    }
                    p.stroke(
                        poster_rect,
                        crate::theme::RADIUS_CARD_ART,
                        1.0,
                        pal.hairline,
                    );
                }

                // Right metadata & actions column
                let info_w = (ui.available_width() - 16.0).max(260.0);
                ui.vertical(info_w, |ui| {
                    ui.styled_text(&title, AppleType::display_lg().wrap(info_w), pal.ink);
                    if let Some(sub) = subtitle {
                        ui.space(4.0);
                        ui.styled_text(&sub, AppleType::caption().wrap(info_w), pal.ink_muted);
                    }
                    ui.space(8.0);
                    ui.styled_text(
                        &meta_str,
                        AppleType::caption_strong().wrap(info_w),
                        pal.link,
                    );
                    ui.space(SPACE_MD);

                    // Primary Watch + Collection Controls
                    ui.horizontal(|ui| {
                        ui.spacing = 10.0;
                        if let Some(target) = primary_watch.filter(|_| view.selected_translation.is_some()) {
                            let label = if target.is_continue {
                                "Продолжить просмотр"
                            } else {
                                "Смотреть"
                            };
                            if ui
                                .add(Button::new(label).icon(Icon::Play).prominent().large())
                                .clicked()
                            {
                                action = view.play_episode(target.episode, false, bridge);
                            }
                        } else if view.sources_loading {
                            ui.add_enabled(false, |ui| {
                                ui.add(Button::new("Смотреть…").prominent().large())
                            });
                            ui.spinner();
                        } else {
                            ui.add_enabled(false, |ui| {
                                ui.add(
                                    Button::new("Нет источников")
                                        .icon(Icon::Play)
                                        .prominent()
                                        .large(),
                                )
                            });
                        }

                        let mut status_idx = WATCH_STATUS_OPTIONS
                            .iter()
                            .position(|&(s, _)| s == view.edit_status)
                            .unwrap_or(1);
                        let labels: [&str; 6] = [
                            WATCH_STATUS_OPTIONS[0].1,
                            WATCH_STATUS_OPTIONS[1].1,
                            WATCH_STATUS_OPTIONS[2].1,
                            WATCH_STATUS_OPTIONS[3].1,
                            WATCH_STATUS_OPTIONS[4].1,
                            WATCH_STATUS_OPTIONS[5].1,
                        ];
                        let prev_idx = status_idx;
                        ComboBox::new(&mut status_idx, &labels)
                            .width(165.0)
                            .show(ui);
                        if status_idx != prev_idx {
                            view.edit_status = WATCH_STATUS_OPTIONS[status_idx].0;
                            view.save_collection(bridge);
                        } else if !view.in_collection
                            && ui.add(Button::new("В список").icon(Icon::Plus)).clicked()
                        {
                            view.save_collection(bridge);
                        }

                        let mut prog_i32 = i32::from(view.edit_progress);
                        if ui.add(Stepper::new(&mut prog_i32, 0..=max_ep)).changed() {
                            view.edit_progress = prog_i32.max(0) as u16;
                            view.save_collection(bridge);
                        }

                        const SCORE_LABELS: [&str; 11] = [
                            "★ —", "★ 1", "★ 2", "★ 3", "★ 4", "★ 5", "★ 6", "★ 7", "★ 8", "★ 9",
                            "★ 10",
                        ];
                        let mut score_idx = view
                            .edit_score
                            .map_or(0, |s| (s.get() / 10).clamp(1, 10) as usize);
                        let prev_score_idx = score_idx;
                        ComboBox::new(&mut score_idx, &SCORE_LABELS)
                            .width(78.0)
                            .show(ui);
                        if score_idx != prev_score_idx {
                            let next_score = if score_idx == 0 {
                                None
                            } else {
                                aniwatch_types::Score100::try_from((score_idx as u8) * 10).ok()
                            };
                            view.save_score(next_score, bridge);
                        }

                        if view.in_collection
                            && ui
                                .add(Button::icon_only(Icon::Trash).tinted(pal.red))
                                .clicked()
                        {
                            view.in_collection = false;
                            view.edit_progress = 0;
                            view.edit_score = None;
                            bridge.dispatch(aniwatch_core::CoreCommand::DeleteCollection(media_id));
                        }

                        if ui
                            .add(Button::icon_only(Icon::Share))
                            .on_hover_text(ui, "Поделиться ссылкой")
                            .clicked()
                        {
                            match bridge.core().build_anime_magic_link(media_id, mal_id)
                            {
                                Ok(link) => {
                                    ui.ctx.copy_text(link);
                                    ui.ctx.toast(
                                        Some(Icon::Check),
                                        "Ссылка на аниме скопирована",
                                    );
                                }
                                Err(err) => {
                                    ui.ctx.toast(Some(Icon::Warning), err.to_string());
                                }
                            }
                        }
                    });
                });
            });
        });
    });

    action
}
