use aniwatch_types::{ImageVariant, LoadPriority};
use rust_glass::context::Cursor;
use rust_glass::prelude::*;
use smol_str::SmolStr;

use crate::image_cache::{synthetic_image_media_id, DecodedImageKey, L1ImageCache};
use crate::runtime::CoreBridge;
use crate::theme::{
    ApplePalette, AppleType, RADIUS_CARD_ART, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, cover_uv,
    draw_product_shadow, truncate_text,
};
use crate::views::genres::genre_label_ru;

use super::{DetailAction, DetailView};

const DESCRIPTION_COLLAPSE_CHARS: usize = 380;

pub(super) fn draw_overview_section(
    view: &mut DetailView,
    ui: &mut Ui,
    pal: ApplePalette,
) -> DetailAction {
    let Some(ref detail) = view.detail else {
        return DetailAction::None;
    };
    let has_desc = !view.cleaned_description.is_empty();
    let has_meta = !detail.card.genres.is_empty() || !detail.studios.is_empty();
    if !has_desc && !has_meta {
        return DetailAction::None;
    }

    let genres: Vec<(SmolStr, SmolStr)> = detail
        .card
        .genres
        .iter()
        .map(|g| (g.clone(), genre_label_ru(g)))
        .collect();
    let studios: Vec<(SmolStr, SmolStr)> = detail
        .studios
        .iter()
        .map(|s| (s.clone(), s.clone()))
        .collect();

    let mut action = DetailAction::None;

    ui.with_max_width(1140.0, |ui| {
        ui.padded(vec2(SPACE_LG, 0.0), |ui| {
            ui.card(|ui| {
                ui.padded(vec2(SPACE_LG, SPACE_MD), |ui| {
                    if !genres.is_empty() {
                        ui.styled_text("Жанры", AppleType::caption_strong(), pal.ink_muted);
                        ui.space(SPACE_XS);
                        if let Some(g) = draw_chip_wrap(ui, &genres) {
                            action = DetailAction::OpenGenre(g);
                        }
                    }

                    if !studios.is_empty() {
                        if !genres.is_empty() {
                            ui.space(SPACE_SM);
                        }
                        ui.styled_text("Студии", AppleType::caption_strong(), pal.ink_muted);
                        ui.space(SPACE_XS);
                        if let Some(s) = draw_chip_wrap(ui, &studios) {
                            action = DetailAction::OpenStudio(s);
                        }
                    }

                    if has_meta && has_desc {
                        ui.space(SPACE_SM);
                        ui.separator();
                        ui.space(SPACE_SM);
                    }

                    if has_desc {
                        ui.styled_text("Описание", AppleType::body_strong(), pal.ink);
                        ui.space(SPACE_XS);
                        let w = ui.available_width();
                        let total_chars = view.cleaned_description.chars().count();
                        let long = total_chars > DESCRIPTION_COLLAPSE_CHARS;
                        if long && !view.description_expanded {
                            let short = truncate_text(
                                &view.cleaned_description,
                                DESCRIPTION_COLLAPSE_CHARS,
                            );
                            ui.styled_text(&short, AppleType::body().wrap(w), pal.ink_secondary);
                            ui.space(SPACE_XS);
                            if ui.link("Показать полностью").clicked() {
                                view.description_expanded = true;
                            }
                        } else {
                            ui.styled_text(
                                &view.cleaned_description,
                                AppleType::body().wrap(w),
                                pal.ink_secondary,
                            );
                            if long {
                                ui.space(SPACE_XS);
                                if ui.link("Свернуть").clicked() {
                                    view.description_expanded = false;
                                }
                            }
                        }
                    }
                });
            });
        });
    });

    action
}

fn draw_chip_wrap(ui: &mut Ui, items: &[(SmolStr, SmolStr)]) -> Option<SmolStr> {
    let max_w = ui.available_width().max(240.0);
    let mut rows: Vec<Vec<(SmolStr, SmolStr)>> = vec![Vec::new()];
    let mut row_w = 0.0_f32;
    let gap = 6.0_f32;
    for (raw, label) in items {
        let est_w = (label.chars().count() as f32) * 7.5 + 24.0;
        if !rows.last().is_some_and(Vec::is_empty) && row_w + gap + est_w > max_w {
            rows.push(Vec::new());
            row_w = 0.0;
        }
        if !rows.last().is_some_and(Vec::is_empty) {
            row_w += gap;
        }
        row_w += est_w;
        if let Some(last) = rows.last_mut() {
            last.push((raw.clone(), label.clone()));
        }
    }

    let mut clicked = None;
    for (idx, row) in rows.iter().enumerate() {
        if idx > 0 {
            ui.space(6.0);
        }
        ui.horizontal(|ui| {
            for (raw, label) in row {
                let resp = ui.add(Button::new(label.as_str()).small());
                if resp.hovered {
                    ui.ctx.cursor = Cursor::Pointer;
                }
                if resp.clicked() {
                    clicked = Some(raw.clone());
                }
            }
        });
    }
    clicked
}

