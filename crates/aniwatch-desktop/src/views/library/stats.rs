use rust_glass::prelude::*;

use crate::theme::{ApplePalette, AppleType, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::views::card::format_watch_status_short;

use super::{LibraryView, STATS_STATUS_ORDER};

pub(super) fn draw_stats_tab(view: &LibraryView, ui: &mut Ui, pal: ApplePalette) {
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
    let avg_score = stats.avg_score.as_str();

    ScrollArea::new()
        .id("library-stats-scroll")
        .insets(0.0, 128.0)
        .show(ui, |ui| {
            ui.grid(3, 16.0, |ui, col| match col {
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
        });
}
