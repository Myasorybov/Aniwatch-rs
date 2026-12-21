use std::collections::{HashMap, HashSet};
use aniwatch_core::{resolve_continue_episode, ContinueEpisodeTarget, CoreCommand};
use aniwatch_types::soa::{CollectionTable, EpisodeTable};
use aniwatch_types::video::{
    ResolvedStream, TranslationOption, VideoQuality, VideoSourceKind,
};
use aniwatch_types::{
    AnimeThemesList, DownloadEpisodeRequest, DownloadedEpisode, EpisodeFlags, EpisodeNumber,
    LoadPriority, MediaDetail, MediaId, SafeImageUrl, Score100, ShikimoriComment,
    ShikimoriCommentsPage, WatchStatus,
};
use rust_glass::prelude::*;
use smol_str::SmolStr;

use crate::image_cache::L1ImageCache;
use crate::player::{MediaSource, MpvLaunchRequest};
use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, SPACE_LG, SPACE_MD};
use crate::views::player::PlayerSessionMeta;

mod comments;
mod episodes;
mod hero;
pub(crate) mod info;

pub use hero::warm_detail_header_textures;

pub enum DetailAction {
    None,
    OpenDetail(MediaId),
    OpenGenre(SmolStr),
    OpenStudio(SmolStr),
    OpenInPlayer(Box<PlayerSessionMeta>),
    OpenTheme {
        media_id: MediaId,
        title: SmolStr,
        url: SafeImageUrl,
    },
}

pub struct DetailView {
    pub(super) prefer_russian: bool,
    pub(super) description_expanded: bool,
    pub(super) loading_id: Option<MediaId>,
    pub(super) detail_loading: bool,
    pub(super) detail_error: Option<SmolStr>,
    pub(super) detail: Option<MediaDetail>,
    pub(super) cleaned_description: String,

    pub(super) edit_status: WatchStatus,
    pub(super) edit_progress: u16,
    pub(super) edit_score: Option<Score100>,
    pub(super) in_collection: bool,

    pub(super) sources_loading: bool,
    pub(super) sources_dispatched_for: Option<MediaId>,
    pub(super) translations: Vec<TranslationOption>,
    pub(super) episodes: EpisodeTable,
    pub(super) selected_source: VideoSourceKind,
    pub(super) selected_translation: Option<SmolStr>,
    pub(super) user_picked_translation: bool,
    pub(super) selected_quality: VideoQuality,
    pub(super) ep_query: String,
    pub(super) ep_block: usize,
    pub(super) ep_reverse: bool,
    pub(super) ep_view_mode: usize,
    pub(super) downloads: HashMap<u16, DownloadedEpisode>,
    pub(super) pending_external_play: Option<(MediaId, u16)>,

    pub(super) comments_dispatched_for: Option<MediaId>,
    pub(super) comments_loading: bool,
    pub(super) comments_error: Option<SmolStr>,
    pub(super) comments_desc: bool,
    pub(super) comments_page: u16,
    pub(super) comments_has_more: bool,
    pub(super) comments: Vec<ShikimoriComment>,
    pub(super) comments_expanded: HashSet<u64>,
    pub(super) comments_spoilers_revealed: HashSet<u64>,

    pub(super) themes_dispatched_for: Option<MediaId>,
    pub(super) themes: Option<AnimeThemesList>,
    pub(super) flags_dispatched_for: Option<MediaId>,
    pub(super) episode_flags: HashMap<u16, EpisodeFlags>,
    pub(super) hide_fillers: bool,
}

impl DetailView {
    #[must_use]
    pub fn new(prefer_russian: bool) -> Self {
        Self {
            prefer_russian,
            description_expanded: false,
            loading_id: None,
            detail_loading: false,
            detail_error: None,
            detail: None,
            cleaned_description: String::new(),
            edit_status: WatchStatus::Planning,
            edit_progress: 0,
            edit_score: None,
            in_collection: false,
            sources_loading: false,
            sources_dispatched_for: None,
            translations: Vec::new(),
            episodes: EpisodeTable::default(),
            selected_source: VideoSourceKind::Aniliberty,
            selected_translation: None,
            user_picked_translation: false,
            selected_quality: VideoQuality::Q1080,
            ep_query: String::new(),
            ep_block: 0,
            ep_reverse: false,
            ep_view_mode: 0,
            downloads: HashMap::new(),
            pending_external_play: None,
            comments_dispatched_for: None,
            comments_loading: false,
            comments_error: None,
            comments_desc: true,
            comments_page: 0,
            comments_has_more: false,
            comments: Vec::new(),
            comments_expanded: HashSet::new(),
            comments_spoilers_revealed: HashSet::new(),
            themes_dispatched_for: None,
            themes: None,
            flags_dispatched_for: None,
            episode_flags: HashMap::new(),
            hide_fillers: false,
        }
    }

    #[must_use]
    pub fn detail_and_episodes(&self) -> Option<(&MediaDetail, &EpisodeTable)> {
        self.detail.as_ref().map(|d| (d, &self.episodes))
    }

    pub fn is_detail_ready_for(&self, id: MediaId) -> bool {
        self.loading_id == Some(id) && self.detail.is_some()
    }