pub(super) fn draw_characters_section(
    view: &mut DetailView,
    ui: &mut Ui,
    bridge: &CoreBridge,
    cache: &mut L1ImageCache,
    pal: ApplePalette,
) {
    let Some(ref detail) = view.detail else {
        return;
    };
    if detail.characters.is_empty() {
        return;
    }

    ui.with_max_width(1140.0, |ui| {
        ui.padded(vec2(SPACE_LG, 0.0), |ui| {
            ui.styled_text("Персонажи", AppleType::display_md(), pal.ink);
            ui.space(SPACE_SM);
            ScrollArea::horizontal()
                .id("detail-chars-rail")
                .height(216.0)
                .fade_sides(16.0, 16.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing = 14.0;
                        for ch in detail.characters.iter().take(16) {
                            let card_rect = ui.allocate(vec2(118.0, 204.0));
                            let tex = ch.image_url.as_ref().and_then(|url| {
                                let synth_id = synthetic_image_media_id(url.as_str());
                                bridge.cached_image(
                                    cache,
                                    DecodedImageKey::new(
                                        synth_id,
                                        ImageVariant::Thumb,
                                        180,
                                        240,
                                    ),
                                    Some(url),
                                    LoadPriority::Visible,
                                )
                            });

                            let portrait_rect =
                                Rect::from_min_size(card_rect.min, vec2(118.0, 152.0));
                            let name_s = truncate_text(ch.name.as_str(), 18);
                            let sub_s = match &ch.actor {
                                Some(va) if !va.is_empty() => truncate_text(va.as_str(), 18),
                                _ => truncate_text(ch.role.as_str(), 18),
                            };
                            let n_l = ui.layout_text(&name_s, &AppleType::caption_strong());
                            let s_l = ui.layout_text(&sub_s, &AppleType::fine_print());

                            let mut p = ui.painter();
                            draw_product_shadow(&mut p, portrait_rect, RADIUS_CARD_ART, pal);
                            if let Some((img_id, iw, ih)) = tex {
                                p.image(
                                    portrait_rect,
                                    RADIUS_CARD_ART,
                                    img_id,
                                    cover_uv(iw, ih, portrait_rect),
                                    Color::WHITE,
                                );
                            } else {
                                p.fill(portrait_rect, RADIUS_CARD_ART, pal.tile_2);
                            }
                            p.stroke(portrait_rect, RADIUS_CARD_ART, 1.0, pal.hairline);
                            p.text(
                                vec2(card_rect.min.x, portrait_rect.max.y + 6.0),
                                &n_l,
                                pal.ink,
                            );
                            p.text(
                                vec2(card_rect.min.x, portrait_rect.max.y + 26.0),
                                &s_l,
                                pal.ink_muted,
                            );
                        }
                    });
                });
        });
    });
}

pub(crate) fn format_relation_label(raw: &str) -> &str {
    match raw {
        "PREQUEL" => "Предыстория",
        "SEQUEL" => "Продолжение",
        "PARENT" => "Основная история",
        "SIDE_STORY" => "Побочная история",
        "ALTERNATIVE" => "Альтернатива",
        "SPIN_OFF" => "Спин-офф",
        "SUMMARY" => "Пересказ",
        "COMPILATION" => "Компиляция",
        "CONTAINS" => "Содержит",
        "FRANCHISE" => "Франшиза",
        "CHARACTER" => "Персонажи",
        "OTHER" => "Другое",
        "ADAPTATION" => "Адаптация",
        _ => raw,
    }
}

