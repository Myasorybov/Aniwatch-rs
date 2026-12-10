use aniwatch_types::WatchStatus;
use aniwatch_types::soa::CollectionTable;
use gpui::{
    Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px,
};

use crate::theme::Theme;

#[derive(Debug, Clone, PartialEq)]
pub struct StatsSummary {
    pub total_entries: usize,
    pub completed: usize,
    pub watching: usize,
    pub planning: usize,
    pub paused: usize,
    pub dropped: usize,
    pub total_episodes_watched: u64,
    pub watch_days: f64,
    pub avg_score: Option<f64>,
    pub unrated_count: usize,
    pub score_buckets: [usize; 10],
}

impl StatsSummary {
    #[must_use]
    pub fn from_table(table: &CollectionTable) -> Self {
        let total_entries = table.len();
        let mut completed = 0usize;
        let mut watching = 0usize;
        let mut planning = 0usize;
        let mut paused = 0usize;
        let mut dropped = 0usize;
        let mut total_episodes_watched = 0u64;
        let mut score_sum = 0u64;
        let mut rated_count = 0usize;
        let mut score_buckets = [0usize; 10];

        for i in 0..total_entries {
            match table.statuses[i] {
                WatchStatus::Completed => completed += 1,
                WatchStatus::Watching | WatchStatus::Repeating => watching += 1,
                WatchStatus::Planning => planning += 1,
                WatchStatus::Paused => paused += 1,
                WatchStatus::Dropped => dropped += 1,
            }
            total_episodes_watched += u64::from(table.progress[i]);
            if let Some(sc) = table.scores[i] {
                let val = sc.get();
                if val > 0 {
                    score_sum += u64::from(val);
                    rated_count += 1;
                    // Score100 (1..=100) mapped to 1..=10 buckets
                    let bucket = usize::from(val).div_ceil(10).clamp(1, 10) - 1;
                    score_buckets[bucket] += 1;
                }
            }
        }

        let avg_score = if rated_count > 0 {
            Some((score_sum as f64 / rated_count as f64) / 10.0)
        } else {
            None
        };
        let unrated_count = total_entries.saturating_sub(rated_count);
        // Estimate 24 mins per episode -> days
        let watch_days = (total_episodes_watched as f64 * 24.0) / (60.0 * 24.0);

        Self {
            total_entries,
            completed,
            watching,
            planning,
            paused,
            dropped,
            total_episodes_watched,
            watch_days,
            avg_score,
            unrated_count,
            score_buckets,
        }
    }
}

/// Animori Statistics screen (`stats.png`) computed zero-copy over `CollectionTable`.
pub struct StatsView {
    theme: Theme,
    summary: StatsSummary,
}

