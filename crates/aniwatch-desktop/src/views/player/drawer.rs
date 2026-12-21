use aniwatch_core::CoreCommand;
use aniwatch_types::EpisodeNumber;
use aniwatch_types::video::{TranslationOption, VideoQuality, VideoSourceKind};
use rust_glass::prelude::*;

use crate::player::{
    MediaTrackKind, available_upscale_modes, effective_upscale_mode, upscale_mode_label,
};
use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, AppleType, SPACE_SM, SPACE_XS};

use super::{PlayerView, controls};

const BLOCK_SIZE: usize = 50;
const QUALITY_OPTIONS: [(VideoQuality, &str); 3] = [
    (VideoQuality::Q1080, "1080p"),
    (VideoQuality::Q720, "720p"),
    (VideoQuality::Q480, "480p"),
];
const SPEED_OPTIONS: [u16; 5] = [75, 100, 125, 150, 200];

pub(super) fn draw_episodes_drawer(
    view: &mut PlayerView,
    ctx: &mut Context,
    bridge: &CoreBridge,
    pal: ApplePalette,
) -> (Option<u16>, Option<aniwatch_types::MediaId>) {
    let screen = ctx.screen;
    let drawer_rect = rect(
        screen.max.x - 320.0,
        74.0,
        300.0,
        (screen.height() - 190.0).max(220.0),
    );
    let mut pick_ep = None;
    let mut pick_related = None;

    Panel::new("player-episodes-drawer", drawer_rect)
        .corner(20.0)
        .material(Material::THICK)
        .padding(14.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.styled_text("Серии", AppleType::body_strong(), ui.surface.text_color());
                ui.horizontal_right(|ui| {
                    if ui.add(Button::icon_only(Icon::Close).small().plain()).clicked() {
                        view.drawer_open = false;
                    }
                });
            });
            ui.space(SPACE_SM);
            pick_ep = draw_episodes_panel(view, ui, bridge, pal);
            if let Some(ref s) = view.session {
                if !s.related.is_empty() {
                    ui.space(SPACE_SM);
                    ui.separator();
                    ui.space(SPACE_XS);
                    ui.styled_text(
                        "Связанные тайтлы",
                        AppleType::caption_strong(),
                        pal.ink_muted,
                    );
                    ui.space(4.0);
                    let mut rels: Vec<_> = s.related.iter().collect();
                    rels.sort_by_key(|r| {
                        crate::views::detail::info::relation_order_rank(r.relation.as_str())
                    });
                    let full_w = ui.available_width();
                    for rel in rels.into_iter().take(4) {
                        let rel_kind =
                            crate::views::detail::info::format_relation_label(rel.relation.as_str());
                        let raw_title = rel
                            .russian_title
                            .as_deref()
                            .filter(|x| !x.trim().is_empty())
                            .unwrap_or(rel.title.as_str());
                        let short = crate::theme::truncate_text(raw_title, 26);
                        let label = format!("{rel_kind}: {short}");
                        if ui.add(Button::new(&label).small().width(full_w)).clicked() {
                            pick_related = Some(rel.id);
                        }
                        ui.space(3.0);
                    }
                }
            }
        });

    (pick_ep, pick_related)
}

