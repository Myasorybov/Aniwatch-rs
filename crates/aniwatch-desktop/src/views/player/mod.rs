use std::time::{Duration, Instant};

use aniwatch_core::CoreCommand;
use aniwatch_store::StoredPlayerExtraPrefs;
use aniwatch_types::soa::EpisodeTable;
use aniwatch_types::video::{ResolvedStream, TranslationOption, VideoQuality, VideoSourceKind};
use aniwatch_types::{
    EpisodeNumber, EpisodeSkipTimes, MalId, MediaDetail, MediaId, PartyControlMode,
    PartyMediaTarget, PartyPlaybackAction, PartyRole, PartySyncDirective, PlayerUpscaleMode,
    RelatedMedia, SafeImageUrl, SkipSegment, WatchPartySnapshot,
};
use rust_glass::animation::Tuning;
use rust_glass::input::Key;
use rust_glass::prelude::*;
use smol_str::SmolStr;

use crate::player::{MediaSource, MpvLaunchRequest, PlayerState};
use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, AppleType, contain_rect};

mod controls;
mod drawer;
mod party_drawer;

const SPEED_STEPS: [u16; 5] = [100, 125, 150, 200, 75];
#[cfg(test)]
const AUTO_HIDE_DELAY: Duration = Duration::from_millis(2500);
const AUTO_NEXT_DELAY: Duration = Duration::from_secs(5);
const ED_AUTO_NEXT_DELAY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct EdAutoNextState {
    deadline: Option<Instant>,
    paused_remaining: Option<Duration>,
    cancelled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EdAutoNextTick {
    Idle,
    Countdown { secs_left: u64, running: bool },
    Trigger,
}

impl EdAutoNextState {
    pub(super) fn reset(&mut self) {
        self.deadline = None;
        self.paused_remaining = None;
        self.cancelled = false;
    }

    pub(super) fn cancel(&mut self) {
        self.deadline = None;
        self.paused_remaining = None;
        self.cancelled = true;
    }

    pub(super) fn tick(
        &mut self,
        now: Instant,
        enabled: bool,
        in_ending: bool,
        is_playing: bool,
        is_paused: bool,
        has_next: bool,
    ) -> EdAutoNextTick {
        if !enabled || !has_next || self.cancelled || !in_ending {
            self.deadline = None;
            self.paused_remaining = None;
            return EdAutoNextTick::Idle;
        }
        if is_playing {
            let deadline = match self.deadline {
                Some(d) => d,
                None => {
                    let rem = self.paused_remaining.take().unwrap_or(ED_AUTO_NEXT_DELAY);
                    let d = now + rem;
                    self.deadline = Some(d);
                    d
                }
            };
            if now >= deadline {
                self.deadline = None;
                self.paused_remaining = None;
                return EdAutoNextTick::Trigger;
            }
            let rem = deadline - now;
            let secs_left = u64::try_from(rem.as_millis().div_ceil(1000))
                .unwrap_or(1)
                .max(1);
            return EdAutoNextTick::Countdown {
                secs_left,
                running: true,
            };
        }
        if is_paused {
            if let Some(deadline) = self.deadline.take() {
                let rem = deadline.saturating_duration_since(now);
                self.paused_remaining = Some(rem.max(Duration::from_millis(200)));
            }
            if let Some(rem) = self.paused_remaining {
                let secs_left = u64::try_from(rem.as_millis().div_ceil(1000))
                    .unwrap_or(1)
                    .max(1);
                return EdAutoNextTick::Countdown {
                    secs_left,
                    running: false,
                };
            }
        }
        EdAutoNextTick::Idle
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerExitAction {
    None,
    Back,
    OpenRelated(MediaId),
}

#[derive(Clone, Debug)]
pub struct PlayerSessionMeta {
    pub media_id: MediaId,
    pub mal_id: Option<MalId>,
    pub title: SmolStr,
    pub source: VideoSourceKind,
    pub translation_id: SmolStr,
    pub translation_name: SmolStr,
    pub translations: Vec<TranslationOption>,
    pub quality: VideoQuality,
    pub episode: u16,
    pub episodes: EpisodeTable,
    pub resume_sec: u32,
    pub is_theme: bool,
    pub related: Vec<RelatedMedia>,
}

pub struct PlayerView {
    pub(super) session: Option<PlayerSessionMeta>,
    pub(super) last_request: Option<MpvLaunchRequest>,
    pub(super) player_state: PlayerState,
    pub(super) preferred_upscale: PlayerUpscaleMode,
    pub(super) preferred_auto_next: bool,
    pub(super) preferred_auto_skip: bool,
    pub(super) extra_prefs: StoredPlayerExtraPrefs,
    pub(super) adv_prefs: aniwatch_store::StoredPlayerAdvancedPrefs,
    pub(super) auto_fallback_used: bool,
    pub(super) discord_rpc: crate::discord_rpc::DiscordRpc,
    pub(super) last_rpc_state: Option<(bool, u16, u32)>,
    pub(super) tracks_auto_applied: bool,
    pub(super) ed_skipped: bool,
    pub(super) opening_skip: Option<SkipSegment>,
    pub(super) ending_skip: Option<SkipSegment>,

    pub(super) hud_visible: bool,
    pub(super) pointer_initialized: bool,
    pub(super) last_pointer_pos: Option<Vec2>,
    pub(super) hide_deadline: Option<Instant>,
    pub(super) was_playing: bool,
    pub(super) was_paused: bool,
    pub(super) pointer_over_hud: bool,

    pub(super) drawer_open: bool,
    pub(super) party_drawer_open: bool,
    pub(super) settings_open: bool,
    pub(super) shortcuts_open: bool,
    pub(super) fullscreen: bool,
    pub(super) party: Option<WatchPartySnapshot>,
    pub(super) party_nick_input: String,
    pub(super) party_join_input: String,
    pub(super) party_chat_input: String,
    pub(super) party_host_only_draft: bool,
    pub(super) party_unread_count: u32,
    pub(super) party_last_seen_msg_id: u64,
    pub(super) party_echo_suppress_until: Option<Instant>,
    pub(super) party_last_drift_check: Option<Instant>,
    pub(super) party_drift_nudged: bool,
    pub(super) party_was_buffering: bool,
    pub(super) party_pending_directive: Option<PartySyncDirective>,
    pub(super) party_auto_copied_url: Option<Box<str>>,
    pub(super) pending_translation_switch: Option<(VideoSourceKind, SmolStr, u32)>,
    pub(super) auto_next_deadline: Option<Instant>,
    pub(super) auto_next_cancelled: bool,
    pub(super) ed_auto_next: EdAutoNextState,
    pub(super) was_finished: bool,
    pub(super) next_ep_prefetched_for: Option<(MediaId, u16)>,
    pub(super) ep_query: String,
    pub(super) ep_block: usize,
    pub(super) ep_reverse: bool,

    pub(super) seek_pct: f32,
    pub(super) seek_dragging: bool,
    pub(super) seek_lock_until: Option<Instant>,
    pub(super) volume_pct: f32,
    pub(super) volume_dragging: bool,
    pub(super) volume_lock_until: Option<Instant>,
    pub(super) last_sent_volume: u8,
    video_tex: Option<(ImageId, u32, u32)>,
}

impl PlayerView {
    #[must_use]
    pub fn new(bridge: &CoreBridge) -> Self {
        let settings = bridge.core().get_settings().unwrap_or_default();
        let extra_prefs = bridge.core().get_player_extra_prefs().unwrap_or_default();
        let adv_prefs = bridge.core().get_player_advanced_prefs().unwrap_or_default();
        let discord_rpc = crate::discord_rpc::DiscordRpc::new();
        discord_rpc.configure(adv_prefs.discord_rpc_enabled, adv_prefs.discord_rpc_hide_adult);
        let initial_vol = bridge
            .core()
            .get_player_state_prefs()
            .unwrap_or_default()
            .volume
            .min(100);
        let initial_nick = bridge
            .core()
            .auth_status()
            .ok()
            .and_then(|s| s.anilist.or(s.shikimori))
            .map(|p| p.username.to_string())
            .unwrap_or_default();
        Self {
            session: None,
            last_request: None,
            player_state: bridge.latest_player_state(),
            preferred_upscale: settings.player_upscale,
            preferred_auto_next: settings.auto_next_episode,
            preferred_auto_skip: settings.auto_skip_opening,
            extra_prefs,
            adv_prefs,
            auto_fallback_used: false,
            discord_rpc,
            last_rpc_state: None,
            tracks_auto_applied: false,
            ed_skipped: false,
            opening_skip: None,
            ending_skip: None,
            hud_visible: false,
            pointer_initialized: false,
            last_pointer_pos: None,
            hide_deadline: None,
            was_playing: false,
            was_paused: false,
            pointer_over_hud: false,
            drawer_open: false,
            party_drawer_open: false,
            settings_open: false,
            shortcuts_open: false,
            fullscreen: false,
            party: None,
            party_nick_input: initial_nick,
            party_join_input: String::new(),
            party_chat_input: String::new(),
            party_host_only_draft: false,
            party_unread_count: 0,
            party_last_seen_msg_id: 0,
            party_echo_suppress_until: None,
            party_last_drift_check: None,
            party_drift_nudged: false,
            party_was_buffering: false,
            party_pending_directive: None,
            party_auto_copied_url: None,
            pending_translation_switch: None,
            auto_next_deadline: None,
            auto_next_cancelled: false,
            ed_auto_next: EdAutoNextState::default(),
            was_finished: false,
            next_ep_prefetched_for: None,
            ep_query: String::new(),
            ep_block: 0,
            ep_reverse: false,
            seek_pct: 0.0,
            seek_dragging: false,
            seek_lock_until: None,
            volume_pct: f32::from(initial_vol),
            volume_dragging: false,
            volume_lock_until: None,
            last_sent_volume: initial_vol,
            video_tex: None,
        }
    }

    pub(crate) fn open_capture_preview(
        &mut self,
        detail: &MediaDetail,
        episodes: EpisodeTable,
    ) {
        self.opening_skip = episodes
            .get(0)
            .and_then(|e| SkipSegment::new(e.opening_start_sec?, e.opening_end_sec?));
        self.ending_skip = None;
        self.session = Some(PlayerSessionMeta {
            media_id: detail.card.id,
            mal_id: detail.card.mal_id,
            title: detail
                .russian_title
                .clone()
                .unwrap_or_else(|| detail.card.title.clone()),
            source: VideoSourceKind::Aniliberty,
            translation_id: SmolStr::new_static("preview"),
            translation_name: SmolStr::new_static("AniLiberty"),
            translations: Vec::new(),
            quality: VideoQuality::Q1080,
            episode: episodes.numbers.first().copied().unwrap_or(1),
            episodes,
            resume_sec: 0,
            is_theme: false,
            related: detail.related.to_vec(),
        });
        self.drawer_open = false;
        self.settings_open = false;
        self.shortcuts_open = false;
        self.reveal_hud();
    }

    pub fn open_party_drawer(&mut self) {
        self.party_drawer_open = true;
        self.drawer_open = false;
        self.settings_open = false;
        self.shortcuts_open = false;
        self.party_unread_count = 0;
        self.reveal_hud();
    }

    pub(super) fn current_playback_tuple(&self) -> (u64, bool, u16) {
        match &self.player_state {
            PlayerState::Playing {
                position_ms,
                speed_x100,
                ..
            } => (*position_ms, true, *speed_x100),
            PlayerState::Paused {
                position_ms,
                speed_x100,
                ..
            } => (*position_ms, false, *speed_x100),
            _ => (
                self.session.as_ref().map_or(0, |s| u64::from(s.resume_sec) * 1000),
                false,
                100,
            ),
        }
    }

    pub(super) fn party_active(&self) -> Option<&WatchPartySnapshot> {
        self.party.as_ref().filter(|p| p.active)
    }

    pub(super) fn party_can_control(&self) -> bool {
        let Some(p) = self.party_active() else {
            return true;
        };
        p.role == PartyRole::Host || p.control_mode == PartyControlMode::Everyone
    }

    pub(super) fn party_toggle_pause(&mut self, ctx: &mut Context, bridge: &CoreBridge) {
        if self.party_active().is_none() {
            bridge.toggle_pause();
            return;
        }
        if !self.party_can_control() {
            ctx.toast(
                Some(Icon::Warning),
                "Управлять воспроизведением может только хост",
            );
            return;
        }
        let (pos_ms, playing, _) = self.current_playback_tuple();
        self.party_echo_suppress_until = Some(Instant::now() + Duration::from_millis(500));
        bridge.set_paused(playing);
        let action = if playing {
            PartyPlaybackAction::Pause { pos_ms }
        } else {
            PartyPlaybackAction::Play { pos_ms }
        };
        bridge.dispatch(CoreCommand::WatchPartyAction(Box::new(action)));
    }

    pub(super) fn party_seek_to_ms(
        &mut self,
        target_ms: u64,
        ctx: &mut Context,
        bridge: &CoreBridge,
    ) {
        if self.party_active().is_none() {
            bridge.seek_to_ms(target_ms);
            return;
        }
        if !self.party_can_control() {
            ctx.toast(
                Some(Icon::Warning),
                "Управлять воспроизведением может только хост",
            );
            return;
        }
        self.party_echo_suppress_until = Some(Instant::now() + Duration::from_millis(500));
        bridge.seek_to_ms(target_ms);
        bridge.dispatch(CoreCommand::WatchPartyAction(Box::new(
            PartyPlaybackAction::Seek { pos_ms: target_ms },
        )));
    }

    pub(super) fn party_seek_relative(
        &mut self,
        delta_sec: i32,
        ctx: &mut Context,
        bridge: &CoreBridge,
    ) {
        if self.party_active().is_none() {
            bridge.seek_relative(delta_sec);
            return;
        }
        let (pos_ms, _, _) = self.current_playback_tuple();
        let next = (pos_ms as i64 + i64::from(delta_sec) * 1000).max(0) as u64;
        self.party_seek_to_ms(next, ctx, bridge);
    }

    pub(super) fn party_set_speed(
        &mut self,
        speed_x100: u16,
        ctx: &mut Context,
        bridge: &CoreBridge,
    ) {
        if self.party_active().is_none() {
            bridge.set_speed(speed_x100);
            return;
        }
        if !self.party_can_control() {
            ctx.toast(
                Some(Icon::Warning),
                "Управлять воспроизведением может только хост",
            );
            return;
        }
        let (pos_ms, _, _) = self.current_playback_tuple();
        self.party_echo_suppress_until = Some(Instant::now() + Duration::from_millis(500));
        bridge.set_ephemeral_speed(speed_x100);
        bridge.dispatch(CoreCommand::WatchPartyAction(Box::new(
            PartyPlaybackAction::SetSpeed { speed_x100, pos_ms },
        )));
    }

    pub fn apply_party_snapshot(&mut self, snap: WatchPartySnapshot, ctx: &mut Context) {
        if snap.active && snap.role == PartyRole::Host {
            if let Some(ref url) = snap.invite_url {
                if self.party_auto_copied_url.as_deref() != Some(url.as_ref()) {
                    self.party_auto_copied_url = Some(url.clone());
                    ctx.copy_text(url.to_string());
                    ctx.toast(
                        Some(Icon::Check),
                        "Лобби создано — ссылка скопирована в буфер обмена",
                    );
                }
            }
        } else if !snap.active {
            self.party_auto_copied_url = None;
            self.party_unread_count = 0;
            self.party_last_seen_msg_id = 0;
            self.party_drift_nudged = false;
            self.party_was_buffering = false;
            self.party_pending_directive = None;
        }

        let max_id = snap.messages.last().map_or(0, |m| m.id);
        if self.party_drawer_open {
            self.party_unread_count = 0;
            self.party_last_seen_msg_id = max_id;
        } else if max_id > self.party_last_seen_msg_id {
            let new_msgs = snap
                .messages
                .iter()
                .filter(|m| m.id > self.party_last_seen_msg_id && !m.system)
                .count() as u32;
            self.party_unread_count = self.party_unread_count.saturating_add(new_msgs);
            self.party_last_seen_msg_id = max_id;
        }

        self.party = Some(snap);
    }

    pub fn clear_session(&mut self) {
        self.session = None;
        self.last_request = None;
    }

    pub fn broadcast_session_to_party(
        &mut self,
        meta: &PlayerSessionMeta,
        ctx: &mut Context,
        bridge: &CoreBridge,
    ) {
        if self.party_active().is_none() || !self.party_can_control() || meta.is_theme {
            return;
        }
        let target = PartyMediaTarget {
            media_id: meta.media_id,
            mal_id: meta.mal_id,
            title: meta.title.clone(),
            episode: meta.episode,
            source: meta.source,
            translation_id: meta.translation_id.clone(),
            translation_name: meta.translation_name.clone(),
        };
        self.party_echo_suppress_until = Some(Instant::now() + Duration::from_millis(700));
        bridge.dispatch(CoreCommand::WatchPartyAction(Box::new(
            PartyPlaybackAction::SwitchMedia {
                media: Box::new(target),
                pos_ms: u64::from(meta.resume_sec) * 1000,
                playing: true,
            },
        )));
        ctx.toast(
            Some(Icon::Wifi),
            format!("Запущено в лобби: {} — Серия {}", meta.title, meta.episode),
        );
    }

    pub fn apply_party_sync_directive(
        &mut self,
        dir: PartySyncDirective,
        in_player: bool,
        bridge: &CoreBridge,
    ) -> Option<PartyMediaTarget> {
        if let Some(ref target) = dir.media {
            if !in_player {
                let should_open = matches!(dir.reason.as_str(), "media" | "welcome")
                    || (self.session.is_none() && dir.should_play);
                if should_open {
                    let ret = target.clone();
                    self.party_pending_directive = Some(dir);
                    return Some(ret);
                }
                return None;
            }
            let same_media = self
                .session
                .as_ref()
                .is_some_and(|s| s.media_id == target.media_id && !s.is_theme);
            if !same_media {
                let ret = target.clone();
                self.party_pending_directive = Some(dir);
                return Some(ret);
            }
            let same_ep = self
                .session
                .as_ref()
                .is_some_and(|s| s.episode == target.episode);
            if !same_ep {
                let ep_num = target.episode;
                self.party_pending_directive = Some(dir);
                self.switch_episode_local(ep_num, bridge);
                return None;
            }
        }
        if !in_player {
            return None;
        }

        self.party_echo_suppress_until = Some(Instant::now() + Duration::from_millis(500));
        let (local_ms, _, _) = self.current_playback_tuple();
        bridge.set_paused(!dir.should_play);
        let diff = (local_ms as i64 - dir.target_pos_ms as i64).abs();
        if dir.force_seek || diff > 750 {
            bridge.seek_to_ms(dir.target_pos_ms);
        }
        bridge.set_ephemeral_speed(dir.speed_x100);
        self.party_drift_nudged = false;
        None
    }

    pub fn set_preferred_upscale(&mut self, mode: PlayerUpscaleMode) {
        self.preferred_upscale = mode;
    }

    pub fn sync_settings(&mut self, upscale: PlayerUpscaleMode, auto_next: bool, auto_skip: bool) {
        self.preferred_upscale = upscale;
        self.preferred_auto_next = auto_next;
        self.preferred_auto_skip = auto_skip;
    }

    pub fn reload_extra_prefs(&mut self, bridge: &CoreBridge) {
        self.extra_prefs = bridge.core().get_player_extra_prefs().unwrap_or_default();
        self.adv_prefs = bridge.core().get_player_advanced_prefs().unwrap_or_default();
        self.discord_rpc.configure(
            self.adv_prefs.discord_rpc_enabled,
            self.adv_prefs.discord_rpc_hide_adult,
        );
    }

    pub(super) fn save_extra_prefs(&self, bridge: &CoreBridge) {
        let _ = bridge.core().save_player_extra_prefs(&self.extra_prefs);
    }

    pub(super) fn save_adv_prefs(&self, bridge: &CoreBridge) {
        let _ = bridge.core().save_player_advanced_prefs(&self.adv_prefs);
        self.discord_rpc.configure(
            self.adv_prefs.discord_rpc_enabled,
            self.adv_prefs.discord_rpc_hide_adult,
        );
    }

    pub(super) fn open_current_in_external_mpv(&mut self, bridge: &CoreBridge) {
        let Some(mut req) = self.last_request.clone() else {
            return;
        };
        req.resume_sec = self.current_position_sec();
        req.upscale_mode = self.preferred_upscale;
        req.auto_skip_opening = self.preferred_auto_skip;
        bridge.play_in_external_mpv(req);
        self.settings_open = false;
    }

    pub(super) fn fallback_translation(&self) -> Option<(VideoSourceKind, SmolStr, SmolStr)> {
        let s = self.session.as_ref()?;
        s.translations
            .iter()
            .find(|t| t.kind != s.source || t.id != s.translation_id)
            .map(|t| (t.kind, t.id.clone(), t.title.clone()))
    }

    fn hud_auto_hide_delay(&self) -> Duration {
        let ms = self.extra_prefs.hud_auto_hide_ms.clamp(1000, 10_000);
        Duration::from_millis(u64::from(ms))
    }

    fn maybe_apply_preferred_tracks(&mut self, bridge: &CoreBridge) {
        if self.tracks_auto_applied {
            return;
        }
        let tracks = bridge.player_tracks();
        if tracks.is_empty() {
            return;
        }
        self.tracks_auto_applied = true;
        if let Some(ref want_audio) = self.extra_prefs.preferred_audio_lang {
            let needle = want_audio.trim().to_lowercase();
            if !needle.is_empty() {
                if let Some(t) = tracks.iter().find(|t| {
                    t.kind == crate::player::MediaTrackKind::Audio
                        && t.lang
                            .as_deref()
                            .is_some_and(|l| l.to_lowercase().starts_with(&needle))
                }) {
                    if !t.selected {
                        bridge.set_player_audio_track(t.id);
                    }
                }
            }
        }
        if let Some(ref want_sub) = self.extra_prefs.preferred_sub_lang {
            let needle = want_sub.trim().to_lowercase();
            if needle == "off" || needle == "none" {
                bridge.set_player_sub_track(None);
            } else if !needle.is_empty() {
                if let Some(t) = tracks.iter().find(|t| {
                    t.kind == crate::player::MediaTrackKind::Sub
                        && t.lang
                            .as_deref()
                            .is_some_and(|l| l.to_lowercase().starts_with(&needle))
                }) {
                    if !t.selected {
                        bridge.set_player_sub_track(Some(t.id));
                    }
                }
            }
        }
    }

    pub(super) fn toggle_fullscreen(&mut self, ctx: &mut Context) {
        self.fullscreen = !self.fullscreen;
        ctx.set_fullscreen(self.fullscreen);
    }

    fn exit_fullscreen_if_active(&mut self, ctx: &mut Context) {
        if self.fullscreen {
            self.fullscreen = false;
            ctx.set_fullscreen(false);
        }
    }

    fn reset_hud_hidden(&mut self) {
        self.hud_visible = false;
        self.hide_deadline = None;
        self.last_pointer_pos = None;
        self.pointer_initialized = false;
        self.pointer_over_hud = false;
        self.drawer_open = false;
        self.settings_open = false;
        self.shortcuts_open = false;
        self.was_playing = false;
        self.was_paused = false;
        self.auto_next_deadline = None;
        self.auto_next_cancelled = false;
        self.ed_auto_next.reset();
        self.was_finished = false;
        self.tracks_auto_applied = false;
        self.ed_skipped = false;
    }

    pub fn release_video_texture(&mut self, ctx: &mut Context) {
        if let Some((old_id, _, _)) = self.video_tex.take() {
            ctx.remove_image(old_id);
        }
    }

    fn episode_opening_skip(episodes: &EpisodeTable, ep_num: u16) -> Option<SkipSegment> {
        let idx = episodes.numbers.iter().position(|&n| n == ep_num)?;
        let s = episodes.opening_start_sec.get(idx).copied().flatten()?;
        let e = episodes.opening_end_sec.get(idx).copied().flatten()?;
        SkipSegment::new(s, e)
    }

    pub fn open_session(&mut self, meta: &PlayerSessionMeta, bridge: &CoreBridge) {
        self.session = Some(meta.clone());
        self.opening_skip = Self::episode_opening_skip(&meta.episodes, meta.episode);
        self.ending_skip = None;
        self.auto_fallback_used = false;
        self.last_rpc_state = None;
        self.pending_translation_switch = None;
        self.next_ep_prefetched_for = None;
        self.ep_query.clear();
        self.ep_block = 0;
        self.seek_pct = 0.0;
        self.seek_dragging = false;
        self.seek_lock_until = None;
        self.reset_hud_hidden();

        if !meta.is_theme {
            if let Ok(ep) = EpisodeNumber::try_from(meta.episode) {
                bridge.dispatch(CoreCommand::ResolveStream {
                    media_id: meta.media_id,
                    source: meta.source,
                    translation_id: meta.translation_id.clone(),
                    episode: ep,
                    quality: meta.quality,
                });
                bridge.dispatch(CoreCommand::LoadSkipTimes {
                    media_id: meta.media_id,
                    mal_id: meta.mal_id,
                    episode: ep,
                });
            }
        }
    }

    pub fn open_theme(
        &mut self,
        media_id: MediaId,
        title: SmolStr,
        url: SafeImageUrl,
        bridge: &CoreBridge,
    ) {
        let settings = bridge.core().get_settings().unwrap_or_default();
        self.preferred_upscale = settings.player_upscale;
        self.preferred_auto_next = settings.auto_next_episode;
        self.preferred_auto_skip = settings.auto_skip_opening;
        let req = MpvLaunchRequest {
            media_id,
            episode: 1,
            title,
            source: MediaSource::Remote(url),
            resume_sec: 0,
            referer: None,
            opening_skip: None,
            upscale_mode: settings.player_upscale,
            auto_skip_opening: false,
        };
        self.open_direct(&req, bridge);
    }

    pub fn open_offline(&mut self, req: &MpvLaunchRequest, bridge: &CoreBridge) {
        self.open_direct(req, bridge);
    }

    pub fn open_direct(&mut self, req: &MpvLaunchRequest, bridge: &CoreBridge) {
        self.attach_running(req);
        bridge.play_in_mpv(req.clone());
    }

    pub fn attach_running(&mut self, req: &MpvLaunchRequest) {
        self.session = None;
        self.last_request = Some(req.clone());
        self.opening_skip = req
            .opening_skip
            .and_then(|(s, e)| SkipSegment::new(u32::from(s), u32::from(e)));
        self.ending_skip = None;
        self.pending_translation_switch = None;
        self.seek_pct = 0.0;
        self.seek_dragging = false;
        self.seek_lock_until = None;
        self.reset_hud_hidden();
    }

    pub fn apply_skip_times(
        &mut self,
        media_id: MediaId,
        episode: EpisodeNumber,
        skips: EpisodeSkipTimes,
        bridge: &CoreBridge,
    ) {
        let matches = self
            .session
            .as_ref()
            .is_some_and(|s| s.media_id == media_id && s.episode == episode.get());
        if !matches {
            return;
        }
        let mut changed = false;
        if self.opening_skip.is_none() && skips.opening.is_some() {
            self.opening_skip = skips.opening;
            changed = true;
        }
        if self.ending_skip.is_none() && skips.ending.is_some() {
            self.ending_skip = skips.ending;
            changed = true;
        }
        if changed {
            bridge.set_player_skip_times(self.opening_skip, self.ending_skip);
        }
    }

    pub fn apply_video_sources(
        &mut self,
        media_id: MediaId,
        translations: &[TranslationOption],
        episodes: &EpisodeTable,
        bridge: &CoreBridge,
    ) {
        let Some(ref mut s) = self.session else {
            return;
        };
        if s.media_id != media_id {
            return;
        }
        s.translations = translations.to_vec();
        let Some((target_src, target_tr_id, resume_sec)) = self.pending_translation_switch.clone()
        else {
            return;
        };
        if !episodes.is_empty()
            && translations
                .iter()
                .any(|t| t.kind == target_src && t.id == target_tr_id)
        {
            self.pending_translation_switch = None;
            s.source = target_src;
            s.translation_id = target_tr_id.clone();
            if let Some(tr) = translations
                .iter()
                .find(|t| t.kind == target_src && t.id == target_tr_id)
            {
                s.translation_name = tr.title.clone();
            }
            s.episodes = episodes.clone();
            if !s.episodes.numbers.contains(&s.episode) {
                s.episode = s.episodes.numbers.first().copied().unwrap_or(1);
            }
            s.resume_sec = resume_sec;
            let meta = s.clone();
            self.open_session(&meta, bridge);
        }
    }

    pub(super) fn current_position_sec(&self) -> u32 {
        match &self.player_state {
            PlayerState::Playing { position_sec, .. }
            | PlayerState::Paused { position_sec, .. } => *position_sec,
            _ => self.session.as_ref().map_or(0, |s| s.resume_sec),
        }
    }

    pub(super) fn switch_quality(&mut self, quality: VideoQuality, bridge: &CoreBridge) {
        let resume = self.current_position_sec();
        let Some(ref mut s) = self.session else {
            return;
        };
        if s.quality == quality {
            return;
        }
        s.quality = quality;
        s.resume_sec = resume;
        let meta = s.clone();
        let mut settings = bridge.core().get_settings().unwrap_or_default();
        settings.preferred_quality = quality.height_px();
        bridge.dispatch(CoreCommand::UpdateSettings(Box::new(settings)));
        self.open_session(&meta, bridge);
    }

    pub(super) fn switch_translation(
        &mut self,
        source: VideoSourceKind,
        translation_id: SmolStr,
        bridge: &CoreBridge,
    ) {
        let resume = self.current_position_sec();
        let Some(ref s) = self.session else {
            return;
        };
        if s.source == source && s.translation_id == translation_id {
            return;
        }
        let media_id = s.media_id;
        self.pending_translation_switch = Some((source, translation_id.clone(), resume));
        bridge.dispatch(CoreCommand::SelectTranslation {
            media_id,
            source,
            translation_id,
        });
    }

    pub(super) fn set_upscale_mode(&mut self, mode: PlayerUpscaleMode, bridge: &CoreBridge) {
        self.preferred_upscale = mode;
        bridge.set_player_upscale(mode);
        let mut settings = bridge.core().get_settings().unwrap_or_default();
        if settings.player_upscale != mode {
            settings.player_upscale = mode;
            bridge.dispatch(CoreCommand::UpdateSettings(Box::new(settings)));
        }
        self.reveal_hud();
    }

    pub fn apply_stream_resolved(
        &mut self,
        media_id: MediaId,
        episode: EpisodeNumber,
        stream: ResolvedStream,
        bridge: &CoreBridge,
    ) {
        let Some(ref session) = self.session else {
            return;
        };
        if session.media_id != media_id || session.episode != episode.get() {
            return;
        }
        let settings = bridge.core().get_settings().unwrap_or_default();
        self.preferred_upscale = settings.player_upscale;

        let idx = session
            .episodes
            .numbers
            .iter()
            .position(|&n| n == episode.get());
        let opening_skip = self
            .opening_skip
            .or_else(|| {
                idx.and_then(|i| {
                    let s = session.episodes.opening_start_sec.get(i).copied().flatten()?;
                    let e = session.episodes.opening_end_sec.get(i).copied().flatten()?;
                    SkipSegment::new(s, e)
                })
            })
            .map(|seg| {
                (
                    u16::try_from(seg.start_sec).unwrap_or(u16::MAX),
                    u16::try_from(seg.end_sec).unwrap_or(u16::MAX),
                )
            });

        let req = MpvLaunchRequest {
            media_id,
            episode: episode.get(),
            title: SmolStr::from(format!("{} — Серия {}", session.title, episode.get())),
            source: MediaSource::Remote(stream.url),
            resume_sec: self
                .party_pending_directive
                .as_ref()
                .filter(|d| {
                    d.media.as_ref().is_some_and(|m| {
                        m.media_id == media_id && m.episode == episode.get()
                    })
                })
                .map_or(session.resume_sec, |d| (d.target_pos_ms / 1000) as u32),
            referer: stream.referer,
            opening_skip,
            upscale_mode: settings.player_upscale,
            auto_skip_opening: settings.auto_skip_opening,
        };
        self.last_request = Some(req.clone());
        bridge.play_in_mpv(req);
        if let Some(dir) = self.party_pending_directive.take() {
            if dir
                .media
                .as_ref()
                .is_some_and(|m| m.media_id == media_id && m.episode == episode.get())
            {
                self.party_echo_suppress_until =
                    Some(Instant::now() + Duration::from_millis(700));
                bridge.set_paused(!dir.should_play);
                bridge.set_ephemeral_speed(dir.speed_x100);
            } else {
                self.party_pending_directive = Some(dir);
            }
        }
        if self.opening_skip.is_some() || self.ending_skip.is_some() {
            bridge.set_player_skip_times(self.opening_skip, self.ending_skip);
        }
    }

    #[must_use]
    pub(super) fn prev_episode(&self) -> Option<u16> {
        let s = self.session.as_ref()?;
        let idx = s.episodes.numbers.iter().position(|&n| n == s.episode)?;
        idx.checked_sub(1)
            .and_then(|prev| s.episodes.numbers.get(prev).copied())
    }

    #[must_use]
    pub(super) fn next_episode(&self) -> Option<u16> {
        let s = self.session.as_ref()?;
        let idx = s.episodes.numbers.iter().position(|&n| n == s.episode)?;
        s.episodes.numbers.get(idx + 1).copied()
    }

    pub(super) fn switch_episode(&mut self, ep_num: u16, ctx: &mut Context, bridge: &CoreBridge) {
        if self.party_active().is_some() {
            if !self.party_can_control() {
                ctx.toast(
                    Some(Icon::Warning),
                    "Управлять воспроизведением может только хост",
                );
                return;
            }
            if let Some(ref s) = self.session {
                let target = PartyMediaTarget {
                    media_id: s.media_id,
                    mal_id: s.mal_id,
                    title: s.title.clone(),
                    episode: ep_num,
                    source: s.source,
                    translation_id: s.translation_id.clone(),
                    translation_name: s.translation_name.clone(),
                };
                self.party_echo_suppress_until = Some(Instant::now() + Duration::from_millis(600));
                bridge.dispatch(CoreCommand::WatchPartyAction(Box::new(
                    PartyPlaybackAction::SwitchMedia {
                        media: Box::new(target),
                        pos_ms: 0,
                        playing: true,
                    },
                )));
            }
        }
        self.switch_episode_local(ep_num, bridge);
    }

    pub(super) fn switch_episode_local(&mut self, ep_num: u16, bridge: &CoreBridge) {
        self.last_request = None;
        self.seek_pct = 0.0;
        self.seek_dragging = false;
        self.seek_lock_until = None;

        if let Some(ref mut s) = self.session {
            s.episode = ep_num;
            let idx = s.episodes.numbers.iter().position(|&n| n == ep_num);
            let watched = idx
                .and_then(|i| s.episodes.watched.get(i).copied())
                .unwrap_or(false);
            s.resume_sec = if watched {
                0
            } else {
                idx.and_then(|i| s.episodes.position_sec.get(i).copied())
                    .unwrap_or(0)
            };
            let meta = s.clone();
            self.open_session(&meta, bridge);
        }
    }

    pub(super) fn reveal_hud(&mut self) {
        self.hud_visible = true;
        self.hide_deadline = Some(Instant::now() + self.hud_auto_hide_delay());
    }

    fn update_hud_visibility(&mut self, ctx: &mut Context, is_playing: bool, is_paused: bool) {
        let now = Instant::now();
        if !self.pointer_initialized {
            // Capture the initial cursor position without popping up the HUD on open.
            self.last_pointer_pos = ctx.input.pointer;
            self.pointer_initialized = true;
        } else if let Some(pos) = ctx.input.pointer {
            let moved = self
                .last_pointer_pos
                .is_none_or(|prev| (pos - prev).length() > 1.5);
            if moved {
                self.last_pointer_pos = Some(pos);
                self.reveal_hud();
            }
        }

        // Reveal on user-initiated pause, never automatically on launch or playback start.
        if is_paused && !self.was_paused {
            self.reveal_hud();
        }
        self.was_playing = is_playing;
        self.was_paused = is_paused;

        if is_paused
            || self.drawer_open
            || self.party_drawer_open
            || self.settings_open
            || self.shortcuts_open
            || self.seek_dragging
            || self.volume_dragging
            || self.pointer_over_hud
        {
            self.hud_visible = true;
            self.hide_deadline = Some(now + self.hud_auto_hide_delay());
            return;
        }

        if !self.hud_visible {
            self.hide_deadline = None;
            return;
        }

        if ctx.input.pointer.is_none() && is_playing {
            let soon = now + Duration::from_millis(350);
            self.hide_deadline = Some(self.hide_deadline.map_or(soon, |d| d.min(soon)));
        }

        match self.hide_deadline {
            None => {
                self.hide_deadline = Some(now + self.hud_auto_hide_delay());
            }
            Some(deadline) if now >= deadline => {
                self.hud_visible = false;
                self.hide_deadline = None;
            }
            Some(deadline) => {
                ctx.request_repaint_after(deadline - now);
            }
        }
    }

    pub(super) fn cycle_speed(&mut self, cur_speed_x100: u16, ctx: &mut Context, bridge: &CoreBridge) {
        let idx = SPEED_STEPS
            .iter()
            .position(|&s| s == cur_speed_x100)
            .unwrap_or(0);
        let next = SPEED_STEPS[(idx + 1) % SPEED_STEPS.len()];
        self.party_set_speed(next, ctx, bridge);
    }

    pub(super) fn cycle_upscale(&mut self, bridge: &CoreBridge) {
        let modes = crate::player::available_upscale_modes();
        let active = crate::player::effective_upscale_mode(self.preferred_upscale);
        let idx = modes.iter().position(|&m| m == active).unwrap_or(0);
        let next = modes[(idx + 1) % modes.len()];
        self.preferred_upscale = next;
        bridge.set_player_upscale(next);
        let mut settings = bridge.core().get_settings().unwrap_or_default();
        if settings.player_upscale != next {
            settings.player_upscale = next;
            bridge.dispatch(CoreCommand::UpdateSettings(Box::new(settings)));
        }
    }

    pub fn show(
        &mut self,
        ctx: &mut Context,
        bridge: &CoreBridge,
        pal: ApplePalette,
    ) -> PlayerExitAction {
        let mut exit_action = PlayerExitAction::None;
        let now = Instant::now();

        let was_amd = matches!(
            self.player_state,
            PlayerState::Playing { upscale_mode: PlayerUpscaleMode::AmdVideoSr, .. }
                | PlayerState::Paused { upscale_mode: PlayerUpscaleMode::AmdVideoSr, .. }
        );
        self.player_state = bridge.latest_player_state();
        if let PlayerState::Playing {
            position_sec,
            duration_sec,
            volume,
            upscale_mode,
            ..
        }
        | PlayerState::Paused {
            position_sec,
            duration_sec,
            volume,
            upscale_mode,
            ..
        } = &self.player_state
        {
            if was_amd && self.preferred_upscale == PlayerUpscaleMode::AmdVideoSr
                && *upscale_mode == PlayerUpscaleMode::Off
            {
                ctx.toast(Some(Icon::Warning), "AMD Video SR не применён. Апскейл выключен.");
            }
            self.preferred_upscale = *upscale_mode;
            if *duration_sec > 0
                && !self.seek_dragging
                && self.seek_lock_until.is_none_or(|t| now >= t)
            {
                self.seek_pct =
                    ((*position_sec as f32 / *duration_sec as f32) * 100.0).clamp(0.0, 100.0);
            }
            if !self.volume_dragging && self.volume_lock_until.is_none_or(|t| now >= t) {
                self.volume_pct = f32::from(*volume);
                self.last_sent_volume = *volume;
            }
        }

        while let Some(buf) = ctx.take_recycled_image_buffer() {
            bridge.recycle_video_frame_buffer(buf);
        }

        if let Some(frame) = bridge.take_latest_video_frame() {
            let w = frame.width;
            let h = frame.height;
            if let Some((img_id, old_w, old_h)) = self.video_tex {
                ctx.update_image(img_id, w, h, frame.rgba);
                if old_w != w || old_h != h {
                    self.video_tex = Some((img_id, w, h));
                }
            } else {
                let new_id = ctx.add_dynamic_image(w, h, frame.rgba);
                self.video_tex = Some((new_id, w, h));
            }
        }

        let is_playing = matches!(self.player_state, PlayerState::Playing { .. });
        let is_paused = matches!(self.player_state, PlayerState::Paused { .. });
        if let Some(ref s) = self.session {
            if (is_playing || is_paused) && !s.is_theme {
                let (pos_s, dur_s) = match &self.player_state {
                    PlayerState::Playing {
                        position_sec,
                        duration_sec,
                        ..
                    }
                    | PlayerState::Paused {
                        position_sec,
                        duration_sec,
                        ..
                    } => (*position_sec, *duration_sec),
                    _ => (0, 0),
                };
                let bucket = pos_s / 15;
                let key = (is_playing, s.episode, bucket);
                if self.last_rpc_state != Some(key) {
                    self.last_rpc_state = Some(key);
                    self.discord_rpc
                        .set_activity(Some(crate::discord_rpc::PresenceActivity {
                            title: s.title.to_string(),
                            episode: s.episode,
                            is_playing,
                            position_sec: pos_s,
                            duration_sec: dur_s,
                            is_adult: false,
                        }));
                }

                // Late prefetch of the next episode (near the end or before ED) so
                // resolved URLs and standby HLS proxy segments stay fresh for auto-next.
                if is_playing && dur_s > 0 {
                    if let Some(next_ep) = self.next_episode() {
                        let near_end = dur_s.saturating_sub(pos_s) <= 90
                            || u64::from(pos_s) * 100 >= u64::from(dur_s) * 80
                            || self
                                .ending_skip
                                .is_some_and(|ed| pos_s.saturating_add(30) >= ed.start_sec);
                        if near_end && self.next_ep_prefetched_for != Some((s.media_id, next_ep)) {
                            self.next_ep_prefetched_for = Some((s.media_id, next_ep));
                            if let Ok(ep) = EpisodeNumber::try_from(next_ep) {
                                bridge.dispatch(CoreCommand::PrefetchStream {
                                    media_id: s.media_id,
                                    source: s.source,
                                    translation_id: s.translation_id.clone(),
                                    episode: ep,
                                    quality: s.quality,
                                    resume_sec: 0,
                                });
                            }
                        }
                    }
                }
            }
        }
        self.update_hud_visibility(ctx, is_playing, is_paused);
        if is_playing || is_paused {
            self.maybe_apply_preferred_tracks(bridge);
        }
        let next_ep = self.next_episode();
        if self.extra_prefs.auto_skip_ending
            && !self.ed_skipped
            && !(self.extra_prefs.auto_next_on_ending && next_ep.is_some())
        {
            if let PlayerState::Playing {
                in_ending: true,
                ending_end_sec: Some(ed_end),
                duration_sec,
                ..
            } = &self.player_state
            {
                self.ed_skipped = true;
                if let Some(next) = next_ep {
                    if *duration_sec > 0 && u32::from(*ed_end) + 20 >= *duration_sec {
                        self.switch_episode(next, ctx, bridge);
                    } else {
                        bridge.seek_to(u32::from(*ed_end));
                    }
                } else {
                    bridge.seek_to(u32::from(*ed_end));
                }
            }
        }

        let cur_speed_x100 = match &self.player_state {
            PlayerState::Playing { speed_x100, .. }
            | PlayerState::Paused { speed_x100, .. } => *speed_x100,
            _ => 100,
        };

        let mut switched_ep_by_key = false;
        if ctx.input.take_key(Key::Escape) {
            if self.shortcuts_open {
                self.shortcuts_open = false;
                self.reveal_hud();
            } else if self.settings_open {
                self.settings_open = false;
                self.reveal_hud();
            } else if self.party_drawer_open {
                self.party_drawer_open = false;
                self.reveal_hud();
            } else if self.drawer_open {
                self.drawer_open = false;
                self.reveal_hud();
            } else if self.fullscreen {
                self.toggle_fullscreen(ctx);
                self.reveal_hud();
            } else {
                self.exit_fullscreen_if_active(ctx);
                bridge.stop_player();
                self.release_video_texture(ctx);
                exit_action = PlayerExitAction::Back;
            }
        } else if !self.drawer_open && !self.party_drawer_open {
            let shift = ctx.input.modifiers.shift;
            if ctx.input.take_key(Key::Char('f'))
                || ctx.input.take_key(Key::Char('а'))
                || ctx.input.take_key(Key::F11)
            {
                self.toggle_fullscreen(ctx);
                self.reveal_hud();
            } else if ctx.input.take_key(Key::Char('?'))
                || ctx.input.take_key(Key::Char('/'))
                || ctx.input.take_key(Key::Char('h'))
                || ctx.input.take_key(Key::Char('р'))
            {
                self.shortcuts_open = !self.shortcuts_open;
                if self.shortcuts_open {
                    self.settings_open = false;
                    self.drawer_open = false;
                    self.party_drawer_open = false;
                }
                self.reveal_hud();
            } else if ctx.input.take_key(Key::Space)
                || ctx.input.take_key(Key::Char('k'))
                || ctx.input.take_key(Key::Char('л'))
            {
                self.party_toggle_pause(ctx, bridge);
                self.reveal_hud();
            } else if ctx.input.take_key(Key::Left) {
                self.party_seek_relative(if shift { -85 } else { -5 }, ctx, bridge);
                self.reveal_hud();
            } else if ctx.input.take_key(Key::Right) {
                self.party_seek_relative(if shift { 85 } else { 5 }, ctx, bridge);
                self.reveal_hud();
            } else if ctx.input.take_key(Key::Char('j')) || ctx.input.take_key(Key::Char('о')) {
                self.party_seek_relative(-10, ctx, bridge);
                self.reveal_hud();
            } else if ctx.input.take_key(Key::Char('l')) || ctx.input.take_key(Key::Char('д')) {
                self.party_seek_relative(10, ctx, bridge);
                self.reveal_hud();
            } else if ctx.input.take_key(Key::Up) {
                let v = (self.volume_pct.round() as u8).saturating_add(5).min(100);
                self.volume_pct = f32::from(v);
                self.last_sent_volume = v;
                self.volume_lock_until = Some(now + Duration::from_millis(500));
                bridge.set_volume(v);
                self.reveal_hud();
            } else if ctx.input.take_key(Key::Down) {
                let v = (self.volume_pct.round() as u8).saturating_sub(5);
                self.volume_pct = f32::from(v);
                self.last_sent_volume = v;
                self.volume_lock_until = Some(now + Duration::from_millis(500));
                bridge.set_volume(v);
                self.reveal_hud();
            } else if ctx.input.take_key(Key::Char('m')) || ctx.input.take_key(Key::Char('ь')) {
                bridge.toggle_mute();
                self.reveal_hud();
            } else if ctx.input.take_key(Key::PageDown)
                || ctx.input.take_key(Key::Char('n'))
                || ctx.input.take_key(Key::Char('т'))
            {
                if let Some(next) = self.next_episode() {
                    switched_ep_by_key = true;
                    self.switch_episode(next, ctx, bridge);
                }
            } else if ctx.input.take_key(Key::PageUp)
                || ctx.input.take_key(Key::Char('p'))
                || ctx.input.take_key(Key::Char('з'))
            {
                if let Some(prev) = self.prev_episode() {
                    switched_ep_by_key = true;
                    self.switch_episode(prev, ctx, bridge);
                }
            }
        }

        let screen = ctx.screen;
        let next_ep = self.next_episode();
        let is_finished = matches!(self.player_state, PlayerState::Finished { .. });
        if is_finished && !self.was_finished {
            self.was_finished = true;
            if self.preferred_auto_next && next_ep.is_some() {
                self.auto_next_deadline = Some(now + AUTO_NEXT_DELAY);
                self.auto_next_cancelled = false;
            }
        } else if !is_finished {
            self.was_finished = false;
            self.auto_next_deadline = None;
        }
        let is_error = matches!(self.player_state, PlayerState::Error(_));
        let fallback_tr = if is_error {
            self.fallback_translation()
        } else {
            None
        };
        let mut auto_fallback_now = None;
        if is_error && self.adv_prefs.auto_fallback_source && !self.auto_fallback_used {
            if let Some((fb_src, fb_id, fb_name)) = fallback_tr.clone() {
                self.auto_fallback_used = true;
                auto_fallback_now = Some((fb_src, fb_id, fb_name));
            }
        }
        let in_ending_now = matches!(
            self.player_state,
            PlayerState::Playing { in_ending: true, .. }
                | PlayerState::Paused { in_ending: true, .. }
        );
        let mut stage_next_ep = None;
        let mut ed_auto_next_banner: Option<(u16, u64, bool)> = None;
        if !switched_ep_by_key && exit_action == PlayerExitAction::None {
            match self.ed_auto_next.tick(
                now,
                self.extra_prefs.auto_next_on_ending,
                in_ending_now,
                is_playing,
                is_paused,
                next_ep.is_some(),
            ) {
                EdAutoNextTick::Idle => {}
                EdAutoNextTick::Countdown { secs_left, running } => {
                    ed_auto_next_banner = next_ep.map(|ep| (ep, secs_left, running));
                    if running {
                        ctx.request_repaint_after(Duration::from_millis(200));
                    }
                }
                EdAutoNextTick::Trigger => {
                    stage_next_ep = next_ep;
                }
            }
        }
        let mut switch_fallback = None;
        let mut open_related_id: Option<MediaId> = None;
        let sequel_target: Option<(MediaId, SmolStr)> = if next_ep.is_none() {
            self.session.as_ref().and_then(|s| {
                s.related
                    .iter()
                    .find(|r| r.relation.as_str() == "SEQUEL")
                    .map(|r| {
                        let t = r
                            .russian_title
                            .clone()
                            .filter(|x| !x.trim().is_empty())
                            .unwrap_or_else(|| r.title.clone());
                        (r.id, t)
                    })
            })
        } else {
            None
        };
        let mut auto_next_secs_left: Option<u64> = None;
        if is_finished && !self.auto_next_cancelled {
            if let Some(deadline) = self.auto_next_deadline {
                if now >= deadline {
                    self.auto_next_deadline = None;
                    stage_next_ep = next_ep;
                } else {
                    let rem = deadline - now;
                    auto_next_secs_left = Some(rem.as_secs() + 1);
                    ctx.request_repaint_after(Duration::from_millis(200));
                }
            }
        }

        let is_buffering = matches!(
            self.player_state,
            PlayerState::Playing {
                buffering: true,
                ..
            } | PlayerState::Paused {
                buffering: true,
                ..
            }
        );

        // Watch Party buffering reporter & drift correction.
        if let Some(party_snap) = self.party.clone().filter(|p| p.active) {
            if is_buffering != self.party_was_buffering {
                self.party_was_buffering = is_buffering;
                bridge.dispatch(CoreCommand::WatchPartyBuffering(is_buffering));
            }
            let suppressed = self.party_echo_suppress_until.is_some_and(|t| now < t);
            let due = self
                .party_last_drift_check
                .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(1500));
            if due
                && !suppressed
                && !self.seek_dragging
                && !is_buffering
                && party_snap.state == aniwatch_types::PartyConnectionState::Connected
                && party_snap.playback.playing
                && party_snap.playback.waiting_for_peer.is_none()
                && is_playing
            {
                self.party_last_drift_check = Some(now);
                let room_now = (aniwatch_types::now_unix_ms() as i64)
                    .saturating_add(party_snap.clock_offset_ms);
                let expected = party_snap.playback.expected_position_ms(room_now);
                let (local_ms, _, _) = self.current_playback_tuple();
                let drift = local_ms as i64 - expected as i64;
                let nominal = party_snap.playback.speed_x100.clamp(25, 300);
                if drift.abs() < 350 {
                    if self.party_drift_nudged {
                        bridge.set_ephemeral_speed(nominal);
                        self.party_drift_nudged = false;
                    }
                } else if drift.abs() <= 2000 {
                    let nudge = if drift > 0 {
                        (nominal.saturating_sub(5)).max(50)
                    } else {
                        (nominal.saturating_add(5)).min(250)
                    };
                    bridge.set_ephemeral_speed(nudge);
                    self.party_drift_nudged = true;
                } else {
                    self.party_echo_suppress_until = Some(now + Duration::from_millis(600));
                    bridge.seek_to_ms(expected);
                    bridge.set_ephemeral_speed(nominal);
                    self.party_drift_nudged = false;
                }
            }
        }

        let party_waiting_text = self
            .party
            .as_ref()
            .filter(|p| p.active)
            .and_then(|p| p.playback.waiting_for_peer.as_ref())
            .map(|name| format!("Ожидание буферизации: {name}…"));

        region(ctx, "player-stage", screen, |ui| {
            let stage_rect = ui.available();
            let resp = ui.interact(Id::new("player-canvas"), stage_rect, Sense::Click);
            let mut stage_toggle_pause = false;
            if resp.clicked() {
                if self.drawer_open
                    || self.party_drawer_open
                    || self.settings_open
                    || self.shortcuts_open
                {
                    self.drawer_open = false;
                    self.party_drawer_open = false;
                    self.settings_open = false;
                    self.shortcuts_open = false;
                } else {
                    stage_toggle_pause = true;
                    if ui.ctx.input.double_clicked {
                        self.toggle_fullscreen(ui.ctx);
                    }
                }
                self.reveal_hud();
            }
            if stage_toggle_pause {
                self.party_toggle_pause(ui.ctx, bridge);
            }
            if !self.drawer_open && resp.hovered && ui.ctx.input.scroll.y.abs() > 0.1 {
                let delta = if ui.ctx.input.scroll.y > 0.0 { 5i16 } else { -5i16 };
                let v = (i16::from(self.volume_pct.round() as u8) + delta).clamp(0, 100) as u8;
                self.volume_pct = f32::from(v);
                self.last_sent_volume = v;
                self.volume_lock_until = Some(now + Duration::from_millis(500));
                bridge.set_volume(v);
                self.reveal_hud();
            }

            let (overlay_msg, show_spinner) = if self.video_tex.is_none() {
                match &self.player_state {
                    PlayerState::Launching | PlayerState::Idle => (Some("Запуск плеера…"), true),
                    PlayerState::Error(err) => (Some(err.as_str()), false),
                    PlayerState::Finished { .. } => (Some("Серия завершена"), false),
                    #[cfg(not(feature = "embedded-mpv"))]
                    PlayerState::Playing { .. } | PlayerState::Paused { .. } => {
                        (Some("Воспроизведение во внешнем окне mpv"), false)
                    }
                    #[cfg(feature = "embedded-mpv")]
                    PlayerState::Playing { .. } | PlayerState::Paused { .. } => {
                        (Some("Буферизация видео…"), true)
                    }
                }
            } else if let Some(ref wait_msg) = party_waiting_text {
                (Some(wait_msg.as_str()), true)
            } else if is_buffering {
                (Some("Буферизация…"), true)
            } else {
                (None, false)
            };
            let msg_layout = overlay_msg.map(|m| ui.layout_text(m, &AppleType::tagline()));

            {
                let mut p = ui.painter();
                p.fill(stage_rect.expand(64.0), 0.0, pal.void_black);
                if let Some((img_id, iw, ih)) = self.video_tex {
                    let dst = contain_rect(iw, ih, stage_rect);
                    p.image(dst, 0.0, img_id, rect(0.0, 0.0, 1.0, 1.0), Color::WHITE);
                }
                if !show_spinner {
                    if let Some(ref layout) = msg_layout {
                        let offset = if is_finished && next_ep.is_some() {
                            vec2(0.0, -28.0)
                        } else {
                            Vec2::ZERO
                        };
                        p.text_centered(
                            stage_rect.translate(offset),
                            layout,
                            Color::white(0.80),
                            1.0,
                        );
                    }
                }
            }

            if show_spinner {
                if let Some(msg) = overlay_msg {
                    let text_w = msg_layout.as_ref().map_or(140.0, |l| l.size.x);
                    let pill_w = (text_w + 56.0).clamp(160.0, 320.0);
                    let pill_rect =
                        Rect::from_center_size(stage_rect.center(), vec2(pill_w, 42.0));
                    {
                        let mut p = ui.painter();
                        p.fill(pill_rect, Corner::Capsule, Color::black(0.68));
                        p.stroke(pill_rect, Corner::Capsule, 1.0, Color::white(0.14));
                    }
                    ui.in_rect("player-buffering-pill", pill_rect, |ui| {
                        ui.padded(vec2(16.0, 10.0), |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing = 10.0;
                                ui.spinner();
                                ui.styled_text(msg, AppleType::body_strong(), Color::white(0.92));
                            });
                        });
                    });
                }
            }

            if let Some((fb_src, fb_id, fb_name)) = fallback_tr.clone() {
                let btn_rect = Rect::from_center_size(
                    stage_rect.center() + vec2(0.0, 34.0),
                    vec2(260.0, 40.0),
                );
                let label = format!("Попробовать {fb_name}");
                ui.in_rect("player-fallback-tr", btn_rect, |ui| {
                    if ui.add(Button::new(&label).prominent()).clicked() {
                        switch_fallback = Some((fb_src, fb_id));
                    }
                });
            }

            if is_finished {
                if let Some(next) = next_ep {
                    let row_w = if auto_next_secs_left.is_some() {
                        344.0
                    } else {
                        216.0
                    };
                    let btn_rect = Rect::from_center_size(
                        stage_rect.center() + vec2(0.0, 26.0),
                        vec2(row_w, 42.0),
                    );
                    let label = match auto_next_secs_left {
                        Some(secs) => format!("Следующая серия ({secs} с)"),
                        None => "Следующая серия".to_owned(),
                    };
                    ui.in_rect("player-next-finished", btn_rect, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing = 8.0;
                            if ui
                                .add(Button::new(&label).icon(Icon::Forward).prominent())
                                .clicked()
                            {
                                stage_next_ep = Some(next);
                            }
                            if auto_next_secs_left.is_some()
                                && ui.add(Button::new("Отмена")).clicked()
                            {
                                self.auto_next_cancelled = true;
                                self.auto_next_deadline = None;
                            }
                        });
                    });
                } else if let Some((seq_id, ref seq_title)) = sequel_target {
                    let short = crate::theme::truncate_text(seq_title.as_str(), 32);
                    let label = format!("Следующий сезон: {short}");
                    let btn_rect = Rect::from_center_size(
                        stage_rect.center() + vec2(0.0, 26.0),
                        vec2(320.0, 42.0),
                    );
                    ui.in_rect("player-sequel-finished", btn_rect, |ui| {
                        if ui
                            .add(Button::new(&label).icon(Icon::Forward).prominent())
                            .clicked()
                        {
                            open_related_id = Some(seq_id);
                        }
                    });
                }
            }
        });

        if let Some((src, tr_id, fb_name)) = auto_fallback_now {
            ctx.toast(
                Some(Icon::Warning),
                format!("Ошибка источника — переключение на {fb_name}"),
            );
            self.switch_translation(src, tr_id, bridge);
        } else if let Some((src, tr_id)) = switch_fallback {
            self.switch_translation(src, tr_id, bridge);
        } else if let Some(ep) = stage_next_ep {
            ed_auto_next_banner = None;
            self.switch_episode(ep, ctx, bridge);
        }

        let hud_alpha = ctx.animate_bool(
            Id::new("player-hud-alpha"),
            self.hud_visible,
            Tuning::new(0.18, 1.0),
        );
        let hud_action = controls::draw_player_hud(
            self,
            ctx,
            bridge,
            pal,
            hud_alpha,
            ed_auto_next_banner.is_some(),
        );
        if hud_action.go_back {
            self.discord_rpc.set_activity(None);
            self.last_rpc_state = None;
            self.exit_fullscreen_if_active(ctx);
            bridge.stop_player();
            self.release_video_texture(ctx);
            exit_action = PlayerExitAction::Back;
        } else if let Some(ep) = hud_action.switch_episode {
            self.switch_episode(ep, ctx, bridge);
        } else if hud_action.toggle_fullscreen {
            self.toggle_fullscreen(ctx);
            self.reveal_hud();
        } else if let Some((next, secs_left, running)) = ed_auto_next_banner {
            let (switch_now, cancel_now) = controls::draw_ed_auto_next_pill(
                self,
                ctx,
                pal,
                hud_alpha,
                next,
                secs_left,
                running,
            );
            if switch_now {
                self.switch_episode(next, ctx, bridge);
            } else if cancel_now {
                self.ed_auto_next.cancel();
                self.reveal_hud();
            }
        }

        if self.drawer_open {
            let (picked_ep, picked_rel) = drawer::draw_episodes_drawer(self, ctx, bridge, pal);
            if let Some(ep) = picked_ep {
                self.switch_episode(ep, ctx, bridge);
                self.drawer_open = false;
            } else if let Some(rel_id) = picked_rel {
                open_related_id = Some(rel_id);
            }
        }
        if self.party_drawer_open {
            let party_rect = party_drawer::draw_party_drawer(self, ctx, bridge, pal);
            if ctx.input.pointer.is_some_and(|p| party_rect.contains(p)) {
                self.pointer_over_hud = true;
            }
        }
        if let Some(rel_id) = open_related_id {
            self.discord_rpc.set_activity(None);
            self.last_rpc_state = None;
            self.drawer_open = false;
            self.exit_fullscreen_if_active(ctx);
            bridge.stop_player();
            self.release_video_texture(ctx);
            exit_action = PlayerExitAction::OpenRelated(rel_id);
        }
        if self.settings_open {
            let pop_rect = drawer::draw_settings_popover(self, ctx, bridge, pal, cur_speed_x100);
            if ctx.input.pointer.is_some_and(|p| pop_rect.contains(p)) {
                self.pointer_over_hud = true;
            }
        }
        if self.shortcuts_open {
            let sc_rect = drawer::draw_shortcuts_overlay(self, ctx, pal);
            if ctx.input.pointer.is_some_and(|p| sc_rect.contains(p)) {
                self.pointer_over_hud = true;
            }
        }

        exit_action
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use aniwatch_types::soa::EpisodeTable;
    use aniwatch_types::video::{VideoQuality, VideoSourceKind};
    use aniwatch_types::{MediaId, PlayerUpscaleMode};
    use rust_glass::input::Event;
    use rust_glass::prelude::{Context, vec2};
    use smol_str::SmolStr;

    use super::{AUTO_HIDE_DELAY, PlayerSessionMeta, PlayerView};
    use crate::player::PlayerState;

    fn sample_view_with_episodes(nums: &[u16], cur: u16) -> PlayerView {
        let mut episodes = EpisodeTable::new();
        for &n in nums {
            episodes.push(
                n,
                SmolStr::from(format!("Ep {n}")),
                None,
                None,
                None,
                None,
                None,
                false,
                0,
                1400,
            );
        }
        PlayerView {
            session: Some(PlayerSessionMeta {
                media_id: MediaId::new(NonZeroU32::new(1).unwrap()),
                mal_id: None,
                title: SmolStr::new_static("Test"),
                source: VideoSourceKind::Aniliberty,
                translation_id: SmolStr::new_static("1"),
                translation_name: SmolStr::new_static("AniLiberty"),
                translations: Vec::new(),
                quality: VideoQuality::Q1080,
                episode: cur,
                episodes,
                resume_sec: 0,
                is_theme: false,
                related: Vec::new(),
            }),
            last_request: None,
            player_state: PlayerState::Idle,
            preferred_upscale: PlayerUpscaleMode::Off,
            preferred_auto_next: true,
            preferred_auto_skip: false,
            extra_prefs: aniwatch_store::StoredPlayerExtraPrefs::default(),
            adv_prefs: aniwatch_store::StoredPlayerAdvancedPrefs::default(),
            auto_fallback_used: false,
            discord_rpc: crate::discord_rpc::DiscordRpc::new(),
            last_rpc_state: None,
            tracks_auto_applied: false,
            ed_skipped: false,
            opening_skip: None,
            ending_skip: None,
            hud_visible: false,
            pointer_initialized: false,
            last_pointer_pos: None,
            hide_deadline: None,
            was_playing: false,
            was_paused: false,
            pointer_over_hud: false,
            drawer_open: false,
            party_drawer_open: false,
            settings_open: false,
            shortcuts_open: false,
            fullscreen: false,
            party: None,
            party_nick_input: String::new(),
            party_join_input: String::new(),
            party_chat_input: String::new(),
            party_host_only_draft: false,
            party_unread_count: 0,
            party_last_seen_msg_id: 0,
            party_echo_suppress_until: None,
            party_last_drift_check: None,
            party_drift_nudged: false,
            party_was_buffering: false,
            party_pending_directive: None,
            party_auto_copied_url: None,
            pending_translation_switch: None,
            auto_next_deadline: None,
            auto_next_cancelled: false,
            ed_auto_next: super::EdAutoNextState::default(),
            was_finished: false,
            next_ep_prefetched_for: None,
            ep_query: String::new(),
            ep_block: 0,
            ep_reverse: false,
            seek_pct: 0.0,
            seek_dragging: false,
            seek_lock_until: None,
            volume_pct: 100.0,
            volume_dragging: false,
            volume_lock_until: None,
            last_sent_volume: 100,
            video_tex: None,
        }
    }

    #[test]
    fn prev_and_next_episode_respect_bounds() {
        let v_first = sample_view_with_episodes(&[1, 2, 3], 1);
        assert_eq!(v_first.prev_episode(), None);
        assert_eq!(v_first.next_episode(), Some(2));

        let v_mid = sample_view_with_episodes(&[1, 2, 3], 2);
        assert_eq!(v_mid.prev_episode(), Some(1));
        assert_eq!(v_mid.next_episode(), Some(3));

        let v_last = sample_view_with_episodes(&[1, 2, 3], 3);
        assert_eq!(v_last.prev_episode(), Some(2));
        assert_eq!(v_last.next_episode(), None);
    }

    #[test]
    fn hud_starts_hidden_reveals_on_move_or_pause_and_respects_hover() {
        let mut view = sample_view_with_episodes(&[1, 2], 1);
        assert!(!view.hud_visible);

        // Initial stationary cursor on frame 1 must NOT reveal the HUD.
        let mut ctx = Context::new();
        ctx.begin_frame(
            vec2(1280.0, 720.0),
            1.0,
            0.016,
            &[Event::PointerMoved(vec2(500.0, 300.0))],
        );
        view.update_hud_visibility(&mut ctx, false, false);
        assert!(!view.hud_visible);

        // Starting playback must NOT pop up the HUD either.
        view.update_hud_visibility(&mut ctx, true, false);
        assert!(!view.hud_visible);

        // Subsequent pointer movement reveals the HUD and arms auto-hide.
        ctx.begin_frame(
            vec2(1280.0, 720.0),
            1.0,
            0.016,
            &[Event::PointerMoved(vec2(540.0, 300.0))],
        );
        view.update_hud_visibility(&mut ctx, true, false);
        assert!(view.hud_visible);
        assert!(view.hide_deadline.is_some());

        view.pointer_over_hud = true;
        view.hide_deadline = Some(std::time::Instant::now() - AUTO_HIDE_DELAY);
        view.update_hud_visibility(&mut ctx, true, false);
        assert!(view.hud_visible);

        view.pointer_over_hud = false;
        view.hide_deadline = Some(std::time::Instant::now() - std::time::Duration::from_millis(10));
        view.update_hud_visibility(&mut ctx, true, false);
        assert!(!view.hud_visible);

        // Pausing reveals HUD again
        view.update_hud_visibility(&mut ctx, false, true);
        assert!(view.hud_visible);
    }

    #[test]
    fn headless_hud_scrubber_and_back_button_respond_to_clicks() {
        use crate::runtime::CoreBridge;
        use crate::theme::ApplePalette;
        use aniwatch_types::ThemeSkin;
        use rust_glass::App;
        use rust_glass::headless::Headless;

        struct HudApp {
            view: PlayerView,
            bridge: CoreBridge,
            pal: ApplePalette,
            back_requested: bool,
        }
        impl App for HudApp {
            fn update(&mut self, ctx: &mut Context, _info: &rust_glass::FrameInfo) {
                let action = super::controls::draw_player_hud(
                    &mut self.view,
                    ctx,
                    &self.bridge,
                    self.pal,
                    1.0,
                    false,
                );
                self.back_requested |= action.go_back;
            }
        }

        let tmp_dir = std::env::temp_dir().join(format!(
            "aniwatch_player_hud_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
        let bridge = CoreBridge::start_for_test(&tmp_dir).expect("start test bridge");

        let mut view = sample_view_with_episodes(&[1, 2], 1);
        view.hud_visible = true;
        view.player_state = PlayerState::Playing {
            title: SmolStr::new_static("Test — Серия 1"),
            episode: 1,
            position_sec: 100,
            position_ms: 100_000,
            duration_sec: 1000,
            buffered_sec: 300,
            buffering: false,
            volume: 100,
            muted: false,
            speed_x100: 100,
            upscale_mode: PlayerUpscaleMode::Off,
            in_opening: false,
            opening_end_sec: None,
            in_ending: false,
            ending_end_sec: None,
            is_offline: false,
        };
        let mut app = HudApp {
            back_requested: false,
            view,
            bridge,
            pal: ApplePalette::for_skin(ThemeSkin::Amoled),
        };

        let mut h = Headless::new(1280, 720, 1.0).expect("headless");
        h.step(&mut app, 1.0 / 60.0, &[]);

        // Click timeline scrubber at 50% width: pad_x=24, inner_w=1232 -> mid x=640, y=720-104+30=646
        let scrub_pos = vec2(640.0, 646.0);
        h.step(&mut app, 1.0 / 60.0, &[Event::PointerMoved(scrub_pos)]);
        h.step(&mut app, 1.0 / 60.0, &[Event::PointerDown]);
        h.step(&mut app, 1.0 / 60.0, &[Event::PointerUp]);

        assert!(
            (app.view.seek_pct - 50.0).abs() < 1.0,
            "expected seek_pct ~50.0 after scrubber click, got {}",
            app.view.seek_pct
        );
        assert!(
            app.view.seek_lock_until.is_some(),
            "expected seek_lock_until to be armed after scrubber click"
        );

        assert!(!app.back_requested);
        h.step(&mut app, 1.0 / 60.0, &[Event::PointerMoved(vec2(66.0, 33.0))]);
        h.step(&mut app, 1.0 / 60.0, &[Event::PointerDown]);
        h.step(&mut app, 1.0 / 60.0, &[Event::PointerUp]);
        assert!(app.back_requested);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn ed_auto_next_counts_down_pauses_cancels_and_resets() {
        use super::{ED_AUTO_NEXT_DELAY, EdAutoNextState, EdAutoNextTick};
        use std::time::{Duration, Instant};

        let t0 = Instant::now();
        let mut st = EdAutoNextState::default();

        // Disabled or missing next episode never arms.
        assert_eq!(st.tick(t0, false, true, true, false, true), EdAutoNextTick::Idle);
        assert_eq!(st.tick(t0, true, true, true, false, false), EdAutoNextTick::Idle);
        assert_eq!(st.tick(t0, true, false, true, false, true), EdAutoNextTick::Idle);

        // Arms 5s countdown on entering ED while playing.
        assert_eq!(
            st.tick(t0, true, true, true, false, true),
            EdAutoNextTick::Countdown {
                secs_left: 5,
                running: true,
            }
        );
        assert_eq!(
            st.tick(t0 + Duration::from_millis(2100), true, true, true, false, true),
            EdAutoNextTick::Countdown {
                secs_left: 3,
                running: true,
            }
        );

        // Pausing freezes remaining time (~2.9s left).
        assert_eq!(
            st.tick(t0 + Duration::from_millis(2100), true, true, false, true, true),
            EdAutoNextTick::Countdown {
                secs_left: 3,
                running: false,
            }
        );
        assert_eq!(
            st.tick(t0 + Duration::from_secs(30), true, true, false, true, true),
            EdAutoNextTick::Countdown {
                secs_left: 3,
                running: false,
            }
        );

        // Resuming continues from frozen ~2.9s and triggers at expiry.
        let t_resume = t0 + Duration::from_secs(30);
        assert_eq!(
            st.tick(t_resume, true, true, true, false, true),
            EdAutoNextTick::Countdown {
                secs_left: 3,
                running: true,
            }
        );
        assert_eq!(
            st.tick(t_resume + Duration::from_millis(2900), true, true, true, false, true),
            EdAutoNextTick::Trigger
        );

        // Seeking out of ED clears an active countdown without triggering.
        assert_eq!(
            st.tick(t_resume + Duration::from_secs(4), true, true, true, false, true),
            EdAutoNextTick::Countdown {
                secs_left: 5,
                running: true,
            }
        );
        assert_eq!(
            st.tick(t_resume + Duration::from_secs(5), true, false, true, false, true),
            EdAutoNextTick::Idle
        );
        assert_eq!(
            st.tick(t_resume + Duration::from_secs(12), true, true, true, false, true),
            EdAutoNextTick::Countdown {
                secs_left: 5,
                running: true,
            }
        );

        // Cancel suppresses re-arming until reset for the next episode.
        st.cancel();
        assert_eq!(
            st.tick(t_resume + Duration::from_secs(13), true, true, true, false, true),
            EdAutoNextTick::Idle
        );
        st.reset();
        assert_eq!(
            st.tick(t_resume + Duration::from_secs(14), true, true, true, false, true),
            EdAutoNextTick::Countdown {
                secs_left: 5,
                running: true,
            }
        );
        assert_eq!(
            st.tick(
                t_resume + Duration::from_secs(14) + ED_AUTO_NEXT_DELAY,
                true,
                true,
                true,
                false,
                true,
            ),
            EdAutoNextTick::Trigger
        );
    }
}