    pub fn is_sources_ready_for(&self, id: MediaId) -> bool {
        self.loading_id == Some(id) && !self.sources_loading
    }

    pub fn select_preferred_translation_if_available(
        &mut self,
        media_id: MediaId,
        source: VideoSourceKind,
        translation_id: &str,
        bridge: &CoreBridge,
    ) -> bool {
        if self.loading_id != Some(media_id) || self.sources_loading {
            return false;
        }
        if self.selected_source == source
            && self.selected_translation.as_deref() == Some(translation_id)
        {
            return false;
        }
        let Some(tr) = self
            .translations
            .iter()
            .find(|t| t.kind == source && t.id.as_str() == translation_id)
            .cloned()
        else {
            return false;
        };
        self.selected_source = source;
        self.selected_translation = Some(tr.id.clone());
        self.user_picked_translation = true;
        self.sources_loading = true;
        bridge.dispatch(CoreCommand::SelectTranslation {
            media_id,
            source,
            translation_id: tr.id,
        });
        true
    }

    pub fn build_autoplay_session(
        &mut self,
        media_id: MediaId,
        target_ep: Option<u16>,
        bridge: &CoreBridge,
    ) -> Option<PlayerSessionMeta> {
        if self.loading_id != Some(media_id) || self.detail.is_none() || self.episodes.is_empty() {
            return None;
        }
        let ep_num = target_ep
            .filter(|n| self.episodes.numbers.contains(n))
            .or_else(|| self.primary_watch_target().map(|t| t.episode))?;
        match self.play_episode(ep_num, false, bridge) {
            DetailAction::OpenInPlayer(meta) => Some(*meta),
            _ => None,
        }
    }

    pub fn set_prefer_russian(&mut self, prefer: bool) {
        self.prefer_russian = prefer;
    }

    pub fn open(
        &mut self,
        id: MediaId,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
    ) {
        self.loading_id = Some(id);
        self.detail_loading = true;
        self.detail_error = None;
        self.detail = None;
        self.translations.clear();
        self.episodes = EpisodeTable::default();
        self.sources_loading = true;
        self.sources_dispatched_for = None;
        self.selected_source = VideoSourceKind::Aniliberty;
        self.selected_translation = None;
        self.user_picked_translation = false;
        let preferred_quality = bridge
            .core()
            .get_settings()
            .unwrap_or_default()
            .preferred_quality;
        self.selected_quality = match preferred_quality {
            480 => VideoQuality::Q480,
            720 => VideoQuality::Q720,
            _ => VideoQuality::Q1080,
        };
        self.description_expanded = false;
        self.ep_query.clear();
        self.ep_block = 0;
        self.comments_dispatched_for = None;
        self.comments_loading = false;
        self.comments_error = None;
        self.comments_desc = true;
        self.comments_page = 0;
        self.comments_has_more = false;
        self.comments.clear();
        self.comments_expanded.clear();
        self.comments_spoilers_revealed.clear();
        self.themes_dispatched_for = None;
        self.themes = None;
        self.flags_dispatched_for = None;
        self.episode_flags.clear();
        self.hide_fillers = bridge
            .core()
            .get_player_advanced_prefs()
            .is_ok_and(|p| p.hide_fillers_default);

        if let Ok(list) = bridge.core().list_collection() {
            if let Some(entry) = list.into_iter().find(|e| e.media_id == id) {
                self.in_collection = true;
                self.edit_status = entry.status;
                self.edit_progress = entry.progress;
                self.edit_score = entry.score;
            } else {
                self.in_collection = false;
                self.edit_status = WatchStatus::Planning;
                self.edit_progress = 0;
                self.edit_score = None;
            }
        }

        if let Ok(Some(cached)) = bridge.core().get_cached_detail(id) {
            warm_detail_header_textures(&cached, LoadPriority::Visible, cache, bridge);
            self.apply_detail(cached, bridge);
        } else if let Ok(Some(card)) = bridge.core().get_cached_card(id) {
            // Start video source & episode flag resolution in parallel with LoadDetail.
            self.sources_dispatched_for = Some(id);
            self.sources_loading = true;
            bridge.dispatch(CoreCommand::LoadVideoSources {
                media_id: id,
                mal_id: card.mal_id,
                title: card.title,
            });
            if card.mal_id.is_some() {
                self.flags_dispatched_for = Some(id);
                bridge.dispatch(CoreCommand::LoadEpisodeFlags {
                    media_id: id,
                    mal_id: card.mal_id,
                });
            }
        }
        self.detail_loading = self.detail.is_none();

        bridge.dispatch(CoreCommand::LoadDetail(id));
        bridge.dispatch(CoreCommand::LoadDownloads);
    }