fn draw_episodes_panel(
    view: &mut PlayerView,
    ui: &mut Ui,
    bridge: &CoreBridge,
    pal: ApplePalette,
) -> Option<u16> {
    let Some(ref mut session) = view.session else {
        ui.styled_text(
            "Список серий доступен при онлайн-просмотре",
            AppleType::caption(),
            pal.ink_muted,
        );
        return None;
    };

    let numbers = &session.episodes.numbers;
    let watched = &session.episodes.watched;
    let titles = &session.episodes.titles;
    let op_starts = &session.episodes.opening_start_sec;
    let op_ends = &session.episodes.opening_end_sec;
    let active_ep = session.episode;
    let count = numbers.len();
    if count == 0 {
        ui.styled_text("Серии отсутствуют", AppleType::caption(), pal.ink_muted);
        return None;
    }

    let mut ordered: Vec<usize> = (0..count).collect();
    if view.ep_reverse {
        ordered.reverse();
    }
    let q = view.ep_query.trim().to_lowercase();
    let filtered: Vec<usize> = if q.is_empty() {
        ordered
    } else {
        ordered
            .into_iter()
            .filter(|&i| {
                numbers[i].to_string().contains(&q)
                    || titles.get(i).is_some_and(|t| t.to_lowercase().contains(&q))
            })
            .collect()
    };

    let mut visible: Vec<usize> = Vec::new();
    if count > 12 {
        ui.horizontal(|ui| {
            ui.spacing = 6.0;
            ui.add(
                TextEdit::new(&mut view.ep_query)
                    .search()
                    .hint("№ серии…")
                    .width(104.0),
            );

            if q.is_empty() && filtered.len() > BLOCK_SIZE {
                let block_count = filtered.len().div_ceil(BLOCK_SIZE);
                if view.ep_block >= block_count {
                    view.ep_block = 0;
                }
                let labels: Vec<String> = (0..block_count)
                    .map(|b| {
                        let s = b * BLOCK_SIZE;
                        let e = ((b + 1) * BLOCK_SIZE).min(filtered.len()) - 1;
                        format!("{}–{}", numbers[filtered[s]], numbers[filtered[e]])
                    })
                    .collect();
                let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                ComboBox::new(&mut view.ep_block, &refs)
                    .width(98.0)
                    .show(ui);
                let s = view.ep_block * BLOCK_SIZE;
                let e = (s + BLOCK_SIZE).min(filtered.len());
                visible.extend_from_slice(&filtered[s..e]);
            } else {
                visible = filtered;
            }

            if ui
                .add(
                    Button::icon_only(Icon::ChevronsUpDown)
                        .small()
                        .selected(view.ep_reverse),
                )
                .clicked()
            {
                view.ep_reverse = !view.ep_reverse;
                view.ep_block = 0;
            }
        });
        ui.space(SPACE_XS);
    } else {
        visible = filtered;
    }

    let mut picked = None;
    let mut toggle_watched: Option<(usize, u16, bool, u32)> = None;
    let media_id = session.media_id;
    let durations = &session.episodes.duration_sec;
    ScrollArea::new()
        .id("player-drawer-list")
        .show_rows(ui, 38.0, visible.len(), |ui, range| {
            let row_w = ui.available_width();
            for pos in range {
                let i = visible[pos];
                let ep = numbers[i];
                let is_cur = ep == active_ep;
                let is_w = watched.get(i).copied().unwrap_or(false);
                let dur = durations.get(i).copied().unwrap_or(0);
                let op_hint = match (
                    op_starts.get(i).copied().flatten(),
                    op_ends.get(i).copied().flatten(),
                ) {
                    (Some(s), Some(e)) if e > s => {
                        format!(" · OP {}", controls::fmt_time(e))
                    }
                    _ => String::new(),
                };
                let label = format!("Серия {ep}{op_hint}");
                ui.horizontal(|ui| {
                    ui.spacing = 6.0;
                    if ui
                        .add(
                            Button::new(&label)
                                .width((row_w - 38.0).max(120.0))
                                .selected(is_cur),
                        )
                        .clicked()
                    {
                        picked = Some(ep);
                    }
                    let check_btn = if is_w {
                        Button::icon_only(Icon::Check).small().tinted(pal.green)
                    } else {
                        Button::icon_only(Icon::Check).small().plain()
                    };
                    if ui.add(check_btn).clicked() {
                        toggle_watched = Some((i, ep, !is_w, dur));
                    }
                });
            }
        });
    if let Some((idx, ep_num, next_watched, dur)) = toggle_watched {
        if let Some(slot) = session.episodes.watched.get_mut(idx) {
            *slot = next_watched;
        }
        if let Ok(ep) = EpisodeNumber::try_from(ep_num) {
            bridge.dispatch(CoreCommand::MarkEpisodeWatched {
                media_id,
                episode: ep,
                watched: next_watched,
                duration_sec: dur,
            });
        }
    }
    picked
}