impl StatsView {
    #[must_use]
    pub fn new(table: &CollectionTable, theme: Theme) -> Self {
        Self {
            theme,
            summary: StatsSummary::from_table(table),
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn update_table(&mut self, table: &CollectionTable, cx: &mut Context<Self>) {
        self.summary = StatsSummary::from_table(table);
        cx.notify();
    }
}

impl Render for StatsView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let s = &self.summary;
        let total = s.total_entries.max(1) as f32;

        let status_rows = [
            ("Просмотрено", s.completed, theme.good),
            ("В планах", s.planning, theme.accent),
            ("Отложено", s.paused, theme.warn),
            ("Смотрю", s.watching, theme.sakura),
            ("Брошено", s.dropped, theme.bad),
        ];

        let legend_items = status_rows.into_iter().map(|(label, count, color)| {
            let pct = ((count as f32 / total) * 100.0).round() as u32;
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().w(px(8.0)).h(px(8.0)).rounded(px(999.0)).bg(color))
                        .child(div().text_color(theme.text).child(label)),
                )
                .child(
                    div()
                        .text_color(theme.dim)
                        .child(format!("{count} ({pct}%)")),
                )
        });

        let bar_segments = [
            (s.completed, theme.good),
            (s.planning, theme.accent),
            (s.paused, theme.warn),
            (s.watching, theme.sakura),
            (s.dropped, theme.bad),
        ]
        .into_iter()
        .filter(|(c, _)| *c > 0)
        .map(|(c, color)| {
            let w_px = ((c as f32 / total) * 240.0).max(6.0);
            div().h_full().w(px(w_px)).bg(color)
        });

        let status_card = div()
            .flex_1()
            .p(px(16.0))
            .rounded(px(18.0))
            .bg(theme.panel)
            .border_1()
            .border_color(theme.line)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.text)
                    .child("Распределение по статусам"),
            )
            .child(
                div()
                    .w(px(240.0))
                    .h(px(10.0))
                    .rounded(px(999.0))
                    .bg(theme.panel_2)
                    .overflow_hidden()
                    .flex()
                    .children(bar_segments),
            )
            .child(div().flex().flex_col().gap(px(6.0)).children(legend_items));

        let avg_str = s
            .avg_score
            .map_or_else(|| "—".to_owned(), |v| format!("{v:.1}"));

        let kpis = [
            ("Аниме в списке", s.total_entries.to_string()),
            ("Просмотрено аниме", s.completed.to_string()),
            ("Серий просмотрено", s.total_episodes_watched.to_string()),
            ("Дней за просмотром", format!("{:.1}", s.watch_days)),
            ("Средняя оценка", avg_str),
            ("Без оценки", s.unrated_count.to_string()),
        ];

        let kpi_row_1 = kpis[..3].iter().map(|(label, val)| kpi_card(label, val, theme));
        let kpi_row_2 = kpis[3..].iter().map(|(label, val)| kpi_card(label, val, theme));

        let kpi_grid = div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(div().flex().gap(px(10.0)).children(kpi_row_1))
            .child(div().flex().gap(px(10.0)).children(kpi_row_2));

        let format_card = div()
            .flex_1()
            .p(px(16.0))
            .rounded(px(18.0))
            .bg(theme.panel)
            .border_1()
            .border_color(theme.line)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.text)
                    .child("Распределение по форматам"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.dim)
                    .child(format!("Всего записей: {}", s.total_entries)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.faint)
                    .child("Активные статусы и прогресс серий синхронизируются с локальным SQLite."),
            );

        let max_bucket = s.score_buckets.iter().copied().max().unwrap_or(1).max(1) as f32;
        let score_bars = s.score_buckets.iter().enumerate().map(|(idx, &count)| {
            let bar_h = if count == 0 {
                4.0
            } else {
                ((count as f32 / max_bucket) * 110.0).max(8.0)
            };
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_end()
                .gap(px(4.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.dim)
                        .child(count.to_string()),
                )
                .child(
                    div()
                        .w(px(24.0))
                        .h(px(bar_h))
                        .rounded(px(6.0))
                        .bg(if count > 0 { theme.sakura } else { theme.panel_2 }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.faint)
                        .child(format!("{}", idx + 1)),
                )
        });

        let scores_card = div()
            .w_full()
            .p(px(18.0))
            .rounded(px(18.0))
            .bg(theme.panel)
            .border_1()
            .border_color(theme.line)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(div().text_sm().text_color(theme.text).child("Оценки"))
            .child(
                div()
                    .h(px(160.0))
                    .w_full()
                    .flex()
                    .items_end()
                    .gap(px(8.0))
                    .children(score_bars),
            );

        div()
            .size_full()
            .min_h_0()
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .overflow_hidden()
            .child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(14.0))
                    .child(status_card)
                    .child(kpi_grid)
                    .child(format_card),
            )
            .child(scores_card)
    }
}

fn kpi_card(label: &'static str, value: &str, theme: Theme) -> impl IntoElement {
    div()
        .flex_1()
        .p(px(12.0))
        .rounded(px(14.0))
        .bg(theme.panel)
        .border_1()
        .border_color(theme.line)
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_lg()
                .text_color(theme.text)
                .child(SharedString::from(value.to_owned())),
        )
        .child(div().text_xs().text_color(theme.dim).child(label))
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use aniwatch_types::{CollectionEntry, MediaId, Score100};
    use smol_str::SmolStr;

    use super::*;

    #[test]
    fn stats_summary_aggregates_collection_table() {
        let mut table = CollectionTable::new();
        table.push(
            &CollectionEntry {
                media_id: MediaId::new(NonZeroU32::new(1).unwrap()),
                mal_id: None,
                status: WatchStatus::Completed,
                progress: 12,
                score: Some(Score100::try_from(90u8).unwrap()),
                updated_at_ms: 1,
            },
            Some(12),
            SmolStr::new("Frieren"),
            None,
            None,
        );
        table.push(
            &CollectionEntry {
                media_id: MediaId::new(NonZeroU32::new(2).unwrap()),
                mal_id: None,
                status: WatchStatus::Watching,
                progress: 3,
                score: None,
                updated_at_ms: 2,
            },
            Some(24),
            SmolStr::new("Dungeon Meshi"),
            None,
            None,
        );

        let stats = StatsSummary::from_table(&table);
        assert_eq!(stats.total_entries, 2);
        assert_eq!(stats.completed, 1);
        assert_eq!(stats.watching, 1);
        assert_eq!(stats.total_episodes_watched, 15);
        assert_eq!(stats.unrated_count, 1);
        assert_eq!(stats.score_buckets[8], 1);
        assert!((stats.avg_score.unwrap() - 9.0).abs() < 0.01);
    }
}