pub(crate) fn relation_order_rank(raw: &str) -> u8 {
    match raw {
        "PREQUEL" => 0,
        "PARENT" => 1,
        "SEQUEL" => 2,
        "SIDE_STORY" => 3,
        "ALTERNATIVE" => 4,
        "SPIN_OFF" => 5,
        "COMPILATION" => 6,
        "SUMMARY" => 7,
        "ADAPTATION" | "SOURCE" => 8,
        _ => 9,
    }
}

pub(super) fn draw_quick_related_strip(
    view: &DetailView,
    ui: &mut Ui,
    pal: ApplePalette,
) -> DetailAction {
    let Some(ref detail) = view.detail else {
        return DetailAction::None;
    };
    if detail.related.is_empty() {
        return DetailAction::None;
    }

    let mut ordered: Vec<_> = detail.related.iter().collect();
    ordered.sort_by_key(|r| relation_order_rank(r.relation.as_str()));
    let mut action = DetailAction::None;

    ui.space(SPACE_MD);
    ui.with_max_width(1140.0, |ui| {
        ui.padded(vec2(SPACE_LG, 0.0), |ui| {
            ui.styled_text("Связанные тайтлы", AppleType::caption_strong(), pal.ink_muted);
            ui.space(SPACE_XS);
            ScrollArea::horizontal()
                .id("detail-related-quick-strip")
                .height(38.0)
                .fade_sides(12.0, 12.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing = 8.0;
                        for rel in ordered.into_iter().take(12) {
                            let rel_label = format_relation_label(rel.relation.as_str());
                            let raw_title = rel
                                .russian_title
                                .as_deref()
                                .filter(|s| view.prefer_russian && !s.trim().is_empty())
                                .unwrap_or(rel.title.as_str());
                            let short_title = truncate_text(raw_title, 28);
                            let chip_text = format!("{rel_label}: {short_title}");
                            if ui.add(Button::new(&chip_text).small()).clicked() {
                                action = DetailAction::OpenDetail(rel.id);
                            }
                        }
                    });
                });
        });
    });

    action
}

pub(super) fn draw_extras_section(
    view: &mut DetailView,
    ui: &mut Ui,
    bridge: &CoreBridge,
    cache: &mut L1ImageCache,
    pal: ApplePalette,
) -> DetailAction {
    let mut action = DetailAction::None;
    let Some(ref detail) = view.detail else {
        return action;
    };
    if detail.related.is_empty() {
        return action;
    }

    let mut ordered_related: Vec<_> = detail.related.iter().collect();
    ordered_related.sort_by_key(|r| relation_order_rank(r.relation.as_str()));
    let has_watch_chain = ordered_related
        .iter()
        .any(|r| matches!(r.relation.as_str(), "PREQUEL" | "SEQUEL"));
    let adaptations: Vec<_> = ordered_related
        .iter()
        .filter(|r| matches!(r.relation.as_str(), "ADAPTATION" | "SOURCE"))
        .collect();

    ui.space(SPACE_LG);
    ui.with_max_width(1140.0, |ui| {
        ui.padded(vec2(SPACE_LG, 0.0), |ui| {
            // Related / Franchise Watch Order
            if !ordered_related.is_empty() {
                let heading = if has_watch_chain {
                    "Порядок просмотра и франшиза"
                } else {
                    "Связанные тайтлы"
                };
                ui.styled_text(heading, AppleType::display_md(), pal.ink);
                if !adaptations.is_empty() {
                    ui.space(4.0);
                    let src_titles: Vec<&str> = adaptations
                        .iter()
                        .take(3)
                        .map(|r| {
                            r.russian_title
                                .as_deref()
                                .filter(|s| view.prefer_russian && !s.is_empty())
                                .unwrap_or(r.title.as_str())
                        })
                        .collect();
                    let note = format!("Первоисточник / манга: {}", src_titles.join(", "));
                    ui.styled_text(&note, AppleType::caption(), pal.ink_muted);
                }
                ui.space(SPACE_SM);
                ScrollArea::horizontal()
                    .id("detail-related-rail")
                    .height(250.0)
                    .fade_sides(16.0, 16.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing = 14.0;
                            for &rel in &ordered_related {
                                let card_rect = ui.allocate(vec2(142.0, 240.0));
                                let resp = ui.interact(
                                    ui.make_id(("detail-rel", rel.id.get())),
                                    card_rect,
                                    Sense::Click,
                                );
                                if resp.clicked() {
                                    action = DetailAction::OpenDetail(rel.id);
                                }
                                let (variant, url) = match rel.cover_url.as_ref() {
                                    Some(cover) => (ImageVariant::Cover, Some(cover)),
                                    None => (ImageVariant::Thumb, rel.thumb_url.as_ref()),
                                };
                                let tex = url.and_then(|url| {
                                    bridge.cached_image(
                                        cache,
                                        DecodedImageKey::new(rel.id, variant, 320, 448),
                                        Some(url),
                                        LoadPriority::Visible,
                                    )
                                });

                                let poster_rect =
                                    Rect::from_min_size(card_rect.min, vec2(142.0, 196.0));
                                let display_title = rel
                                    .russian_title
                                    .as_deref()
                                    .filter(|s| view.prefer_russian && !s.trim().is_empty())
                                    .unwrap_or(rel.title.as_str());
                                let t_s = truncate_text(display_title, 22);
                                let t_l = ui.layout_text(&t_s, &AppleType::caption_strong());
                                let r_l = ui.layout_text(
                                    format_relation_label(rel.relation.as_str()),
                                    &AppleType::fine_print(),
                                );

                                let mut p = ui.painter();
                                draw_product_shadow(&mut p, poster_rect, RADIUS_CARD_ART, pal);
                                if let Some((img_id, iw, ih)) = tex {
                                    p.image(
                                        poster_rect,
                                        RADIUS_CARD_ART,
                                        img_id,
                                        cover_uv(iw, ih, poster_rect),
                                        Color::WHITE,
                                    );
                                } else {
                                    p.fill(poster_rect, RADIUS_CARD_ART, pal.tile_2);
                                }
                                if resp.hovered() {
                                    p.stroke(poster_rect, RADIUS_CARD_ART, 1.5, pal.accent);
                                }
                                p.text(
                                    vec2(card_rect.min.x, poster_rect.max.y + 6.0),
                                    &t_l,
                                    pal.ink,
                                );
                                p.text(
                                    vec2(card_rect.min.x, poster_rect.max.y + 24.0),
                                    &r_l,
                                    pal.ink_muted,
                                );
                            }
                        });
                    });
            }
        });
    });

    action
}