pub(super) fn draw_settings_popover(
    view: &mut PlayerView,
    ctx: &mut Context,
    bridge: &CoreBridge,
    pal: ApplePalette,
    cur_speed_x100: u16,
) -> Rect {
    let screen = ctx.screen;
    let pop_w = 340.0_f32.min((screen.width() - 32.0).max(260.0));
    let pop_h = 430.0_f32.min((screen.height() - 140.0).max(240.0));
    let pop_rect = rect(
        screen.max.x - pop_w - 20.0,
        (screen.max.y - 114.0 - pop_h).max(74.0),
        pop_w,
        pop_h,
    );

    let tracks = bridge.player_tracks();
    let audio_tracks: Vec<_> = tracks
        .iter()
        .filter(|t| t.kind == MediaTrackKind::Audio)
        .cloned()
        .collect();
    let sub_tracks: Vec<_> = tracks
        .iter()
        .filter(|t| t.kind == MediaTrackKind::Sub)
        .cloned()
        .collect();

    let mut switch_quality: Option<VideoQuality> = None;
    let mut switch_translation: Option<(VideoSourceKind, smol_str::SmolStr)> = None;
    let mut pick_speed: Option<u16> = None;
    let mut pick_upscale = None;
    let mut toggle_auto_next = None;
    let mut toggle_auto_skip = None;
    let mut toggle_auto_skip_ed = false;
    let mut toggle_auto_next_ed = false;
    let mut pick_hud_ms: Option<u32> = None;
    let mut launch_external = false;
    let mut pick_audio: Option<i64> = None;
    let mut pick_sub: Option<Option<i64>> = None;

    let session_meta = view.session.as_ref().filter(|s| !s.is_theme).map(|s| {
        (
            s.quality,
            s.source,
            s.translation_id.clone(),
            s.translations.clone(),
        )
    });

    Panel::new("player-settings-popover", pop_rect)
        .corner(20.0)
        .material(Material::THICK)
        .padding(14.0)
        .show(ctx, |ui| {
            let fg = ui.surface.text_color();
            ui.horizontal(|ui| {
                ui.styled_text("Настройки плеера", AppleType::body_strong(), fg);
                ui.horizontal_right(|ui| {
                    if ui.add(Button::icon_only(Icon::Close).small().plain()).clicked() {
                        view.settings_open = false;
                    }
                });
            });
            ui.space(SPACE_SM);

            ScrollArea::new()
                .id("player-settings-scroll")
                .show(ui, |ui| {
                    let full_w = ui.available_width();

                    if let Some((cur_q, cur_src, cur_tr_id, trs)) = &session_meta {
                        ui.styled_text("Качество", AppleType::caption_strong(), pal.ink_muted);
                        ui.space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing = 6.0;
                            for (q, lbl) in QUALITY_OPTIONS {
                                if ui
                                    .add(Button::new(lbl).small().selected(*cur_q == q))
                                    .clicked()
                                    && *cur_q != q
                                {
                                    switch_quality = Some(q);
                                }
                            }
                        });
                        ui.space(SPACE_SM);

                        if trs.len() > 1 {
                            ui.styled_text("Озвучка", AppleType::caption_strong(), pal.ink_muted);
                            ui.space(4.0);
                            let has_both = trs.iter().any(|t| t.kind == VideoSourceKind::Aniliberty)
                                && trs.iter().any(|t| t.kind == VideoSourceKind::Kodik);
                            let labels: Vec<String> =
                                trs.iter().map(|t| format_translation_label(t, has_both)).collect();
                            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                            let mut idx = trs
                                .iter()
                                .position(|t| t.kind == *cur_src && t.id == *cur_tr_id)
                                .unwrap_or(0);
                            let prev = idx;
                            ComboBox::new(&mut idx, &refs).width(full_w).show(ui);
                            if idx != prev {
                                if let Some(t) = trs.get(idx) {
                                    switch_translation = Some((t.kind, t.id.clone()));
                                }
                            }
                            ui.space(SPACE_SM);
                        }
                    }

                    ui.styled_text("Апскейлер", AppleType::caption_strong(), pal.ink_muted);
                    ui.space(4.0);
                    let modes = available_upscale_modes();
                    let active_up = effective_upscale_mode(view.preferred_upscale);
                    let up_labels: Vec<&str> = modes.iter().map(|&m| upscale_mode_label(m)).collect();
                    let mut up_idx = modes.iter().position(|&m| m == active_up).unwrap_or(0);
                    let prev_up = up_idx;
                    ComboBox::new(&mut up_idx, &up_labels).width(full_w).show(ui);
                    if up_idx != prev_up {
                        if let Some(&picked) = modes.get(up_idx) {
                            pick_upscale = Some(picked);
                        }
                    }
                    ui.space(SPACE_SM);

                    ui.styled_text("Скорость", AppleType::caption_strong(), pal.ink_muted);
                    ui.space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing = 6.0;
                        for spd in SPEED_OPTIONS {
                            let lbl = controls::fmt_speed(spd);
                            if ui
                                .add(Button::new(&lbl).small().selected(cur_speed_x100 == spd))
                                .clicked()
                            {
                                pick_speed = Some(spd);
                            }
                        }
                    });
                    ui.space(SPACE_SM);

                    if audio_tracks.len() > 1 {
                        ui.styled_text("Аудиодорожка", AppleType::caption_strong(), pal.ink_muted);
                        ui.space(4.0);
                        let labels: Vec<String> = audio_tracks
                            .iter()
                            .enumerate()
                            .map(|(i, t)| format_track_label(i + 1, t.title.as_deref(), t.lang.as_deref()))
                            .collect();
                        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                        let mut idx = audio_tracks.iter().position(|t| t.selected).unwrap_or(0);
                        let prev = idx;
                        ComboBox::new(&mut idx, &refs).width(full_w).show(ui);
                        if idx != prev {
                            if let Some(t) = audio_tracks.get(idx) {
                                pick_audio = Some(t.id);
                            }
                        }
                        ui.space(SPACE_SM);
                    }

                    if !sub_tracks.is_empty() {
                        ui.styled_text("Субтитры", AppleType::caption_strong(), pal.ink_muted);
                        ui.space(4.0);
                        let mut labels = Vec::with_capacity(sub_tracks.len() + 1);
                        labels.push("Выкл".to_owned());
                        for (i, t) in sub_tracks.iter().enumerate() {
                            labels.push(format_track_label(
                                i + 1,
                                t.title.as_deref(),
                                t.lang.as_deref(),
                            ));
                        }
                        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                        let mut idx = sub_tracks
                            .iter()
                            .position(|t| t.selected)
                            .map_or(0, |p| p + 1);
                        let prev = idx;
                        ComboBox::new(&mut idx, &refs).width(full_w).show(ui);
                        if idx != prev {
                            pick_sub = if idx == 0 {
                                Some(None)
                            } else {
                                sub_tracks.get(idx - 1).map(|t| Some(t.id))
                            };
                        }
                        ui.space(SPACE_SM);
                    }

                    ui.separator();
                    ui.space(SPACE_XS);
                    ui.horizontal(|ui| {
                        ui.styled_text("Автопереключение серий", AppleType::caption(), fg);
                        ui.horizontal_right(|ui| {
                            let prev = view.preferred_auto_next;
                            ui.add(Toggle::new(&mut view.preferred_auto_next));
                            if view.preferred_auto_next != prev {
                                toggle_auto_next = Some(view.preferred_auto_next);
                            }
                        });
                    });
                    ui.space(SPACE_XS);
                    ui.horizontal(|ui| {
                        ui.styled_text("Автопропуск опенинга", AppleType::caption(), fg);
                        ui.horizontal_right(|ui| {
                            let prev = view.preferred_auto_skip;
                            ui.add(Toggle::new(&mut view.preferred_auto_skip));
                            if view.preferred_auto_skip != prev {
                                toggle_auto_skip = Some(view.preferred_auto_skip);
                            }
                        });
                    });
                    ui.space(SPACE_XS);
                    ui.horizontal(|ui| {
                        ui.styled_text("Автопропуск эндинга", AppleType::caption(), fg);
                        ui.horizontal_right(|ui| {
                            let prev = view.extra_prefs.auto_skip_ending;
                            ui.add(Toggle::new(&mut view.extra_prefs.auto_skip_ending));
                            if view.extra_prefs.auto_skip_ending != prev {
                                toggle_auto_skip_ed = true;
                            }
                        });
                    });
                    ui.space(SPACE_XS);
                    ui.horizontal(|ui| {
                        ui.styled_text("Автопереключение при ED (5 с)", AppleType::caption(), fg);
                        ui.horizontal_right(|ui| {
                            let prev = view.extra_prefs.auto_next_on_ending;
                            ui.add(Toggle::new(&mut view.extra_prefs.auto_next_on_ending));
                            if view.extra_prefs.auto_next_on_ending != prev {
                                toggle_auto_next_ed = true;
                            }
                        });
                    });
                    ui.space(SPACE_SM);
                    ui.styled_text("Автоскрытие HUD", AppleType::caption_strong(), pal.ink_muted);
                    ui.space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing = 6.0;
                        for (ms, lbl) in [(1500u32, "1.5 с"), (2500, "2.5 с"), (4000, "4 с"), (6000, "6 с")] {
                            if ui
                                .add(
                                    Button::new(lbl)
                                        .small()
                                        .selected(view.extra_prefs.hud_auto_hide_ms == ms),
                                )
                                .clicked()
                            {
                                pick_hud_ms = Some(ms);
                            }
                        }
                    });
                    ui.space(SPACE_SM);
                    ui.styled_text("Субтитры и звук", AppleType::caption_strong(), pal.ink_muted);
                    ui.space(4.0);
                    let mut sub_changed = false;
                    let mut norm_changed = false;
                    ui.horizontal(|ui| {
                        ui.spacing = 6.0;
                        let sz_label = format!("Размер: {}%", view.adv_prefs.sub_scale_pct);
                        ui.styled_text(&sz_label, AppleType::caption(), fg);
                        if ui.add(Button::new("−").small()).clicked() {
                            view.adv_prefs.sub_scale_pct =
                                view.adv_prefs.sub_scale_pct.saturating_sub(10).max(50);
                            sub_changed = true;
                        }
                        if ui.add(Button::new("+").small()).clicked() {
                            view.adv_prefs.sub_scale_pct =
                                (view.adv_prefs.sub_scale_pct + 10).min(200);
                            sub_changed = true;
                        }
                    });
                    ui.space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing = 6.0;
                        let delay_s = f32::from(view.adv_prefs.sub_delay_ms as i16) / 1000.0;
                        let d_label = format!("Сдвиг: {delay_s:+.1} с");
                        ui.styled_text(&d_label, AppleType::caption(), fg);
                        if ui.add(Button::new("−0.5").small()).clicked() {
                            view.adv_prefs.sub_delay_ms =
                                (view.adv_prefs.sub_delay_ms - 500).max(-10_000);
                            sub_changed = true;
                        }
                        if ui.add(Button::new("+0.5").small()).clicked() {
                            view.adv_prefs.sub_delay_ms =
                                (view.adv_prefs.sub_delay_ms + 500).min(10_000);
                            sub_changed = true;
                        }
                    });
                    ui.space(4.0);
                    ui.horizontal(|ui| {
                        ui.styled_text("Нормализация звука", AppleType::caption(), fg);
                        ui.horizontal_right(|ui| {
                            let prev = view.adv_prefs.audio_normalize;
                            ui.add(Toggle::new(&mut view.adv_prefs.audio_normalize));
                            if view.adv_prefs.audio_normalize != prev {
                                norm_changed = true;
                            }
                        });
                    });
                    if sub_changed {
                        bridge.set_sub_scale(view.adv_prefs.sub_scale_pct);
                        bridge.set_sub_delay_ms(view.adv_prefs.sub_delay_ms);
                        view.save_adv_prefs(bridge);
                    }
                    if norm_changed {
                        bridge.set_audio_normalize(view.adv_prefs.audio_normalize);
                        view.save_adv_prefs(bridge);
                    }
                    if view.last_request.is_some() {
                        ui.space(SPACE_SM);
                        if ui
                            .add(Button::new("Открыть во внешнем MPV").width(full_w).small())
                            .clicked()
                        {
                            launch_external = true;
                        }
                    }
                });
        });

    if toggle_auto_skip_ed || toggle_auto_next_ed {
        view.save_extra_prefs(bridge);
    }
    if let Some(ms) = pick_hud_ms {
        view.extra_prefs.hud_auto_hide_ms = ms;
        view.save_extra_prefs(bridge);
    }
    if launch_external {
        view.open_current_in_external_mpv(bridge);
    }

    if let Some(q) = switch_quality {
        view.switch_quality(q, bridge);
    }
    if let Some((src, tr_id)) = switch_translation {
        view.switch_translation(src, tr_id, bridge);
    }
    if let Some(spd) = pick_speed {
        view.party_set_speed(spd, ctx, bridge);
        view.reveal_hud();
    }
    if let Some(mode) = pick_upscale {
        view.set_upscale_mode(mode, bridge);
    }
    if let Some(id) = pick_audio {
        bridge.set_player_audio_track(id);
    }
    if let Some(sub) = pick_sub {
        bridge.set_player_sub_track(sub);
    }
    if toggle_auto_next.is_some() || toggle_auto_skip.is_some() {
        let mut settings = bridge.core().get_settings().unwrap_or_default();
        if let Some(v) = toggle_auto_next {
            settings.auto_next_episode = v;
        }
        if let Some(v) = toggle_auto_skip {
            settings.auto_skip_opening = v;
        }
        bridge.dispatch(CoreCommand::UpdateSettings(Box::new(settings)));
    }

    pop_rect
}

