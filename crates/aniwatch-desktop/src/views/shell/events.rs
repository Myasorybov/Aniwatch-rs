use std::collections::HashSet;
use std::sync::Arc;

use aniwatch_core::{CoreCommand, CoreEvent};
use aniwatch_types::{DownloadStatus, MediaId, WatchStatus};
use rust_glass::prelude::*;

use crate::theme::apply_skin;

use super::AniwatchApp;

impl AniwatchApp {
    pub(super) fn handle_core_event(&mut self, ev: CoreEvent, ctx: &mut Context) {
        match ev {
            CoreEvent::HomeUpdated(snap) => {
                self.home.apply_home_snapshot(&snap, &self.bridge);
            }
            CoreEvent::HomeFeedPageLoaded(page) => {
                self.home.apply_feed_page(&page);
            }
            CoreEvent::SpotlightLoaded(detail) => {
                self.home.apply_spotlight(
                    detail,
                    &self.bridge,
                    &mut self.cache,
                );
            }
            CoreEvent::SearchLoaded(res) => {
                self.catalog.apply_results(&res);
            }
            CoreEvent::MediaLoaded(detail) => {
                self.detail
                    .apply_detail(Arc::unwrap_or_clone(detail), &self.bridge);
            }
            CoreEvent::CommentsLoaded(page) => {
                self.detail.apply_comments(Arc::unwrap_or_clone(page));
            }
            CoreEvent::CommentsFailed { media_id, message } => {
                self.detail.apply_comments_error(media_id, message);
            }
            CoreEvent::SharedCollectionLoaded(snapshot) => {
                self.shared_collection.apply_snapshot(snapshot);
            }
            CoreEvent::CollectionUpdated(table) => {
                let completed: HashSet<MediaId> = table
                    .media_ids
                    .iter()
                    .zip(table.statuses.iter())
                    .filter_map(|(id, st)| (*st == WatchStatus::Completed).then_some(*id))
                    .collect();
                self.home.apply_collection(Arc::clone(&table));
                self.catalog.set_completed_ids(completed);
                self.detail.apply_collection(&table);
                self.library.apply_collection(table);
            }
            CoreEvent::AiringLoaded(table) => {
                self.calendar.apply_airing(
                    Arc::unwrap_or_clone(table),
                    &self.bridge,
                    &mut self.cache,
                );
            }
            CoreEvent::WatchHistoryLoaded(entries) => {
                self.library.apply_history(entries);
            }
            CoreEvent::DownloadsUpdated(items) => {
                self.active_downloads = items
                    .iter()
                    .filter(|d| {
                        matches!(
                            d.status,
                            DownloadStatus::Downloading | DownloadStatus::Queued
                        )
                    })
                    .count();
                self.detail.apply_downloads(&items);
                self.library.apply_downloads(items);
            }
            CoreEvent::VideoSourcesLoaded {
                media_id,
                translations,
                episodes,
            } => {
                self.detail.apply_video_sources(
                    media_id,
                    translations,
                    Box::new(Arc::unwrap_or_clone(episodes)),
                    &self.bridge,
                );
            }
            CoreEvent::StreamResolved {
                media_id,
                episode,
                stream,
            } => {
                self.detail
                    .apply_stream_resolved(media_id, episode, *stream.clone(), &self.bridge);
                self.player
                    .apply_stream_resolved(media_id, episode, *stream, &self.bridge);
            }
            CoreEvent::ThemesLoaded { .. } | CoreEvent::ImageReady { .. } => {}
            CoreEvent::SettingsUpdated(settings) => {
                let prefer_ru = settings.prefer_russian_titles;
                let skin = settings.theme_skin;
                let upscale = settings.player_upscale;
                self.theme_skin = skin;
                apply_skin(
                    skin,
                    self.settings.glass_tint,
                    self.settings.reduce_transparency,
                    ctx,
                );
                self.home.set_prefer_russian(prefer_ru);
                self.catalog.set_prefer_russian(prefer_ru);
                self.library.set_prefer_russian(prefer_ru);
                self.calendar.set_prefer_russian(prefer_ru);
                self.detail.set_prefer_russian(prefer_ru);
                self.shared_collection.set_prefer_russian(prefer_ru);
                self.player.set_preferred_upscale(upscale);
                if self.censorship_enabled != settings.censorship_enabled {
                    self.censorship_enabled = settings.censorship_enabled;
                    self.home.reset_feed();
                    self.catalog
                        .set_censorship_enabled(settings.censorship_enabled, &self.bridge);
                    self.bridge.dispatch(CoreCommand::LoadHome);
                    self.calendar.set_loading(true);
                    self.bridge.dispatch(CoreCommand::LoadAiringSchedule);
                }
                self.settings.apply_settings(*settings);
            }
            CoreEvent::NetHealthChanged(health) => {
                self.net_health = health;
                self.settings.apply_net_health(health);
            }
            CoreEvent::CacheCleared(stats) => {
                self.bridge.clear_image_cooldowns();
                self.settings.apply_cache_cleared(stats);
                ctx.toast(Some(Icon::Check), "Кэш изображений и метаданных очищен");
            }
            CoreEvent::DatasetSynced {
                titles_count,
                pairs_count,
            } => {
                if let Ok(stats) = self.bridge.core().dataset_stats() {
                    self.settings.apply_dataset_synced(stats);
                }
                ctx.toast(
                    Some(Icon::Check),
                    format!("База названий обновлена: {titles_count} тайтлов, {pairs_count} связей"),
                );
            }
            CoreEvent::ProxyDiagnostics(diag) => {
                self.settings.apply_proxy_diagnostics(*diag);
            }
            CoreEvent::AuthStatusChanged(status) => {
                self.settings.apply_auth_status(*status);
            }
            CoreEvent::AccountSynced(summary) => {
                let msg = format!(
                    "Синхронизировано: {} отправлено, {} загружено",
                    summary.pushed, summary.imported
                );
                self.settings.apply_account_synced(*summary);
                ctx.toast(Some(Icon::Check), msg);
            }
            CoreEvent::Error(err) => {
                let msg = err.to_string();
                self.home.apply_error();
                self.catalog.apply_error(err.clone());
                self.detail.apply_error(err.clone());
                self.calendar.apply_error(err.clone());
                self.shared_collection.apply_error(err);
                self.settings.apply_error(msg.clone());
                ctx.toast(Some(Icon::Warning), msg);
            }
        }
    }
}