    pub fn apply_detail(&mut self, detail: MediaDetail, bridge: &CoreBridge) {
        if self.loading_id != Some(detail.card.id) {
            return;
        }
        self.detail_loading = false;
        self.detail_error = None;
        let media_id = detail.card.id;
        self.cleaned_description = strip_html_text(&detail.description);

        if self.sources_dispatched_for != Some(media_id) {
            self.sources_dispatched_for = Some(media_id);
            self.sources_loading = true;
            bridge.dispatch(CoreCommand::LoadVideoSources {
                media_id,
                mal_id: detail.card.mal_id,
                title: detail.card.title.clone(),
            });
        }

        // Core `publish_detail` already triggers `load_themes` (coalesced by `themes_flight`).
        // Comments load lazily after video sources arrive (or when scrolled into view).
        if self.flags_dispatched_for != Some(media_id) {
            self.flags_dispatched_for = Some(media_id);
            bridge.dispatch(CoreCommand::LoadEpisodeFlags {
                media_id,
                mal_id: detail.card.mal_id,
            });
        }

        self.detail = Some(detail);
    }

    pub(super) fn ensure_comments_loaded(&mut self, bridge: &CoreBridge) {
        let Some(ref detail) = self.detail else {
            return;
        };
        let media_id = detail.card.id;
        if self.comments_dispatched_for == Some(media_id) {
            return;
        }
        self.comments_dispatched_for = Some(media_id);
        self.comments_loading = true;
        self.comments_error = None;
        bridge.dispatch(CoreCommand::LoadComments {
            media_id,
            mal_id: detail.card.mal_id,
            page: 1,
            desc: self.comments_desc,
        });
    }

    pub fn apply_episode_flags(&mut self, media_id: MediaId, flags: &[EpisodeFlags]) {
        if self.loading_id != Some(media_id) {
            return;
        }
        self.episode_flags.clear();
        for f in flags {
            self.episode_flags.insert(f.episode, *f);
        }
    }

    pub fn apply_themes(&mut self, media_id: MediaId, themes: AnimeThemesList) {
        if self.loading_id != Some(media_id) {
            return;
        }
        self.themes = Some(themes);
    }

    pub fn apply_comments(&mut self, page: ShikimoriCommentsPage) {
        if self.loading_id != Some(page.media_id) || page.desc != self.comments_desc {
            return;
        }
        self.comments_loading = false;
        self.comments_error = None;
        self.comments_page = page.page;
        self.comments_has_more = page.has_more;
        if page.page <= 1 {
            self.comments = page.comments.into_vec();
        } else {
            for comment in page.comments {
                if !self.comments.iter().any(|c| c.id == comment.id) {
                    self.comments.push(comment);
                }
            }
        }
    }

    pub fn apply_comments_error(&mut self, media_id: MediaId, message: SmolStr) {
        if self.loading_id != Some(media_id) {
            return;
        }
        self.comments_loading = false;
        self.comments_error = Some(message);
    }

    pub fn apply_error(&mut self, message: SmolStr) {
        if self.detail.is_none() && self.detail_loading {
            self.detail_loading = false;
            self.detail_error = Some(message);
        }
        if self.sources_loading {
            self.sources_loading = false;
        }
    }

    pub(super) fn retry_detail(&mut self, bridge: &CoreBridge) {
        let Some(id) = self.loading_id else {
            return;
        };
        self.detail_loading = true;
        self.detail_error = None;
        bridge.reset_network_and_reload(vec![CoreCommand::LoadDetail(id)]);
    }

    pub(super) fn retry_sources(&mut self, bridge: &CoreBridge) {
        let Some(ref detail) = self.detail else {
            return;
        };
        self.sources_loading = true;
        bridge.reset_network_and_reload(vec![CoreCommand::LoadVideoSources {
            media_id: detail.card.id,
            mal_id: detail.card.mal_id,
            title: detail.card.title.clone(),
        }]);
    }

    #[must_use]
    pub fn needs_recovery(&self) -> bool {
        if self.loading_id.is_none() {
            return false;
        }
        if self.detail.is_none() {
            return !self.detail_loading;
        }
        (self.translations.is_empty() && !self.sources_loading)
            || (self.comments_error.is_some() && !self.comments_loading)
    }

    pub fn prepare_recovery(&mut self, cmds: &mut Vec<CoreCommand>) {
        let Some(id) = self.loading_id else {
            return;
        };
        if self.detail.is_none() {
            if !self.detail_loading {
                self.detail_loading = true;
                self.detail_error = None;
                cmds.push(CoreCommand::LoadDetail(id));
            }
            return;
        }
        let Some(ref detail) = self.detail else {
            return;
        };
        if self.translations.is_empty() && !self.sources_loading {
            self.sources_loading = true;
            cmds.push(CoreCommand::LoadVideoSources {
                media_id: id,
                mal_id: detail.card.mal_id,
                title: detail.card.title.clone(),
            });
        }
        if (self.comments_error.is_some() || self.comments.is_empty()) && !self.comments_loading {
            self.comments_loading = true;
            self.comments_error = None;
            cmds.push(CoreCommand::LoadComments {
                media_id: id,
                mal_id: detail.card.mal_id,
                page: 1,
                desc: self.comments_desc,
            });
        }
    }

    pub(super) fn request_comments_page(&mut self, page: u16, bridge: &CoreBridge) {
        let Some(ref detail) = self.detail else {
            return;
        };
        self.comments_loading = true;
        self.comments_error = None;
        bridge.dispatch(CoreCommand::LoadComments {
            media_id: detail.card.id,
            mal_id: detail.card.mal_id,
            page: page.max(1),
            desc: self.comments_desc,
        });
    }