pub(super) fn draw_themes_section(
    view: &DetailView,
    ui: &mut Ui,
    pal: ApplePalette,
) -> DetailAction {
    let mut action = DetailAction::None;
    let (Some(ref detail), Some(ref themes)) = (&view.detail, &view.themes) else {
        return action;
    };
    let items: Vec<_> = themes
        .openings
        .iter()
        .chain(themes.endings.iter())
        .take(8)
        .collect();
    if items.is_empty() {
        return action;
    }

    let media_id = detail.card.id;
    let base_title = if view.prefer_russian {
        detail
            .russian_title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(detail.card.title.as_str())
    } else {
        detail.card.title.as_str()
    };

    ui.space(SPACE_LG);
    ui.with_max_width(1140.0, |ui| {
        ui.padded(vec2(SPACE_LG, 0.0), |ui| {
            ui.styled_text("Опенинги и эндинги", AppleType::display_md(), pal.ink);
            ui.space(SPACE_SM);
            ui.card(|ui| {
                ui.padded(vec2(SPACE_MD, SPACE_SM), |ui| {
                    for (idx, item) in items.iter().enumerate() {
                        if idx > 0 {
                            ui.space(4.0);
                            ui.separator();
                            ui.space(4.0);
                        }
                        let play_url = item.video_url.as_ref().or(item.audio_url.as_ref());
                        ui.horizontal(|ui| {
                            let label = format!("{} · {}", item.slug, item.title);
                            ui.vertical((ui.available_width() - 120.0).max(160.0), |ui| {
                                ui.styled_text(&label, AppleType::caption_strong(), pal.ink);
                                if !item.artist.is_empty() {
                                    ui.styled_text(
                                        item.artist.as_str(),
                                        AppleType::fine_print(),
                                        pal.ink_muted,
                                    );
                                }
                            });
                            ui.horizontal_right(|ui| {
                                if let Some(url) = play_url {
                                    if ui
                                        .add(Button::new("Слушать").icon(Icon::Play).small())
                                        .clicked()
                                    {
                                        action = DetailAction::OpenTheme {
                                            media_id,
                                            title: SmolStr::from(format!(
                                                "{base_title} · {}",
                                                item.title
                                            )),
                                            url: url.clone(),
                                        };
                                    }
                                }
                            });
                        });
                    }
                });
            });
        });
    });

    action
}

