use aniwatch_core::CoreCommand;
use rust_glass::prelude::*;

use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, AppleType, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::views::card::format_watch_status_short;
use crate::views::genres::genre_label_ru;

use super::{LibraryView, STATS_STATUS_ORDER};

fn format_watch_time(minutes: u64) -> String {
    let days = minutes / (24 * 60);
    let hours = (minutes / 60) % 24;
    let mins = minutes % 60;
    if days > 0 {
        format!("{days} д {hours} ч")
    } else if hours > 0 {
        format!("{hours} ч {mins} мин")
    } else {
        format!("{mins} мин")
    }
}

pub(super) fn draw_stats_tab(
    view: &LibraryView,
    ui: &mut Ui,
    bridge: &CoreBridge,
    pal: ApplePalette,
) {
    let Some(ref stats) = view.cached_stats else {
        ui.card(|ui| {
            ui.padded(vec2(24.0, 24.0), |ui| {
                ui.styled_text("Статистика пока пуста", AppleType::body_strong(), pal.ink);
            });
        });
        return;
    };

    let total_titles = stats.total_titles;
    let total_eps = stats.total_eps;
    let watch_time = format_watch_time(stats.est_minutes);
    let avg_score = stats.avg_score.as_str();
    let max_score_bucket = stats.score_counts.iter().copied().max().unwrap_or(0).max(1);

    ScrollArea::new()
        .id("library-stats-scroll")
        .insets(0.0, 128.0)
        .show(ui, |ui| {
            ui.grid(4, 16.0, |ui, col| match col {
                0 => {
                    ui.card(|ui| {
                        ui.padded(vec2(SPACE_LG, SPACE_MD), |ui| {
                            ui.styled_text("Тайтлов в списке", AppleType::caption(), pal.ink_muted);
                            ui.space(4.0);
                            ui.styled_text(
                                &total_titles.to_string(),
                                AppleType::display_lg(),
                                pal.ink,
                            );
                        });
                    });
                }
                1 => {
                    ui.card(|ui| {
                        ui.padded(vec2(SPACE_LG, SPACE_MD), |ui| {
                            ui.styled_text(
                                "Просмотрено серий",
                                AppleType::caption(),
                                pal.ink_muted,
                            );
                            ui.space(4.0);
                            ui.styled_text(
                                &total_eps.to_string(),
                                AppleType::display_lg(),
                                pal.ink,
                            );
                        });
                    });
                }
                2 => {
                    ui.card(|ui| {
                        ui.padded(vec2(SPACE_LG, SPACE_MD), |ui| {
                            ui.styled_text("Время (~24 мин/эп.)", AppleType::caption(), pal.ink_muted);
                            ui.space(4.0);
                            ui.styled_text(&watch_time, AppleType::display_lg(), pal.ink);
                        });
                    });
                }
                _ => {
                    ui.card(|ui| {
                        ui.padded(vec2(SPACE_LG, SPACE_MD), |ui| {
                            ui.styled_text("Средняя оценка", AppleType::caption(), pal.ink_muted);
                            ui.space(4.0);
                            ui.styled_text(avg_score, AppleType::display_lg(), pal.accent);
                        });
                    });
                }
            });

            ui.space(SPACE_MD);

            ui.card(|ui| {
                ui.padded(vec2(SPACE_LG, SPACE_MD), |ui| {
                    ui.styled_text("Распределение по статусам", AppleType::body_strong(), pal.ink);
                    ui.space(SPACE_SM);

                    for (st, &count) in STATS_STATUS_ORDER.iter().zip(stats.status_counts.iter()) {
                        let frac = if total_titles > 0 {
                            count as f32 / total_titles as f32
                        } else {
                            0.0
                        };
                        ui.horizontal(|ui| {
                            ui.vertical(140.0, |ui| {
                                ui.styled_text(
                                    format_watch_status_short(*st),
                                    AppleType::caption(),
                                    pal.ink,
                                );
                            });
                            ui.add(ProgressBar::new(frac).height(8.0));
                            ui.space(SPACE_XS);
                            ui.styled_text(&count.to_string(), AppleType::caption_strong(), pal.ink_muted);
                        });
                        ui.space(6.0);
                    }
                });
            });

            ui.space(SPACE_MD);

            ui.card(|ui| {
                ui.padded(vec2(SPACE_LG, SPACE_MD), |ui| {
                    ui.styled_text("Распределение оценок (1–10)", AppleType::body_strong(), pal.ink);
                    ui.space(SPACE_SM);

                    for score in (1..=10usize).rev() {
                        let count = stats.score_counts[score - 1];
                        let frac = count as f32 / max_score_bucket as f32;
                        let label = format!("★ {score}");
                        ui.horizontal(|ui| {
                            ui.vertical(56.0, |ui| {
                                ui.styled_text(&label, AppleType::caption_strong(), pal.ink);
                            });
                            ui.add(ProgressBar::new(frac).height(8.0));
                            ui.space(SPACE_XS);
                            ui.styled_text(
                                &count.to_string(),
                                AppleType::caption_strong(),
                                pal.ink_muted,
                            );
                        });
                        ui.space(4.0);
                    }
                });
            });

            ui.space(SPACE_MD);

            ui.horizontal(|ui| {
                ui.styled_text("Wrapped — аналитика вкусов", AppleType::body_strong(), pal.ink);
                ui.space(SPACE_SM);
                if ui.add(Button::new("Обновить").small()).clicked() {
                    bridge.dispatch(CoreCommand::LoadLibraryInsights);
                }
            });
            ui.space(SPACE_XS);

            if let Some(ref ins) = view.insights {
                let draw_kv_card = |ui: &mut Ui, title: &str, items: &[(String, u32)]| {
                    let max_v = items.iter().map(|(_, v)| *v).max().unwrap_or(1).max(1);
                    ui.card(|ui| {
                        ui.padded(vec2(SPACE_LG, SPACE_MD), |ui| {
                            ui.styled_text(title, AppleType::body_strong(), pal.ink);
                            ui.space(SPACE_SM);
                            if items.is_empty() {
                                ui.styled_text(
                                    "Недостаточно кэшированных данных",
                                    AppleType::caption(),
                                    pal.ink_muted,
                                );
                                return;
                            }
                            for (label, count) in items {
                                let frac = *count as f32 / max_v as f32;
                                ui.horizontal(|ui| {
                                    ui.vertical(140.0, |ui| {
                                        ui.styled_text(label, AppleType::caption(), pal.ink);
                                    });
                                    ui.add(ProgressBar::new(frac).height(7.0));
                                    ui.space(SPACE_XS);
                                    ui.styled_text(
                                        &count.to_string(),
                                        AppleType::caption_strong(),
                                        pal.ink_muted,
                                    );
                                });
                                ui.space(4.0);
                            }
                        });
                    });
                };

                let genres: Vec<(String, u32)> = ins
                    .top_genres
                    .iter()
                    .map(|(g, c)| (genre_label_ru(g).to_string(), *c))
                    .collect();
                let studios: Vec<(String, u32)> = ins
                    .top_studios
                    .iter()
                    .map(|(s, c)| (s.to_string(), *c))
                    .collect();
                let years: Vec<(String, u32)> = ins
                    .by_year
                    .iter()
                    .map(|(y, c)| (y.to_string(), *c))
                    .collect();
                let seasons: Vec<(String, u32)> = ins
                    .by_month
                    .iter()
                    .map(|(m, c)| (m.to_string(), *c))
                    .collect();

                ui.grid(2, 16.0, |ui, col| match col {
                    0 => draw_kv_card(ui, "Топ жанров", &genres),
                    _ => draw_kv_card(ui, "Топ студий", &studios),
                });
                ui.space(SPACE_MD);
                ui.grid(2, 16.0, |ui, col| match col {
                    0 => draw_kv_card(ui, "По годам выпуска", &years),
                    _ => draw_kv_card(ui, "Активность по сезонам", &seasons),
                });
            }

            ui.space(SPACE_MD);
        });
}

#[cfg(test)]
mod tests {
    use super::format_watch_time;

    #[test]
    fn formats_estimated_watch_time() {
        assert_eq!(format_watch_time(0), "0 мин");
        assert_eq!(format_watch_time(48), "48 мин");
        assert_eq!(format_watch_time(144), "2 ч 24 мин");
        assert_eq!(format_watch_time(1500), "1 д 1 ч");
    }
}