    pub fn apply_downloads(&mut self, items: &[DownloadedEpisode]) {
        let Some(cur_id) = self.loading_id else {
            return;
        };
        self.downloads.clear();
        for d in items {
            if d.media_id == cur_id {
                self.downloads.insert(d.episode.get(), d.clone());
            }
        }
    }

    pub fn apply_collection(&mut self, table: &CollectionTable) {
        let Some(media_id) = self.loading_id else {
            return;
        };
        if let Some(idx) = table.media_ids.iter().position(|&id| id == media_id) {
            self.in_collection = true;
            self.edit_status = table.statuses[idx];
            self.edit_progress = table.progress[idx];
            self.edit_score = table.scores[idx];
        } else {
            self.in_collection = false;
            self.edit_status = WatchStatus::Planning;
            self.edit_progress = 0;
            self.edit_score = None;
        }
    }

    #[must_use]
    pub(super) fn primary_watch_target(&self) -> Option<ContinueEpisodeTarget> {
        let progress = if self.in_collection {
            self.edit_progress
        } else {
            0
        };
        resolve_continue_episode(&self.episodes, progress)
    }

    pub fn apply_video_sources(
        &mut self,
        media_id: MediaId,
        translations: Box<[TranslationOption]>,
        episodes: Box<EpisodeTable>,
        bridge: &CoreBridge,
    ) {
        if self.loading_id != Some(media_id) {
            return;
        }
        self.sources_loading = false;
        self.translations = translations.into_vec();
        self.episodes = *episodes;
        self.ep_block = 0;

        let has_current = self.selected_translation.as_ref().is_some_and(|id| {
            self.translations
                .iter()
                .any(|t| t.kind == self.selected_source && &t.id == id)
        });
        if !(self.user_picked_translation && has_current) {
            let prefer_kodik = bridge
                .core()
                .get_player_advanced_prefs()
                .is_ok_and(|p| p.source_priority == 1);
            let default_pick = || {
                let want = if prefer_kodik {
                    VideoSourceKind::Kodik
                } else {
                    VideoSourceKind::Aniliberty
                };
                self.translations
                    .iter()
                    .find(|t| t.kind == want)
                    .or_else(|| self.translations.first())
            };
            if let Ok(Some(pref)) = bridge.core().get_media_translation_pref(media_id) {
                if self
                    .translations
                    .iter()
                    .any(|t| t.kind == pref.source && t.id == pref.translation_id)
                {
                    self.selected_source = pref.source;
                    self.selected_translation = Some(pref.translation_id);
                } else if let Some(first) = default_pick() {
                    self.selected_source = first.kind;
                    self.selected_translation = Some(first.id.clone());
                } else {
                    self.selected_translation = None;
                }
            } else if let Some(first) = default_pick() {
                self.selected_source = first.kind;
                self.selected_translation = Some(first.id.clone());
            } else {
                self.selected_translation = None;
            }
        }

        self.prefetch_primary_episode(bridge);
        self.ensure_comments_loaded(bridge);
    }

    /// Speculatively pre-resolves the stream URL (e.g. Kodik HTML + `/ftor`) and warms a
    /// standby `HlsProxySession` for the most likely episode to be played next so clicking
    /// Play skips stream resolution and initial playlist/segment latency.
    pub(super) fn prefetch_primary_episode(&self, bridge: &CoreBridge) {
        let Some(media_id) = self.loading_id else {
            return;
        };
        let Some(ref tr_id) = self.selected_translation else {
            return;
        };
        if tr_id.is_empty() || self.episodes.is_empty() {
            return;
        }

        let target_ep = self.primary_watch_target().map(|t| t.episode);

        if let Some(ep_num) = target_ep {
            let resume_sec = self
                .episodes
                .find_by_number(ep_num)
                .and_then(|idx| {
                    if self.episodes.watched.get(idx).copied().unwrap_or(false) {
                        Some(0)
                    } else {
                        self.episodes.position_sec.get(idx).copied()
                    }
                })
                .unwrap_or(0);
            if let Ok(episode) = EpisodeNumber::try_from(ep_num) {
                bridge.dispatch(CoreCommand::PrefetchStream {
                    media_id,
                    source: self.selected_source,
                    translation_id: tr_id.clone(),
                    episode,
                    quality: self.selected_quality,
                    resume_sec,
                });
            }
        }
    }

    pub fn refresh_episodes(&self, bridge: &CoreBridge) {
        if let (Some(detail), Some(tr_id)) = (&self.detail, &self.selected_translation) {
            bridge.dispatch(CoreCommand::SelectTranslation {
                media_id: detail.card.id,
                source: self.selected_source,
                translation_id: tr_id.clone(),
            });
        }
    }