pub(super) fn draw_shortcuts_overlay(
    view: &mut PlayerView,
    ctx: &mut Context,
    pal: ApplePalette,
) -> Rect {
    let screen = ctx.screen;
    let rect_box = Rect::from_center_size(screen.center(), vec2(380.0, 340.0));
    let rows: [(&str, &str); 10] = [
        ("Space / K", "Пауза / продолжить"),
        ("← / →", "Перемотка -5 / +5 с"),
        ("J / L", "Перемотка -10 / +10 с"),
        ("Shift + ← / →", "Прыжок -85 / +85 с (OP)"),
        ("↑ / ↓ или колесо", "Громкость ±5%"),
        ("M", "Выключить / включить звук"),
        ("N / P (PgDn/PgUp)", "Следующая / пред. серия"),
        ("F / F11 / 2× клик", "Полный экран"),
        ("?", "Показать / скрыть подсказку"),
        ("Esc", "Закрыть меню / выйти"),
    ];

    Panel::new("player-shortcuts-panel", rect_box)
        .corner(20.0)
        .material(Material::THICK)
        .padding(18.0)
        .show(ctx, |ui| {
            let fg = ui.surface.text_color();
            ui.horizontal(|ui| {
                ui.styled_text("Горячие клавиши", AppleType::body_strong(), fg);
                ui.horizontal_right(|ui| {
                    if ui.add(Button::icon_only(Icon::Close).small().plain()).clicked() {
                        view.shortcuts_open = false;
                    }
                });
            });
            ui.space(SPACE_SM);
            for (key, desc) in rows {
                ui.horizontal(|ui| {
                    ui.styled_text(key, AppleType::caption_strong(), pal.accent);
                    ui.horizontal_right(|ui| {
                        ui.styled_text(desc, AppleType::caption(), fg);
                    });
                });
                ui.space(6.0);
            }
        });

    rect_box
}

fn format_translation_label(t: &TranslationOption, show_source: bool) -> String {
    if !show_source {
        return t.title.to_string();
    }
    let src = match t.kind {
        VideoSourceKind::Aniliberty => "AniLib",
        VideoSourceKind::Kodik => "Kodik",
    };
    format!("{} · {}", t.title, src)
}

fn format_track_label(num: usize, title: Option<&str>, lang: Option<&str>) -> String {
    match (title, lang) {
        (Some(t), Some(l)) if !t.eq_ignore_ascii_case(l) => format!("{t} ({l})"),
        (Some(t), _) => t.to_owned(),
        (None, Some(l)) => format!("Дорожка {num} ({l})"),
        (None, None) => format!("Дорожка {num}"),
    }
}
