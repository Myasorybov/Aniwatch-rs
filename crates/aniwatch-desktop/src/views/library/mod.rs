use std::collections::HashSet;
use std::sync::Arc;

use aniwatch_types::soa::CollectionTable;
use aniwatch_types::video::{LibraryInsights, WatchHistoryEntry};
use aniwatch_types::{DownloadedEpisode, MediaId, WatchStatus};
use rust_glass::prelude::*;
use smol_str::SmolStr;

use crate::image_cache::L1ImageCache;
use crate::player::MpvLaunchRequest;
use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, AppleType, SPACE_LG, SPACE_MD, SPACE_SM};

mod downloads;
mod history;
mod lists;
mod stats;

pub use downloads::make_offline_request;

const LIBRARY_TABS: [&str; 4] = ["История", "Списки", "Загрузки", "Статистика"];
const TAB_HISTORY: usize = 0;
const TAB_LISTS: usize = 1;
const TAB_DOWNLOADS: usize = 2;

pub enum LibraryAction {
    None,
    OpenCatalog,
    OpenDetail(MediaId),
    ResumeEpisode(MediaId, u16),
    PlayOffline(Box<MpvLaunchRequest>),
}

#[derive(Clone, Debug, Default)]
pub(super) struct LibraryStatsSnapshot {
    pub total_titles: usize,
    pub total_eps: u32,
    pub est_minutes: u64,
    pub avg_score: String,
    pub status_counts: [usize; 6],
    pub score_counts: [usize; 10],
}

pub(super) const STATS_STATUS_ORDER: [WatchStatus; 6] = [
    WatchStatus::Watching,
    WatchStatus::Completed,
    WatchStatus::Planning,
    WatchStatus::Repeating,
    WatchStatus::Paused,
    WatchStatus::Dropped,
];

pub struct LibraryView {
    pub(super) prefer_russian: bool,
    pub(super) active_tab: usize,
    pub(super) active_status: WatchStatus,
    pub(super) sort_by_title: bool,
    pub(super) list_query: String,
    pub(super) tags: Vec<(u32, Vec<SmolStr>)>,
    pub(super) active_tag: Option<SmolStr>,
    pub(super) batch_mode: bool,
    pub(super) batch_selected: HashSet<MediaId>,
    pub(super) tag_editor_for: Option<MediaId>,
    pub(super) tag_input: String,
    pub(super) insights: Option<LibraryInsights>,
    pub(super) collection: Option<Arc<CollectionTable>>,
    pub(super) cached_rows: Vec<usize>,
    pub(super) cached_rows_dirty: bool,
    pub(super) cached_stats: Option<LibraryStatsSnapshot>,
    pub(super) history: Box<[WatchHistoryEntry]>,
    pub(super) downloads: Box<[DownloadedEpisode]>,
}

impl LibraryView {
    #[must_use]
    pub fn new(prefer_russian: bool) -> Self {
        Self {
            prefer_russian,
            active_tab: TAB_HISTORY,
            active_status: WatchStatus::Watching,
            sort_by_title: false,
            list_query: String::new(),
            tags: Vec::new(),
            active_tag: None,
            batch_mode: false,
            batch_selected: HashSet::new(),
            tag_editor_for: None,
            tag_input: String::new(),
            insights: None,
            collection: None,
            cached_rows: Vec::new(),
            cached_rows_dirty: false,
            cached_stats: None,
            history: Box::new([]),
            downloads: Box::new([]),
        }
    }

    pub fn set_prefer_russian(&mut self, prefer: bool) {
        if self.prefer_russian != prefer {
            self.prefer_russian = prefer;
            if self.sort_by_title {
                self.cached_rows_dirty = true;
            }
        }
    }

    pub fn apply_collection(&mut self, table: Arc<CollectionTable>) {
        let total_titles = table.len();
        let mut total_eps = 0u32;
        let mut score_sum = 0u32;
        let mut score_count = 0u32;
        let mut status_counts = [0usize; 6];
        let mut score_counts = [0usize; 10];
        for i in 0..total_titles {
            total_eps += u32::from(table.progress[i]);
            if let Some(score) = table.scores[i] {
                score_sum += u32::from(score.get());
                score_count += 1;
                let bucket = ((score.get().saturating_add(5)) / 10).clamp(1, 10) as usize - 1;
                score_counts[bucket] += 1;
            }
            if let Some(pos) = STATS_STATUS_ORDER
                .iter()
                .position(|&s| s == table.statuses[i])
            {
                status_counts[pos] += 1;
            }
        }
        let avg_score = if score_count == 0 {
            "—".to_owned()
        } else {
            format!("{:.2}", (score_sum as f32 / score_count as f32) / 10.0)
        };
        self.cached_stats = Some(LibraryStatsSnapshot {
            total_titles,
            total_eps,
            est_minutes: u64::from(total_eps) * 24,
            avg_score,
            status_counts,
            score_counts,
        });
        self.collection = Some(table);
        self.cached_rows_dirty = true;
    }