    pub fn apply_stream_resolved(
        &mut self,
        media_id: MediaId,
        episode: EpisodeNumber,
        stream: ResolvedStream,
        bridge: &CoreBridge,
    ) {
        if self.pending_external_play == Some((media_id, episode.get())) {
            self.pending_external_play = None;
            let settings = bridge.core().get_settings().unwrap_or_default();
            let title = self
                .detail
                .as_ref()
                .map(|d| d.card.title.clone())
                .unwrap_or_default();
            bridge.play_in_external_mpv(MpvLaunchRequest {
                media_id,
                episode: episode.get(),
                title,
                source: MediaSource::Remote(stream.url),
                resume_sec: 0,
                referer: stream.referer,
                opening_skip: None,
                upscale_mode: settings.player_upscale,
                auto_skip_opening: settings.auto_skip_opening,
            });
        }
    }

    pub(super) fn save_collection(&mut self, bridge: &CoreBridge) {
        let Some(detail) = &self.detail else {
            return;
        };
        self.in_collection = true;
        bridge.dispatch(CoreCommand::SetWatchStatus {
            media_id: detail.card.id,
            status: self.edit_status,
            progress: self.edit_progress,
        });
    }

    pub(super) fn select_source(&mut self, kind: VideoSourceKind, bridge: &CoreBridge) {
        self.selected_source = kind;
        if let Some(tr) = self.translations.iter().find(|t| t.kind == kind) {
            let tr_id = tr.id.clone();
            self.select_translation(tr_id, bridge);
        }
    }

    pub(super) fn select_translation(&mut self, tr_id: SmolStr, bridge: &CoreBridge) {
        self.selected_translation = Some(tr_id.clone());
        self.user_picked_translation = true;
        if let Some(detail) = &self.detail {
            bridge.dispatch(CoreCommand::SelectTranslation {
                media_id: detail.card.id,
                source: self.selected_source,
                translation_id: tr_id,
            });
        }
    }

    pub(super) fn save_score(&mut self, score: Option<Score100>, bridge: &CoreBridge) {
        let Some(detail) = &self.detail else {
            return;
        };
        self.edit_score = score;
        self.in_collection = true;
        bridge.dispatch(CoreCommand::SetMediaScore {
            media_id: detail.card.id,
            score,
        });
    }

    pub(super) fn toggle_episode_watched(&mut self, idx: usize, bridge: &CoreBridge) {
        let Some(detail) = &self.detail else {
            return;
        };
        let Some(&ep_num) = self.episodes.numbers.get(idx) else {
            return;
        };
        let Ok(ep) = EpisodeNumber::try_from(ep_num) else {
            return;
        };
        let cur = self.episodes.watched.get(idx).copied().unwrap_or(false);
        let next = !cur;
        let dur = self.episodes.duration_sec.get(idx).copied().unwrap_or(0);
        if let Some(slot) = self.episodes.watched.get_mut(idx) {
            *slot = next;
        }
        if let Some(slot) = self.episodes.position_sec.get_mut(idx) {
            *slot = if next { dur.max(61) } else { 0 };
        }
        bridge.dispatch(CoreCommand::MarkEpisodeWatched {
            media_id: detail.card.id,
            episode: ep,
            watched: next,
            duration_sec: dur,
        });
    }

    pub(super) fn play_episode(
        &mut self,
        ep_num: u16,
        external: bool,
        bridge: &CoreBridge,
    ) -> DetailAction {
        let Some(detail) = &self.detail else {
            return DetailAction::None;
        };
        let Some(tr_id) = self
            .selected_translation
            .clone()
            .filter(|id| !id.is_empty())
        else {
            return DetailAction::None;
        };
        if self.episodes.is_empty() {
            return DetailAction::None;
        }
        let media_id = detail.card.id;
        if external {
            if let Ok(ep) = EpisodeNumber::try_from(ep_num) {
                self.pending_external_play = Some((media_id, ep_num));
                bridge.dispatch(CoreCommand::ResolveStream {
                    media_id,
                    source: self.selected_source,
                    translation_id: tr_id,
                    episode: ep,
                    quality: self.selected_quality,
                });
            }
            return DetailAction::None;
        }

        let tr_name = self
            .translations
            .iter()
            .find(|t| t.id == tr_id)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        let title_str = if self.prefer_russian {
            detail
                .russian_title
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(detail.card.title.as_str())
        } else {
            detail.card.title.as_str()
        };
        let resume_sec = self
            .episodes
            .numbers
            .iter()
            .position(|&n| n == ep_num)
            .and_then(|idx| self.episodes.position_sec.get(idx).copied())
            .unwrap_or(0);

        DetailAction::OpenInPlayer(Box::new(PlayerSessionMeta {
            media_id,
            mal_id: detail.card.mal_id,
            title: SmolStr::from(title_str),
            source: self.selected_source,
            translation_id: tr_id,
            translation_name: tr_name,
            translations: self.translations.clone(),
            quality: self.selected_quality,
            episode: ep_num,
            episodes: self.episodes.clone(),
            resume_sec,
            is_theme: false,
            related: detail.related.to_vec(),
        }))
    }

