use std::time::{SystemTime, UNIX_EPOCH};

use aniwatch_types::{ImageVariant, LoadPriority};
use rust_glass::prelude::*;
use smol_str::SmolStr;

use crate::image_cache::{L1ImageCache, synthetic_image_media_id};
use crate::runtime::CoreBridge;
use crate::theme::{
    ApplePalette, AppleType, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, cover_uv, truncate_text,
};

use super::DetailView;

const COMMENT_COLLAPSE_CHARS: usize = 420;

enum CommentUiAction {
    ToggleExpand(u64),
    ToggleSpoiler(u64),
}

pub(super) fn draw_comments_section(
    view: &mut DetailView,
    ui: &mut Ui,
    bridge: &CoreBridge,
    cache: &mut L1ImageCache,
    pal: ApplePalette,
) {
    if view.detail.is_none() {
        return;
    }

    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));

    ui.space(SPACE_LG);
    ui.with_max_width(1140.0, |ui| {
        ui.padded(vec2(SPACE_LG, 0.0), |ui| {
            // Header row: title + count + sort toggle
            ui.horizontal(|ui| {
                ui.spacing = SPACE_SM;
                ui.styled_text("Комментарии Shikimori", AppleType::display_md(), pal.ink);
                if !view.comments.is_empty() {
                    let count_str = format!(
                        "{}{}",
                        view.comments.len(),
                        if view.comments_has_more { "+" } else { "" }
                    );
                    ui.styled_text(&count_str, AppleType::caption(), pal.ink_muted);
                }
                let sort_label = if view.comments_desc {
                    "Сначала новые"
                } else {
                    "Сначала старые"
                };
                if ui
                    .add(
                        Button::new(sort_label)
                            .icon(Icon::ChevronsUpDown)
                            .small()
                            .selected(!view.comments_desc),
                    )
                    .clicked()
                {
                    view.comments_desc = !view.comments_desc;
                    view.comments.clear();
                    view.comments_expanded.clear();
                    view.comments_spoilers_revealed.clear();
                    view.comments_page = 0;
                    view.comments_has_more = false;
                    view.request_comments_page(1, bridge);
                }
            });
            ui.space(SPACE_SM);

            if view.comments_loading && view.comments.is_empty() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.space(SPACE_SM);
                    ui.styled_text(
                        "Загрузка комментариев с Shikimori…",
                        AppleType::caption(),
                        pal.ink_muted,
                    );
                });
                return;
            }

            if let Some(ref err) = view.comments_error {
                if view.comments.is_empty() {
                    let err_msg = err.clone();
                    let mut retry = false;
                    ui.card(|ui| {
                        ui.padded(vec2(SPACE_LG, SPACE_MD), |ui| {
                            ui.styled_text(
                                "Не удалось загрузить комментарии",
                                AppleType::body_strong(),
                                pal.ink,
                            );
                            ui.space(4.0);
                            ui.styled_text(
                                err_msg.as_str(),
                                AppleType::caption(),
                                pal.ink_muted,
                            );
                            ui.space(SPACE_SM);
                            if ui.add(Button::new("Повторить").small()).clicked() {
                                retry = true;
                            }
                        });
                    });
                    if retry {
                        view.request_comments_page(1, bridge);
                    }
                    return;
                }
            }

            if view.comments.is_empty() {
                ui.card(|ui| {
                    ui.padded(vec2(SPACE_LG, SPACE_MD), |ui| {
                        ui.styled_text(
                            "Комментариев пока нет",
                            AppleType::body_strong(),
                            pal.ink,
                        );
                        ui.space(4.0);
                        ui.styled_text(
                            "На Shikimori пока нет обсуждений для этого тайтла.",
                            AppleType::caption(),
                            pal.ink_muted,
                        );
                    });
                });
                return;
            }

            let count = view.comments.len();
            let mut deferred_action: Option<CommentUiAction> = None;

            ui.card(|ui| {
                ui.padded(vec2(SPACE_LG, SPACE_MD), |ui| {
                    for idx in 0..count {
                        if idx > 0 {
                            ui.space(SPACE_SM);
                            ui.separator();
                            ui.space(SPACE_SM);
                        }

                        let comment = &view.comments[idx];
                        let is_expanded = view.comments_expanded.contains(&comment.id);
                        let is_revealed = view.comments_spoilers_revealed.contains(&comment.id);

                        let avatar_tex = comment.avatar_url.clone().and_then(|url| {
                            let synth_id = synthetic_image_media_id(url.as_str());
                            super::DetailView::ensure_image(
                                synth_id,
                                ImageVariant::Thumb,
                                url,
                                96,
                                96,
                                false,
                                LoadPriority::Preload,
                                cache,
                                bridge,
                            )
                        });

                        // Author row
                        ui.horizontal(|ui| {
                            ui.spacing = SPACE_SM;
                            let avatar_rect = ui.allocate(vec2(34.0, 34.0));
                            let initial = comment
                                .author
                                .chars()
                                .next()
                                .map(|c| c.to_uppercase().to_string())
                                .unwrap_or_else(|| "?".to_owned());
                            let initial_layout =
                                ui.layout_text(&initial, &AppleType::caption_strong());

                            {
                                let mut p = ui.painter();
                                if let Some((img_id, iw, ih)) = avatar_tex {
                                    p.image(
                                        avatar_rect,
                                        Corner::Capsule,
                                        img_id,
                                        cover_uv(iw, ih, avatar_rect),
                                        Color::WHITE,
                                    );
                                } else {
                                    p.fill(avatar_rect, Corner::Capsule, pal.tile_2);
                                    let pos = vec2(
                                        avatar_rect.center().x - initial_layout.size.x * 0.5,
                                        avatar_rect.center().y - initial_layout.size.y * 0.5,
                                    );
                                    p.text(pos, &initial_layout, pal.ink_muted);
                                }
                                p.stroke(avatar_rect, Corner::Capsule, 1.0, pal.hairline);
                            }

                            ui.styled_text(
                                comment.author.as_str(),
                                AppleType::caption_strong(),
                                pal.ink,
                            );

                            if comment.created_at_sec > 0 {
                                let time_str = format_comment_time(comment.created_at_sec, now_sec);
                                ui.styled_text(&time_str, AppleType::fine_print(), pal.ink_muted);
                            }

                            if comment.is_summary {
                                ui.styled_text("Отзыв", AppleType::fine_print(), pal.accent);
                            }
                            if comment.is_offtopic {
                                ui.styled_text("Оффтоп", AppleType::fine_print(), pal.orange);
                            }
                            if comment.has_spoiler {
                                ui.styled_text("Спойлер", AppleType::fine_print(), pal.red);
                            }
                        });

                        ui.space(SPACE_XS);

                        // Body or spoiler gate
                        if comment.has_spoiler && !is_revealed {
                            if ui
                                .add(Button::new("Показать спойлер").icon(Icon::Eye).small())
                                .clicked()
                            {
                                deferred_action = Some(CommentUiAction::ToggleSpoiler(comment.id));
                            }
                        } else {
                            let w = ui.available_width().max(240.0);
                            let total_chars = comment.body.chars().count();
                            let long = total_chars > COMMENT_COLLAPSE_CHARS;
                            if long && !is_expanded {
                                let short = truncate_text(&comment.body, COMMENT_COLLAPSE_CHARS);
                                ui.styled_text(
                                    &short,
                                    AppleType::caption().wrap(w),
                                    pal.ink_secondary,
                                );
                                ui.space(4.0);
                                ui.horizontal(|ui| {
                                    ui.spacing = SPACE_SM;
                                    if ui.link("Показать полностью").clicked() {
                                        deferred_action =
                                            Some(CommentUiAction::ToggleExpand(comment.id));
                                    }
                                    if comment.has_spoiler && ui.link("Скрыть спойлер").clicked() {
                                        deferred_action =
                                            Some(CommentUiAction::ToggleSpoiler(comment.id));
                                    }
                                });
                            } else {
                                ui.styled_text(
                                    &comment.body,
                                    AppleType::caption().wrap(w),
                                    pal.ink_secondary,
                                );
                                if long || comment.has_spoiler {
                                    ui.space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing = SPACE_SM;
                                        if long && ui.link("Свернуть").clicked() {
                                            deferred_action =
                                                Some(CommentUiAction::ToggleExpand(comment.id));
                                        }
                                        if comment.has_spoiler
                                            && ui.link("Скрыть спойлер").clicked()
                                        {
                                            deferred_action =
                                                Some(CommentUiAction::ToggleSpoiler(comment.id));
                                        }
                                    });
                                }
                            }
                        }
                    }
                });
            });

            if let Some(act) = deferred_action {
                match act {
                    CommentUiAction::ToggleExpand(id) => {
                        if !view.comments_expanded.remove(&id) {
                            view.comments_expanded.insert(id);
                        }
                    }
                    CommentUiAction::ToggleSpoiler(id) => {
                        if !view.comments_spoilers_revealed.remove(&id) {
                            view.comments_spoilers_revealed.insert(id);
                        }
                    }
                }
            }

            // Pagination / Footer
            ui.space(SPACE_SM);
            if view.comments_loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.space(SPACE_SM);
                    ui.styled_text("Загрузка комментариев…", AppleType::caption(), pal.ink_muted);
                });
            } else if let Some(ref err) = view.comments_error {
                let err_msg = err.clone();
                let mut retry = false;
                ui.horizontal(|ui| {
                    ui.spacing = SPACE_SM;
                    ui.styled_text(err_msg.as_str(), AppleType::caption(), pal.red);
                    if ui.add(Button::new("Повторить").small()).clicked() {
                        retry = true;
                    }
                });
                if retry {
                    let next_page = view.comments_page.saturating_add(1).max(1);
                    view.request_comments_page(next_page, bridge);
                }
            } else if view.comments_has_more && ui.add(Button::new("Загрузить ещё")).clicked() {
                let next_page = view.comments_page.saturating_add(1).max(1);
                view.request_comments_page(next_page, bridge);
            }
        });
    });
}