    pub(super) fn ensure_sorted_rows(&mut self) {
        if !self.cached_rows_dirty {
            return;
        }
        self.cached_rows_dirty = false;
        self.cached_rows.clear();
        let Some(ref table) = self.collection else {
            return;
        };
        table.filter_by_status_into(Some(self.active_status), &mut self.cached_rows);
        let q = self.list_query.trim().to_lowercase();
        if !q.is_empty() {
            self.cached_rows.retain(|&idx| {
                table.get(idx).is_some_and(|row| {
                    row.title.to_lowercase().contains(&q)
                        || row
                            .russian_title
                            .is_some_and(|ru| ru.to_lowercase().contains(&q))
                })
            });
        }
        if let Some(ref tag) = self.active_tag {
            self.cached_rows.retain(|&idx| {
                let raw_id = table.media_ids[idx].get();
                self.tags
                    .iter()
                    .find(|(id, _)| *id == raw_id)
                    .is_some_and(|(_, list)| list.iter().any(|t| t == tag))
            });
        }
        if self.sort_by_title {
            let prefer_russian = self.prefer_russian;
            let title = |idx| table.get(idx).map(|row| row.display_title(prefer_russian));
            self.cached_rows.sort_by(|&a, &b| title(a).cmp(&title(b)));
        } else {
            self.cached_rows
                .sort_by(|&a, &b| table.updated_at_ms[b].cmp(&table.updated_at_ms[a]));
        }
    }

    pub(super) fn show_downloads(&mut self) {
        self.active_tab = TAB_DOWNLOADS;
    }

    pub fn apply_history(&mut self, entries: Box<[WatchHistoryEntry]>) {
        self.history = entries;
    }

    pub fn apply_downloads(&mut self, items: Box<[DownloadedEpisode]>) {
        self.downloads = items;
    }

    pub fn reload_tags(&mut self, bridge: &CoreBridge) {
        if let Ok(tags) = bridge.core().get_collection_tags() {
            self.tags = tags;
            self.cached_rows_dirty = true;
        }
    }

    pub fn apply_insights(&mut self, insights: LibraryInsights) {
        self.insights = Some(insights);
    }

    pub(super) fn all_unique_tags(&self) -> Vec<SmolStr> {
        let mut out: Vec<SmolStr> = self
            .tags
            .iter()
            .flat_map(|(_, list)| list.iter().cloned())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    pub(super) fn tags_for(&self, media_id: MediaId) -> &[SmolStr] {
        let raw = media_id.get();
        self.tags
            .iter()
            .find(|(id, _)| *id == raw)
            .map_or(&[], |(_, list)| list.as_slice())
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
        pal: ApplePalette,
    ) -> LibraryAction {
        let mut action = LibraryAction::None;

        ui.padded(vec2(SPACE_LG, SPACE_LG), |ui| {
            ui.with_max_width(1140.0, |ui| {
                ui.horizontal(|ui| {
                    ui.styled_text("Библиотека", AppleType::display_md(), pal.ink);
                    ui.space(SPACE_LG);
                    ui.add(
                        pal.segmented(&mut self.active_tab, &LIBRARY_TABS)
                            .width(440.0),
                    );
                });
                ui.space(SPACE_MD);

                ui.scope_id(Id::new(("lib-tab", self.active_tab)), |ui| {
                    match self.active_tab {
                        TAB_HISTORY => {
                            action = history::draw_history_tab(self, ui, bridge, cache, pal);
                        }
                        TAB_LISTS => {
                            action = lists::draw_lists_tab(self, ui, bridge, cache, pal);
                        }
                        TAB_DOWNLOADS => {
                            action = downloads::draw_downloads_tab(
                                self, ui, bridge, cache, pal,
                            );
                        }
                        _ => stats::draw_stats_tab(self, ui, bridge, pal),
                    }
                });
                ui.space(SPACE_SM);
            });
        });

        action
    }
}

#[cfg(test)]
mod tests {
    use super::{LIBRARY_TABS, LibraryView, TAB_DOWNLOADS, TAB_HISTORY};

    #[test]
    fn library_opens_with_history_first() {
        let mut view = LibraryView::new(true);
        assert_eq!(LIBRARY_TABS[0], "История");
        assert_eq!(view.active_tab, TAB_HISTORY);

        view.show_downloads();
        assert_eq!(view.active_tab, TAB_DOWNLOADS);
        assert_eq!(LIBRARY_TABS[view.active_tab], "Загрузки");
    }
}