    pub(super) fn download_season(&self, bridge: &CoreBridge) {
        let Some(detail) = &self.detail else {
            return;
        };
        let tr_id = self.selected_translation.clone().unwrap_or_default();
        let tr_title = self
            .translations
            .iter()
            .find(|t| t.id == tr_id)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        let reqs: Vec<DownloadEpisodeRequest> = self
            .episodes
            .numbers
            .iter()
            .enumerate()
            .filter_map(|(idx, &n)| {
                let ep = EpisodeNumber::try_from(n).ok()?;
                Some(DownloadEpisodeRequest {
                    media_id: detail.card.id,
                    mal_id: detail.card.mal_id,
                    episode: ep,
                    source: self.selected_source,
                    translation_id: tr_id.clone(),
                    translation_title: tr_title.clone(),
                    quality: self.selected_quality,
                    media_title: detail.card.title.clone(),
                    russian_title: detail.russian_title.clone(),
                    episode_title: self.episodes.titles.get(idx).cloned().unwrap_or_default(),
                    thumb_url: detail.card.thumb_url.clone(),
                    duration_sec: self.episodes.duration_sec.get(idx).copied().unwrap_or(0),
                    opening_start_sec: self.episodes.opening_start_sec.get(idx).copied().flatten(),
                    opening_end_sec: self.episodes.opening_end_sec.get(idx).copied().flatten(),
                })
            })
            .collect();
        if !reqs.is_empty() {
            bridge.dispatch(CoreCommand::DownloadSeason(reqs.into_boxed_slice()));
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        bridge: &CoreBridge,
        cache: &mut L1ImageCache,
        pal: ApplePalette,
    ) -> DetailAction {
        let mut action = DetailAction::None;

        ScrollArea::new()
            .id("detail-scroll")
            .insets(0.0, 128.0)
            .show(ui, |ui| {
                let hero_act = hero::draw_hero(self, ui, bridge, cache, pal);
                if !matches!(hero_act, DetailAction::None) {
                    action = hero_act;
                }

                if self.detail.is_some() {
                    ui.space(SPACE_MD);
                    let overview_act = info::draw_overview_section(self, ui, pal);
                    if !matches!(overview_act, DetailAction::None) {
                        action = overview_act;
                    }

                    let quick_rel_act = info::draw_quick_related_strip(self, ui, pal);
                    if !matches!(quick_rel_act, DetailAction::None) {
                        action = quick_rel_act;
                    }

                    ui.space(SPACE_LG);
                    let ep_act = episodes::draw_episodes_section(self, ui, bridge, pal);
                    if !matches!(ep_act, DetailAction::None) {
                        action = ep_act;
                    }

                    ui.space(SPACE_LG);
                    info::draw_characters_section(self, ui, bridge, cache, pal);

                    let extra_act = info::draw_extras_section(self, ui, bridge, cache, pal);
                    if !matches!(extra_act, DetailAction::None) {
                        action = extra_act;
                    }

                    let theme_act = info::draw_themes_section(self, ui, pal);
                    if !matches!(theme_act, DetailAction::None) {
                        action = theme_act;
                    }

                    comments::draw_comments_section(self, ui, bridge, cache, pal);
                }
            });

        action
    }
}

pub(crate) fn strip_html_text(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let normalized = raw
        .replace("<br />", "\n")
        .replace("<br/>", "\n")
        .replace("<br>", "\n")
        .replace("<BR>", "\n")
        .replace("</p>", "\n");
    let mut stripped = String::with_capacity(normalized.len());
    let mut in_tag = false;
    for ch in normalized.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => stripped.push(ch),
            _ => {}
        }
    }
    let decoded = stripped
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&mdash;", "—")
        .replace("&ndash;", "–")
        .replace("&hellip;", "…")
        .replace("&laquo;", "«")
        .replace("&raquo;", "»");

    let mut out = String::with_capacity(decoded.len());
    let mut consecutive_newlines = 0usize;
    for ch in decoded.trim().chars() {
        if ch == '\n' {
            consecutive_newlines += 1;
            if consecutive_newlines <= 2 {
                out.push('\n');
            }
        } else {
            consecutive_newlines = 0;
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use aniwatch_store::StoredMediaTranslation;
    use aniwatch_types::soa::EpisodeTable;
    use aniwatch_types::video::{TranslationOption, VideoSourceKind};
    use aniwatch_types::MediaId;
    use smol_str::SmolStr;

    use super::{DetailView, strip_html_text};
    use crate::runtime::CoreBridge;

    #[test]
    fn strip_html_removes_tags() {
        assert_eq!(strip_html_text("<p>Привет <b>мир</b></p>"), "Привет мир");
        assert_eq!(
            strip_html_text("<p>Line 1 &amp; &quot;2&quot;</p><br/><br><br>It&#039;s ok"),
            "Line 1 & \"2\"\n\nIt's ok"
        );
    }

    #[test]
    fn apply_video_sources_preserves_user_pick_and_restores_persisted_pref() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "aniwatch_detail_tr_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
        let bridge = CoreBridge::start_for_test(&tmp_dir).expect("start test bridge");

        let media_id = MediaId::new(NonZeroU32::new(77).expect("nz"));
        let translations: Box<[TranslationOption]> = vec![
            TranslationOption {
                id: SmolStr::new_static("alib"),
                title: SmolStr::new_static("AniLiberty"),
                kind: VideoSourceKind::Aniliberty,
                episodes_count: 12,
            },
            TranslationOption {
                id: SmolStr::new_static("610"),
                title: SmolStr::new_static("AniDUB"),
                kind: VideoSourceKind::Kodik,
                episodes_count: 12,
            },
        ]
        .into();

        let mut view = DetailView::new(false);
        view.loading_id = Some(media_id);
        view.apply_video_sources(
            media_id,
            translations.clone(),
            Box::new(EpisodeTable::default()),
            &bridge,
        );
        assert_eq!(view.selected_source, VideoSourceKind::Aniliberty);
        assert_eq!(view.selected_translation.as_deref(), Some("alib"));

        // User picks Kodik / AniDUB and SelectTranslation re-emits VideoSourcesLoaded
        view.selected_source = VideoSourceKind::Kodik;
        view.select_translation(SmolStr::new_static("610"), &bridge);
        view.apply_video_sources(
            media_id,
            translations.clone(),
            Box::new(EpisodeTable::default()),
            &bridge,
        );
        assert_eq!(view.selected_source, VideoSourceKind::Kodik);
        assert_eq!(view.selected_translation.as_deref(), Some("610"));

        // Re-opening restores saved pref from CoreHandle
        bridge
            .core()
            .save_media_translation_pref(
                media_id,
                &StoredMediaTranslation {
                    source: VideoSourceKind::Kodik,
                    translation_id: SmolStr::new_static("610"),
                },
            )
            .expect("save pref");
        let mut reopened = DetailView::new(false);
        reopened.loading_id = Some(media_id);
        reopened.apply_video_sources(
            media_id,
            translations,
            Box::new(EpisodeTable::default()),
            &bridge,
        );
        assert_eq!(reopened.selected_source, VideoSourceKind::Kodik);
        assert_eq!(reopened.selected_translation.as_deref(), Some("610"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn apply_video_sources_resyncs_from_partial_kodik_to_aniliberty_and_guards_unready_play() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "aniwatch_detail_resync_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
        let bridge = CoreBridge::start_for_test(&tmp_dir).expect("start test bridge");

        let media_id = MediaId::new(NonZeroU32::new(88).expect("nz"));
        let mut view = DetailView::new(false);
        view.loading_id = Some(media_id);

        // Before sources load, play_episode must be a no-op.
        assert!(matches!(
            view.play_episode(1, false, &bridge),
            super::DetailAction::None
        ));

        // Partial emit with Kodik only.
        let kodik_only: Box<[TranslationOption]> = vec![TranslationOption {
            id: SmolStr::new_static("610"),
            title: SmolStr::new_static("AniDUB"),
            kind: VideoSourceKind::Kodik,
            episodes_count: 1,
        }]
        .into();
        view.apply_video_sources(
            media_id,
            kodik_only,
            Box::new(EpisodeTable::default()),
            &bridge,
        );
        assert_eq!(view.selected_source, VideoSourceKind::Kodik);
        assert_eq!(view.selected_translation.as_deref(), Some("610"));

        // Final emit adds AniLiberty first (matching snapshot episodes) while user hasn't picked.
        let both: Box<[TranslationOption]> = vec![
            TranslationOption {
                id: SmolStr::new_static("alib"),
                title: SmolStr::new_static("AniLiberty"),
                kind: VideoSourceKind::Aniliberty,
                episodes_count: 1,
            },
            TranslationOption {
                id: SmolStr::new_static("610"),
                title: SmolStr::new_static("AniDUB"),
                kind: VideoSourceKind::Kodik,
                episodes_count: 1,
            },
        ]
        .into();
        view.apply_video_sources(
            media_id,
            both,
            Box::new(EpisodeTable::default()),
            &bridge,
        );
        assert_eq!(view.selected_source, VideoSourceKind::Aniliberty);
        assert_eq!(view.selected_translation.as_deref(), Some("alib"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn detail_view_open_populates_cached_header_synchronously() {
        use aniwatch_types::{MediaCard, MediaDetail, MediaFormat};

        let tmp_dir = std::env::temp_dir().join(format!(
            "aniwatch_detail_instant_open_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
        let bridge = CoreBridge::start_for_test(&tmp_dir).expect("start test bridge");

        let media_id = MediaId::new(NonZeroU32::new(777).expect("nz"));
        let cached = MediaDetail {
            card: MediaCard {
                id: media_id,
                mal_id: None,
                title: "Instant Header".into(),
                thumb_url: None,
                cover_url: None,
                genres: Default::default(),
                episodes: Some(12),
                year: Some(2025),
                score: None,
                format: MediaFormat::Tv,
                watch_status: None,
            },
            native_title: None,
            russian_title: Some("Мгновенная шапка".into()),
            banner_url: None,
            description: "<b>Hello</b> world".into(),
            studios: Default::default(),
            tags: Default::default(),
            duration_mins: Some(24),
            season: None,
            is_adult: false,
            shiki_score: None,
            related: Default::default(),
            characters: Default::default(),
        };
        bridge
            .core()
            .inner()
            .db()
            .upsert_media_detail(&cached, 1000)
            .expect("seed detail");

        let mut view = DetailView::new(true);
        let mut cache = crate::image_cache::L1ImageCache::with_defaults();
        view.open(media_id, &bridge, &mut cache);

        assert_eq!(
            view.detail
                .as_ref()
                .and_then(|d| d.russian_title.as_deref()),
            Some("Мгновенная шапка")
        );
        assert_eq!(view.cleaned_description, "Hello world");

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn detail_view_primary_cta_switches_to_continue_after_episode_one() {
        use aniwatch_types::soa::CollectionTable;
        use aniwatch_types::{MediaCard, MediaDetail, MediaFormat, ThemeSkin, WatchStatus};
        use rust_glass::prelude::{region, vec2, Context};

        let tmp_dir = std::env::temp_dir().join(format!(
            "aniwatch_detail_continue_btn_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
        let bridge = CoreBridge::start_for_test(&tmp_dir).expect("start test bridge");

        let media_id = MediaId::new(NonZeroU32::new(888).expect("nz"));
        let mut view = DetailView::new(false);
        view.loading_id = Some(media_id);
        view.apply_detail(
            MediaDetail {
                card: MediaCard {
                    id: media_id,
                    mal_id: None,
                    title: "Test Anime".into(),
                    thumb_url: None,
                    cover_url: None,
                    genres: Default::default(),
                    episodes: Some(3),
                    year: Some(2025),
                    score: None,
                    format: MediaFormat::Tv,
                    watch_status: None,
                },
                native_title: None,
                russian_title: None,
                banner_url: None,
                description: "Desc".into(),
                studios: Default::default(),
                tags: Default::default(),
                duration_mins: Some(24),
                season: None,
                is_adult: false,
                shiki_score: None,
                related: Default::default(),
                characters: Default::default(),
            },
            &bridge,
        );

        let translations: Box<[TranslationOption]> = vec![TranslationOption {
            id: SmolStr::new_static("alib"),
            title: SmolStr::new_static("AniLiberty"),
            kind: VideoSourceKind::Aniliberty,
            episodes_count: 3,
        }]
        .into();
        let mut episodes = EpisodeTable::with_capacity(3);
        for ep in 1..=3u16 {
            episodes.push(
                ep,
                SmolStr::from(format!("Серия {ep}")),
                None,
                None,
                None,
                None,
                None,
                false,
                0,
                1440,
            );
        }
        view.apply_video_sources(media_id, translations, Box::new(episodes), &bridge);

        let mut cache = crate::image_cache::L1ImageCache::with_defaults();
        let pal = crate::theme::ApplePalette::for_skin(ThemeSkin::Dark);
        let mut ctx = Context::new();
        ctx.set_accessibility(true);
        crate::theme::apply_skin(ThemeSkin::Dark, 0.5, false, &mut ctx);

        let render_hero = |view: &mut DetailView,
                           ctx: &mut Context,
                           cache: &mut crate::image_cache::L1ImageCache| {
            ctx.begin_frame(vec2(1280.0, 800.0), 1.0, 0.0, &[]);
            let screen = ctx.screen;
            region(ctx, "detail-hero-cta-test", screen, |ui| {
                ui.clip = screen;
                super::hero::draw_hero(view, ui, &bridge, cache, pal);
            });
            ctx.end_frame();
            (
                ctx.access_nodes().iter().any(|n| n.label == "Смотреть"),
                ctx.access_nodes()
                    .iter()
                    .any(|n| n.label == "Продолжить просмотр"),
            )
        };

        // Initially no episodes watched -> shows "Смотреть" for episode 1.
        assert_eq!(
            view.primary_watch_target(),
            Some(aniwatch_core::ContinueEpisodeTarget {
                episode: 1,
                is_continue: false
            })
        );
        let (has_watch, has_continue) = render_hero(&mut view, &mut ctx, &mut cache);
        assert!(has_watch);
        assert!(!has_continue);

        // User watches episode 1 (updates watch status & episode watched flag).
        view.episodes.watched[0] = true;
        view.apply_collection(&CollectionTable {
            media_ids: vec![media_id],
            mal_ids: vec![None],
            statuses: vec![WatchStatus::Watching],
            progress: vec![1],
            scores: vec![None],
            updated_at_ms: vec![1000],
            titles: vec![SmolStr::new_static("Test Anime")],
            russian_titles: vec![None],
            thumb_urls: vec![None],
            episodes: vec![Some(3)],
        });
        assert_eq!(
            view.primary_watch_target(),
            Some(aniwatch_core::ContinueEpisodeTarget {
                episode: 2,
                is_continue: true
            })
        );
        let (has_watch_after, has_continue_after) = render_hero(&mut view, &mut ctx, &mut cache);
        assert!(!has_watch_after);
        assert!(has_continue_after);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn detail_view_recovery_reloads_failed_detail_and_sources() {
        let media_id = MediaId::new(NonZeroU32::new(77).unwrap());
        let mut view = DetailView::new(false);
        view.loading_id = Some(media_id);
        view.detail_loading = true;
        view.sources_loading = true;

        view.apply_error(SmolStr::new_static("network error"));
        assert!(!view.detail_loading);
        assert!(!view.sources_loading);
        assert!(view.needs_recovery());

        let mut cmds = Vec::new();
        view.prepare_recovery(&mut cmds);
        assert_eq!(cmds, vec![aniwatch_core::CoreCommand::LoadDetail(media_id)]);
        assert!(view.detail_loading);
    }
}
