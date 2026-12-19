use aniwatch_core::CoreCommand;
use aniwatch_types::video::{VideoQuality, VideoSourceKind};
use aniwatch_types::{DownloadEpisodeRequest, DownloadStatus, EpisodeNumber};
use rust_glass::prelude::*;

use crate::theme::{
    ApplePalette, AppleType, RADIUS_MD, SPACE_LG, SPACE_MD, SPACE_SM,
};

use super::{DetailAction, DetailView};

const QUALITY_LABELS: [&str; 3] = ["1080p", "720p", "480p"];
const VIEW_MODE_LABELS: [&str; 2] = ["Список", "Сетка"];
const BLOCK_SIZE: usize = 50;

pub(super) fn draw_episodes_section(
    view: &mut DetailView,
    ui: &mut Ui,
    bridge: &crate::runtime::CoreBridge,
    pal: ApplePalette,
) -> DetailAction {
    let mut action = DetailAction::None;

    ui.with_max_width(1140.0, |ui| {
        ui.padded(vec2(SPACE_LG, 0.0), |ui| {
            ui.styled_text("Серии", AppleType::display_md(), pal.ink);
            ui.space(SPACE_SM);
            if view.sources_loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.space(SPACE_SM);
                    ui.styled_text(
                        "Поиск источников и озвучек…",
                        AppleType::caption(),
                        pal.ink_muted,
                    );
                });
                return;
            }

            if view.translations.is_empty() {
                let mut retry = false;
                ui.card(|ui| {
                    ui.padded(vec2(SPACE_LG, SPACE_LG), |ui| {
                        ui.styled_text(
                            "Источники видео не найдены",
                            AppleType::body_strong(),
                            pal.ink,
                        );
                        ui.space(4.0);
                        ui.styled_text(
                            "Попробуйте позже или откройте тайтл с включённым прокси.",
                            AppleType::caption(),
                            pal.ink_muted,
                        );
                        ui.space(SPACE_SM);
                        if ui.add(Button::new("Повторить поиск").small()).clicked() {
                            retry = true;
                        }
                    });
                });
                if retry {
                    view.retry_sources(bridge);
                }
                return;
            }

            // Row 1: Source + Translation + Quality + Download Season
            ui.horizontal(|ui| {
                ui.spacing = SPACE_SM;
                let has_alib = view
                    .translations
                    .iter()
                    .any(|t| t.kind == VideoSourceKind::Aniliberty);
                let has_kodik = view
                    .translations
                    .iter()
                    .any(|t| t.kind == VideoSourceKind::Kodik);

                if has_alib
                    && ui
                        .add(
                            Button::new("AniLiberty")
                                .small()
                                .selected(view.selected_source == VideoSourceKind::Aniliberty),
                        )
                        .clicked()
                {
                    view.select_source(VideoSourceKind::Aniliberty, bridge);
                }
                if has_kodik
                    && ui
                        .add(
                            Button::new("Kodik")
                                .small()
                                .selected(view.selected_source == VideoSourceKind::Kodik),
                        )
                        .clicked()
                {
                    view.select_source(VideoSourceKind::Kodik, bridge);
                }

                let filtered_trs: Vec<(usize, &aniwatch_types::video::TranslationOption)> = view
                    .translations
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.kind == view.selected_source)
                    .collect();

                if !filtered_trs.is_empty() {
                    let labels: Vec<&str> =
                        filtered_trs.iter().map(|(_, t)| t.title.as_str()).collect();
                    let mut tr_idx = filtered_trs
                        .iter()
                        .position(|(_, t)| Some(&t.id) == view.selected_translation.as_ref())
                        .unwrap_or(0);
                    let prev_tr = tr_idx;
                    ComboBox::new(&mut tr_idx, &labels).width(240.0).show(ui);
                    if tr_idx != prev_tr {
                        let new_id = filtered_trs[tr_idx].1.id.clone();
                        view.select_translation(new_id, bridge);
                    }
                }

                let mut q_idx = match view.selected_quality {
                    VideoQuality::Q1080 => 0,
                    VideoQuality::Q720 => 1,
                    VideoQuality::Q480 => 2,
                };
                ui.add(Segmented::new(&mut q_idx, &QUALITY_LABELS).width(210.0));
                let new_quality = match q_idx {
                    1 => VideoQuality::Q720,
                    2 => VideoQuality::Q480,
                    _ => VideoQuality::Q1080,
                };
                if new_quality != view.selected_quality {
                    view.selected_quality = new_quality;
                    view.prefetch_primary_episode(bridge);
                    if let Ok(mut settings) = bridge.core().get_settings() {
                        settings.preferred_quality = match new_quality {
                            VideoQuality::Q480 => 480,
                            VideoQuality::Q720 => 720,
                            VideoQuality::Q1080 => 1080,
                        };
                        bridge.dispatch(CoreCommand::UpdateSettings(Box::new(settings)));
                    }
                }

                if !view.episodes.is_empty()
                    && ui
                        .add(Button::new("Скачать сезон").icon(Icon::Download).small())
                        .clicked()
                {
                    view.download_season(bridge);
                }
            });

            let count = view.episodes.len();
            if count == 0 {
                ui.space(SPACE_MD);
                ui.styled_text("Серии отсутствуют", AppleType::caption(), pal.ink_muted);
                return;
            }

            // Build ordered + filtered episode indices
            let mut ordered: Vec<usize> = (0..count).collect();
            if view.ep_reverse {
                ordered.reverse();
            }

            let q = view.ep_query.trim().to_lowercase();
            let has_filler_flags = !view.episode_flags.is_empty();
            let filtered: Vec<usize> = ordered
                .into_iter()
                .filter(|&idx| {
                    let ep_num = view.episodes.numbers[idx];
                    if view.hide_fillers
                        && has_filler_flags
                        && view
                            .episode_flags
                            .get(&ep_num)
                            .is_some_and(|f| f.filler || f.recap)
                    {
                        return false;
                    }
                    if q.is_empty() {
                        return true;
                    }
                    let num_s = ep_num.to_string();
                    let title_match = view
                        .episodes
                        .titles
                        .get(idx)
                        .is_some_and(|t| t.to_lowercase().contains(&q));
                    num_s.contains(&q) || title_match
                })
                .collect();

            // Row 2: Episode search + 50-ep range picker + Reverse + List/Grid toggle
            ui.space(SPACE_SM);
            let mut visible_indices: Vec<usize> = Vec::new();
            ui.horizontal(|ui| {
                ui.spacing = SPACE_SM;
                ui.add(
                    TextEdit::new(&mut view.ep_query)
                        .search()
                        .hint("№ серии…")
                        .width(140.0),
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
                            let first_n = view.episodes.numbers[filtered[s]];
                            let last_n = view.episodes.numbers[filtered[e]];
                            format!("{first_n}–{last_n}")
                        })
                        .collect();
                    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                    ComboBox::new(&mut view.ep_block, &label_refs)
                        .width(140.0)
                        .show(ui);

                    let start = view.ep_block * BLOCK_SIZE;
                    let end = (start + BLOCK_SIZE).min(filtered.len());
                    visible_indices.extend_from_slice(&filtered[start..end]);
                } else {
                    visible_indices = filtered;
                }

                let rev_label = if view.ep_reverse {
                    "Сначала новые"
                } else {
                    "Сначала старые"
                };
                if ui
                    .add(
                        Button::new(rev_label)
                            .icon(Icon::ChevronsUpDown)
                            .small()
                            .selected(view.ep_reverse),
                    )
                    .clicked()
                {
                    view.ep_reverse = !view.ep_reverse;
                    view.ep_block = 0;
                }

                if has_filler_flags
                    && ui
                        .add(
                            Button::new("Только канон")
                                .small()
                                .selected(view.hide_fillers),
                        )
                        .clicked()
                {
                    view.hide_fillers = !view.hide_fillers;
                    view.ep_block = 0;
                }

                ui.add(Segmented::new(&mut view.ep_view_mode, &VIEW_MODE_LABELS).width(156.0));

                let count_str = format!("{} из {count}", visible_indices.len());
                ui.styled_text(&count_str, AppleType::caption(), pal.ink_muted);
            });

            ui.space(SPACE_SM);

            if visible_indices.is_empty() {
                ui.card(|ui| {
                    ui.padded(vec2(SPACE_LG, SPACE_MD), |ui| {
                        ui.styled_text(
                            "Серии по запросу не найдены",
                            AppleType::caption_strong(),
                            pal.ink_muted,
                        );
                    });
                });
                return;
            }

            // Bounded-height scrollable Apple utility card (never requires scrolling down the whole page)
            let mut play_req: Option<(u16, bool)> = None;
            let mut toggle_watched_idx: Option<usize> = None;
            ui.card(|ui| {
                ui.padded(vec2(SPACE_SM, SPACE_SM), |ui| {
                    let list_h = 380.0;
                    if view.ep_view_mode == 1 {
                        // Compact 10-column grid
                        let cols = 10usize;
                        let rows = visible_indices.len().div_ceil(cols);
                        ScrollArea::new()
                            .id("detail-ep-grid")
                            .height(list_h)
                            .show_rows(ui, 40.0, rows, |ui, range| {
                                let gap = 8.0;
                                let btn_w = ((ui.available_width() - gap * (cols as f32 - 1.0))
                                    / cols as f32)
                                    .max(64.0);
                                for r in range {
                                    let s = r * cols;
                                    let e = (s + cols).min(visible_indices.len());
                                    ui.horizontal(|ui| {
                                        ui.spacing = gap;
                                        for &idx in &visible_indices[s..e] {
                                            let ep_num = view.episodes.numbers[idx];
                                            let watched = view
                                                .episodes
                                                .watched
                                                .get(idx)
                                                .copied()
                                                .unwrap_or(false);
                                            let pos_sec = view
                                                .episodes
                                                .position_sec
                                                .get(idx)
                                                .copied()
                                                .unwrap_or(0);
                                            let label = if watched {
                                                format!("{ep_num} ✓")
                                            } else {
                                                ep_num.to_string()
                                            };
                                            let mut btn = Button::new(&label).width(btn_w);
                                            if watched {
                                                btn = btn.tinted(pal.green);
                                            } else if pos_sec > 0 {
                                                btn = btn.selected(true);
                                            }
                                            if ui.add(btn).clicked() {
                                                play_req = Some((ep_num, false));
                                            }
                                        }
                                    });
                                    ui.space(6.0);
                                }
                            });
                    } else {
                        // Compact virtualized list
                        ScrollArea::new()
                            .id("detail-ep-list")
                            .height(list_h)
                            .show_rows(ui, 54.0, visible_indices.len(), |ui, range| {
                                let row_w = ui.available_width();
                                for pos in range {
                                    let idx = visible_indices[pos];
                                    let ep_num = view.episodes.numbers[idx];
                                    let ep_title = view
                                        .episodes
                                        .titles
                                        .get(idx)
                                        .map(|s| s.as_str())
                                        .unwrap_or("");
                                    let watched =
                                        view.episodes.watched.get(idx).copied().unwrap_or(false);
                                    let pos_sec =
                                        view.episodes.position_sec.get(idx).copied().unwrap_or(0);
                                    let dur_sec =
                                        view.episodes.duration_sec.get(idx).copied().unwrap_or(0);
                                    let dl = view.downloads.get(&ep_num).cloned();

                                    let row_rect = ui.allocate(vec2(row_w, 50.0));
                                    let resp = ui.interact(
                                        ui.make_id(("detail-ep", ep_num)),
                                        Rect {
                                            min: row_rect.min,
                                            max: vec2(row_rect.max.x - 258.0, row_rect.max.y),
                                        },
                                        Sense::Click,
                                    );
                                    if resp.clicked() {
                                        play_req = Some((ep_num, false));
                                    }

                                    let default_ep = format!("Серия {ep_num}");
                                    let label = if ep_title.is_empty()
                                        || ep_title.eq_ignore_ascii_case(&default_ep)
                                        || ep_title == ep_num.to_string()
                                    {
                                        default_ep
                                    } else {
                                        format!("Серия {ep_num}  ·  {ep_title}")
                                    };
                                    let label_layout =
                                        ui.layout_text(&label, &AppleType::caption_strong());

                                    let op_timecode = match (
                                        view.episodes.opening_start_sec.get(idx).copied().flatten(),
                                        view.episodes.opening_end_sec.get(idx).copied().flatten(),
                                    ) {
                                        (Some(s), Some(e)) if e > s => Some(format!(
                                            "OP {}:{:02}–{}:{:02}",
                                            s / 60,
                                            s % 60,
                                            e / 60,
                                            e % 60
                                        )),
                                        _ => None,
                                    };
                                    let base_status = if let Some(ref d) = dl {
                                        match d.status {
                                            DownloadStatus::Completed => "Офлайн".to_owned(),
                                            DownloadStatus::Downloading => {
                                                format!("Загрузка {}%", d.progress_pct)
                                            }
                                            DownloadStatus::Queued => "В очереди".to_owned(),
                                            DownloadStatus::Failed => "Ошибка".to_owned(),
                                            DownloadStatus::Cancelled => "Отменено".to_owned(),
                                        }
                                    } else if watched {
                                        "Просмотрено".to_owned()
                                    } else if pos_sec > 0 && dur_sec > 0 {
                                        format!("{} / {} мин", pos_sec / 60, dur_sec / 60)
                                    } else {
                                        String::new()
                                    };
                                    let flag_badge =
                                        view.episode_flags.get(&ep_num).and_then(|f| {
                                            if f.filler && f.recap {
                                                Some("ФИЛЛЕР · РЕКАП")
                                            } else if f.filler {
                                                Some("ФИЛЛЕР")
                                            } else if f.recap {
                                                Some("РЕКАП")
                                            } else {
                                                None
                                            }
                                        });
                                    let status_str = {
                                        let mut parts: Vec<String> = Vec::new();
                                        if let Some(badge) = flag_badge {
                                            parts.push(badge.to_owned());
                                        }
                                        if !base_status.is_empty() {
                                            parts.push(base_status);
                                        }
                                        if let Some(tc) = op_timecode {
                                            parts.push(tc);
                                        }
                                        parts.join("  ·  ")
                                    };
                                    let st_layout = if status_str.is_empty() {
                                        None
                                    } else {
                                        Some(ui.layout_text(&status_str, &AppleType::fine_print()))
                                    };

                                    {
                                        let mut p = ui.painter();
                                        let row_bg = if resp.hovered() {
                                            pal.surface_pearl
                                        } else {
                                            pal.canvas_alt.alpha(0.55)
                                        };
                                        p.fill(row_rect, RADIUS_MD, row_bg);
                                        if resp.hovered() {
                                            p.stroke(row_rect, RADIUS_MD, 1.0, pal.accent);
                                        }

                                        let tx = row_rect.min.x + 14.0;
                                        let ty = if st_layout.is_some() {
                                            row_rect.min.y + 8.0
                                        } else {
                                            row_rect.center().y - label_layout.size.y * 0.5
                                        };
                                        p.text(vec2(tx, ty), &label_layout, pal.ink);
                                        if let Some(ref sl) = st_layout {
                                            let st_color = if flag_badge.is_some() {
                                                pal.orange
                                            } else if watched {
                                                pal.green
                                            } else {
                                                pal.ink_muted
                                            };
                                            p.text(
                                                vec2(tx, row_rect.min.y + 28.0),
                                                sl,
                                                st_color,
                                            );
                                        }
                                        if pos_sec > 0 && dur_sec > 0 {
                                            let frac =
                                                (pos_sec as f32 / dur_sec as f32).clamp(0.0, 1.0);
                                            let track = Rect::from_min_size(
                                                vec2(tx, row_rect.max.y - 4.0),
                                                vec2((row_rect.width() - 286.0).max(40.0), 2.5),
                                            );
                                            p.fill(track, Corner::Capsule, pal.divider_soft);
                                            p.fill(
                                                Rect::from_min_size(
                                                    track.min,
                                                    vec2((track.width() * frac).max(3.0), 2.5),
                                                ),
                                                Corner::Capsule,
                                                pal.accent,
                                            );
                                        }
                                    }

                                    let btn_rect = Rect::from_min_size(
                                        vec2(row_rect.max.x - 250.0, row_rect.center().y - 14.0),
                                        vec2(240.0, 28.0),
                                    );
                                    ui.in_rect(("detail-ep-btns", ep_num), btn_rect, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing = 6.0;
                                            let w_btn = if watched {
                                                Button::icon_only(Icon::Check)
                                                    .small()
                                                    .tinted(pal.green)
                                            } else {
                                                Button::icon_only(Icon::Check).small()
                                            };
                                            if ui
                                                .add(w_btn)
                                                .on_hover_text(
                                                    ui,
                                                    if watched {
                                                        "Снять отметку просмотра"
                                                    } else {
                                                        "Отметить просмотренной"
                                                    },
                                                )
                                                .clicked()
                                            {
                                                toggle_watched_idx = Some(idx);
                                            }
                                            if ui
                                                .add(
                                                    Button::new("Смотреть")
                                                        .icon(Icon::Play)
                                                        .small()
                                                        .prominent(),
                                                )
                                                .clicked()
                                            {
                                                play_req = Some((ep_num, false));
                                            }
                                            if ui.add(Button::new("MPV").small()).clicked() {
                                                play_req = Some((ep_num, true));
                                            }
                                            if let Some(d) = dl {
                                                if d.status == DownloadStatus::Completed
                                                    && ui
                                                        .add(
                                                            Button::icon_only(Icon::Trash)
                                                                .small()
                                                                .tinted(pal.red),
                                                        )
                                                        .clicked()
                                                {
                                                    if let Ok(ep) = EpisodeNumber::try_from(ep_num)
                                                    {
                                                        bridge.dispatch(
                                                            CoreCommand::DeleteDownload {
                                                                media_id: d.media_id,
                                                                episode: ep,
                                                            },
                                                        );
                                                    }
                                                }
                                            } else if ui
                                                .add(Button::icon_only(Icon::Download).small())
                                                .clicked()
                                            {
                                                if let (Some(detail), Ok(ep)) =
                                                    (&view.detail, EpisodeNumber::try_from(ep_num))
                                                {
                                                    let tr_id = view
                                                        .selected_translation
                                                        .clone()
                                                        .unwrap_or_default();
                                                    let tr_title = view
                                                        .translations
                                                        .iter()
                                                        .find(|t| t.id == tr_id)
                                                        .map(|t| t.title.clone())
                                                        .unwrap_or_default();
                                                    bridge.dispatch(CoreCommand::DownloadEpisode(
                                                        Box::new(DownloadEpisodeRequest {
                                                            media_id: detail.card.id,
                                                            mal_id: detail.card.mal_id,
                                                            episode: ep,
                                                            source: view.selected_source,
                                                            translation_id: tr_id,
                                                            translation_title: tr_title,
                                                            quality: view.selected_quality,
                                                            media_title: detail.card.title.clone(),
                                                            russian_title: detail
                                                                .russian_title
                                                                .clone(),
                                                            episode_title: view
                                                                .episodes
                                                                .titles
                                                                .get(idx)
                                                                .cloned()
                                                                .unwrap_or_default(),
                                                            thumb_url: detail
                                                                .card
                                                                .thumb_url
                                                                .clone(),
                                                            duration_sec: dur_sec,
                                                            opening_start_sec: view
                                                                .episodes
                                                                .opening_start_sec
                                                                .get(idx)
                                                                .copied()
                                                                .flatten(),
                                                            opening_end_sec: view
                                                                .episodes
                                                                .opening_end_sec
                                                                .get(idx)
                                                                .copied()
                                                                .flatten(),
                                                        }),
                                                    ));
                                                }
                                            }
                                        });
                                    });

                                    ui.space(4.0);
                                }
                            });
                    }
                });
            });

            if let Some(idx) = toggle_watched_idx {
                view.toggle_episode_watched(idx, bridge);
            }
            if let Some((ep_num, external)) = play_req {
                let res = view.play_episode(ep_num, external, bridge);
                if !external {
                    action = res;
                }
            }
        });
    });

    action
}
