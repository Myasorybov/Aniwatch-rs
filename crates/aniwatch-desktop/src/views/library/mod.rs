use std::sync::Arc;

use aniwatch_types::soa::CollectionTable;
use aniwatch_types::video::WatchHistoryEntry;
use aniwatch_types::{DownloadedEpisode, MediaId, WatchStatus};
use rust_glass::prelude::*;

use crate::image_cache::L1ImageCache;
use crate::player::MpvLaunchRequest;
use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, AppleType, SPACE_LG, SPACE_MD, SPACE_SM};

mod downloads;
mod history;
mod lists;
mod stats;

pub use downloads::make_offline_request;
use downloads::DownloadAction;

const LIBRARY_TABS: [&str; 4] = ["История", "Списки", "Загрузки", "Статистика"];
const TAB_HISTORY: usize = 0;
const TAB_LISTS: usize = 1;
const TAB_DOWNLOADS: usize = 2;

pub enum LibraryAction {
    None,
    OpenCatalog,
    OpenDetail(MediaId),
    PlayOffline(Box<MpvLaunchRequest>),
}

#[derive(Clone, Debug, Default)]
pub(super) struct LibraryStatsSnapshot {
    pub total_titles: usize,
    pub total_eps: u32,
    pub avg_score: String,
    pub status_counts: [usize; 6],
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
        for i in 0..total_titles {
            total_eps += u32::from(table.progress[i]);
            if let Some(score) = table.scores[i] {
                score_sum += u32::from(score.get());
                score_count += 1;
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
            avg_score,
            status_counts,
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
        self.cached_rows
            .extend((0..table.len()).filter(|&i| table.statuses[i] == self.active_status));
        if self.sort_by_title {
            let prefer_russian = self.prefer_russian;
            self.cached_rows.sort_by(|&a, &b| {
                let ta = if prefer_russian {
                    table.russian_titles[a]
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(table.titles[a].as_str())
                } else {
                    table.titles[a].as_str()
                };
                let tb = if prefer_russian {
                    table.russian_titles[b]
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(table.titles[b].as_str())
                } else {
                    table.titles[b].as_str()
                };
                ta.cmp(tb)
            });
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

    pub fn show(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
        pal: ApplePalette,
        upscale: bool,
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
                            if let Some(id) =
                                history::draw_history_tab(self, ui, bridge, cache, pal, upscale)
                            {
                                action = LibraryAction::OpenDetail(id);
                            }
                        }
                        TAB_LISTS => {
                            action = lists::draw_lists_tab(self, ui, bridge, cache, pal, upscale);
                        }
                        TAB_DOWNLOADS => match downloads::draw_downloads_tab(
                            self, ui, bridge, cache, pal, upscale,
                        ) {
                            DownloadAction::None => {}
                            DownloadAction::OpenDetail(id) => {
                                action = LibraryAction::OpenDetail(id)
                            }
                            DownloadAction::PlayOffline(req) => {
                                action = LibraryAction::PlayOffline(req);
                            }
                        },
                        _ => stats::draw_stats_tab(self, ui, pal),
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