fn format_comment_time(created_at_sec: i64, now_sec: i64) -> SmolStr {
    let diff = now_sec.saturating_sub(created_at_sec);
    if diff < 60 {
        return SmolStr::new_static("только что");
    }
    if diff < 3600 {
        return SmolStr::from(format!("{} мин назад", diff / 60));
    }
    if diff < 86_400 {
        return SmolStr::from(format!("{} ч назад", diff / 3600));
    }
    let days = diff / 86_400;
    if days < 30 {
        return SmolStr::from(format!("{days} дн. назад"));
    }

    // Howard Hinnant's civil-from-days algorithm for DD.MM.YYYY
    let z = created_at_sec.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    SmolStr::from(format!("{d:02}.{m:02}.{year:04}"))
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::sync::Arc;

    use aniwatch_types::{
        MediaCard, MediaDetail, MediaFormat, MediaId, ShikimoriComment, ThemeSkin,
    };
    use rust_glass::App;
    use rust_glass::headless::Headless;
    use rust_glass::input::Event;
    use rust_glass::prelude::*;
    use smallvec::smallvec;
    use smol_str::SmolStr;

    use super::{DetailView, draw_comments_section, format_comment_time};
    use crate::image_cache::L1ImageCache;
    use crate::runtime::CoreBridge;
    use crate::theme::ApplePalette;

    #[test]
    fn formats_relative_and_absolute_comment_times() {
        let now = 1_765_000_000;
        assert_eq!(format_comment_time(now - 10, now), "только что");
        assert_eq!(format_comment_time(now - 300, now), "5 мин назад");
        assert_eq!(format_comment_time(now - 7200, now), "2 ч назад");
        assert_eq!(format_comment_time(now - 5 * 86_400, now), "5 дн. назад");
        // 2024-01-15T00:00:00Z == 1705276800
        assert_eq!(format_comment_time(1_705_276_800, now), "15.01.2024");
    }

    #[test]
    fn comments_section_renders_and_reveals_spoiler() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "aniwatch_comments_ui_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
        let bridge = CoreBridge::start_for_test(&tmp_dir).expect("start test bridge");

        let mut view = DetailView::new(false);
        let media_id = MediaId::new(NonZeroU32::new(1).expect("nz"));
        view.loading_id = Some(media_id);
        view.detail = Some(MediaDetail {
            card: MediaCard {
                id: media_id,
                mal_id: None,
                title: SmolStr::new_static("Frieren"),
                thumb_url: None,
                cover_url: None,
                genres: Arc::from([]),
                episodes: Some(28),
                year: Some(2023),
                score: None,
                format: MediaFormat::Tv,
                watch_status: None,
            },
            native_title: None,
            russian_title: None,
            banner_url: None,
            description: Box::from("Desc"),
            studios: smallvec![],
            tags: Box::default(),
            duration_mins: None,
            season: None,
            is_adult: false,
            shiki_score: None,
            related: Box::default(),
            characters: Box::default(),
        });
        view.comments = vec![ShikimoriComment {
            id: 42,
            author: SmolStr::new_static("Mizuhara"),
            avatar_url: None,
            body: Box::from("Секретный сюжетный поворот"),
            created_at_sec: 1_705_276_800,
            is_offtopic: false,
            is_summary: false,
            has_spoiler: true,
        }];

        struct CommentsTestApp {
            view: DetailView,
            bridge: CoreBridge,
            cache: L1ImageCache,
            pal: ApplePalette,
        }
        impl App for CommentsTestApp {
            fn update(&mut self, ctx: &mut Context, _info: &rust_glass::FrameInfo) {
                let screen = ctx.screen;
                region(ctx, "comments-test", screen, |ui| {
                    draw_comments_section(
                        &mut self.view,
                        ui,
                        &self.bridge,
                        &mut self.cache,
                        self.pal,
                    );
                });
            }
        }

        let mut app = CommentsTestApp {
            view,
            bridge,
            cache: L1ImageCache::with_defaults(),
            pal: ApplePalette::for_skin(ThemeSkin::Amoled),
        };

        let mut h = Headless::new(1280, 720, 1.0).expect("headless");
        h.step(&mut app, 1.0 / 60.0, &[]);
        assert!(!app.view.comments_spoilers_revealed.contains(&42));

        // Click "Показать спойлер" button (centered 1140px container + card padding starts around x=118)
        for step in 0..24 {
            let y = 70.0 + step as f32 * 10.0;
            h.step(&mut app, 1.0 / 60.0, &[Event::PointerMoved(vec2(160.0, y))]);
            h.step(&mut app, 1.0 / 60.0, &[Event::PointerDown]);
            h.step(&mut app, 1.0 / 60.0, &[Event::PointerUp]);
            if app.view.comments_spoilers_revealed.contains(&42) {
                break;
            }
        }
        assert!(app.view.comments_spoilers_revealed.contains(&42));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