#[cfg(test)]
mod tests {
    use smol_str::SmolStr;

    use super::{DetailAction, DetailView, draw_overview_section};
    use crate::theme::ApplePalette;
    use aniwatch_types::{MediaCard, MediaDetail, MediaFormat, MediaId, ThemeSkin};
    use rust_glass::App;
    use rust_glass::headless::Headless;
    use rust_glass::input::Event;
    use rust_glass::prelude::*;
    use smallvec::smallvec;
    use std::num::NonZeroU32;
    use std::sync::Arc;

    fn sample_detail() -> MediaDetail {
        MediaDetail {
            card: MediaCard {
                id: MediaId::new(NonZeroU32::new(1).expect("nz")),
                mal_id: None,
                title: SmolStr::new_static("Frieren"),
                thumb_url: None,
                cover_url: None,
                genres: Arc::from([
                    SmolStr::new_static("Action"),
                    SmolStr::new_static("Fantasy"),
                ]),
                episodes: Some(28),
                year: Some(2023),
                score: None,
                format: MediaFormat::Tv,
                watch_status: None,
            },
            native_title: None,
            russian_title: None,
            banner_url: None,
            description: Box::from("An elf mage travels northward after the hero party disbands."),
            studios: smallvec![SmolStr::new_static("Madhouse")],
            tags: Box::default(),
            duration_mins: Some(24),
            season: None,
            is_adult: false,
            shiki_score: None,
            related: Box::default(),
            characters: Box::default(),
        }
    }

    fn headless_click(h: &mut Headless, app: &mut impl App, pos: Vec2) {
        h.step(app, 1.0 / 60.0, &[Event::PointerMoved(pos)]);
        h.step(app, 1.0 / 60.0, &[Event::PointerDown]);
        h.step(app, 1.0 / 60.0, &[Event::PointerUp]);
    }

    #[test]
    fn clicking_genre_and_studio_chips_emit_actions() {
        struct OverviewTestApp {
            view: DetailView,
            pal: ApplePalette,
            last_action: DetailAction,
        }
        impl App for OverviewTestApp {
            fn update(&mut self, ctx: &mut Context, _info: &rust_glass::FrameInfo) {
                let screen = ctx.screen;
                region(ctx, "overview-test", screen, |ui| {
                    let act = draw_overview_section(&mut self.view, ui, self.pal);
                    if !matches!(act, DetailAction::None) {
                        self.last_action = act;
                    }
                });
            }
        }

        let mut view = DetailView::new(false);
        view.detail = Some(sample_detail());
        view.cleaned_description =
            "An elf mage travels northward after the hero party disbands.".to_owned();
        let mut app = OverviewTestApp {
            view,
            pal: ApplePalette::for_skin(ThemeSkin::Amoled),
            last_action: DetailAction::None,
        };

        let mut h = Headless::new(1280, 720, 1.0).expect("headless");
        h.step(&mut app, 1.0 / 60.0, &[]);

        // Click first genre chip ("Экшен")
        let mut genre_y = 0.0_f32;
        for step in 0..15 {
            let y = 20.0 + step as f32 * 10.0;
            headless_click(&mut h, &mut app, vec2(148.0, y));
            if matches!(app.last_action, DetailAction::OpenGenre(_)) {
                genre_y = y;
                break;
            }
        }
        assert!(
            matches!(app.last_action, DetailAction::OpenGenre(ref g) if g == "Action"),
            "expected OpenGenre(Action), got {:?}",
            std::mem::discriminant(&app.last_action)
        );

        app.last_action = DetailAction::None;
        // Click studio chip ("Madhouse") strictly below genres
        let mut studio_y = 0.0_f32;
        for step in 0..18 {
            let y = genre_y + 36.0 + step as f32 * 10.0;
            headless_click(&mut h, &mut app, vec2(148.0, y));
            if matches!(app.last_action, DetailAction::OpenStudio(_)) {
                studio_y = y;
                break;
            }
        }
        assert!(
            matches!(app.last_action, DetailAction::OpenStudio(ref s) if s == "Madhouse"),
            "expected OpenStudio(Madhouse), got {:?}",
            std::mem::discriminant(&app.last_action)
        );
        assert!(studio_y > genre_y);
    }
}
