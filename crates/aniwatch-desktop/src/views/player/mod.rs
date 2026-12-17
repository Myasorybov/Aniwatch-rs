use std::time::{Duration, Instant};

use aniwatch_core::CoreCommand;
use aniwatch_types::soa::EpisodeTable;
use aniwatch_types::video::{ResolvedStream, VideoQuality, VideoSourceKind};
use aniwatch_types::{EpisodeNumber, MediaDetail, MediaId, PlayerUpscaleMode};
use rust_glass::animation::Tuning;
use rust_glass::input::Key;
use rust_glass::prelude::*;
use smol_str::SmolStr;

use crate::player::{MediaSource, MpvLaunchRequest, PlayerState};
use crate::runtime::CoreBridge;
use crate::theme::{ApplePalette, AppleType, contain_rect};

mod controls;
mod drawer;

const SPEED_STEPS: [u16; 5] = [100, 125, 150, 200, 75];
const AUTO_HIDE_DELAY: Duration = Duration::from_millis(2500);

#[derive(Clone, Debug)]
pub struct PlayerSessionMeta {
    pub media_id: MediaId,
    pub title: SmolStr,
    pub source: VideoSourceKind,
    pub translation_id: SmolStr,
    pub translation_name: SmolStr,
    pub quality: VideoQuality,
    pub episode: u16,
    pub episodes: EpisodeTable,
    pub resume_sec: u32,
}

pub struct PlayerView {
    pub(super) session: Option<PlayerSessionMeta>,
    pub(super) last_request: Option<MpvLaunchRequest>,
    pub(super) player_state: PlayerState,
    pub(super) preferred_upscale: PlayerUpscaleMode,

    pub(super) hud_visible: bool,
    pub(super) last_pointer_pos: Option<Vec2>,
    pub(super) hide_deadline: Option<Instant>,
    pub(super) was_playing: bool,
    pub(super) pointer_over_hud: bool,

    pub(super) drawer_open: bool,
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
        let initial_upscale = bridge
            .core()
            .get_settings()
            .unwrap_or_default()
            .player_upscale;
        let initial_vol = bridge
            .core()
            .get_player_state_prefs()
            .unwrap_or_default()
            .volume
            .min(100);
        Self {
            session: None,
            last_request: None,
            player_state: bridge.latest_player_state(),
            preferred_upscale: initial_upscale,
            hud_visible: true,
            last_pointer_pos: None,
            hide_deadline: None,
            was_playing: false,
            pointer_over_hud: false,
            drawer_open: false,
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
        self.session = Some(PlayerSessionMeta {
            media_id: detail.card.id,
            title: detail
                .russian_title
                .clone()
                .unwrap_or_else(|| detail.card.title.clone()),
            source: VideoSourceKind::Aniliberty,
            translation_id: SmolStr::new_static("preview"),
            translation_name: SmolStr::new_static("AniLiberty"),
            quality: VideoQuality::Q1080,
            episode: episodes.numbers.first().copied().unwrap_or(1),
            episodes,
            resume_sec: 0,
        });
        self.drawer_open = false;
        self.reveal_hud();
    }

    pub fn set_preferred_upscale(&mut self, mode: PlayerUpscaleMode) {
        self.preferred_upscale = mode;
    }

    pub fn release_video_texture(&mut self, ctx: &mut Context) {
        if let Some((old_id, _, _)) = self.video_tex.take() {
            ctx.remove_image(old_id);
        }
    }

    pub fn open_session(&mut self, meta: &PlayerSessionMeta, bridge: &CoreBridge) {
        if !matches!(self.player_state, PlayerState::Idle) {
            bridge.stop_player();
        }
        self.session = Some(meta.clone());
        self.drawer_open = false;
        self.ep_query.clear();
        self.ep_block = 0;
        self.seek_pct = 0.0;
        self.seek_dragging = false;
        self.seek_lock_until = None;
        self.was_playing = false;
        self.reveal_hud();

        if let Ok(ep) = EpisodeNumber::try_from(meta.episode) {
            bridge.dispatch(CoreCommand::ResolveStream {
                media_id: meta.media_id,
                source: meta.source,
                translation_id: meta.translation_id.clone(),
                episode: ep,
                quality: meta.quality,
            });
        }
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
        self.drawer_open = false;
        self.seek_pct = 0.0;
        self.seek_dragging = false;
        self.seek_lock_until = None;
        self.was_playing = false;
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
        let opening_skip = idx.and_then(|i| {
            let s = session.episodes.opening_start_sec.get(i).copied().flatten()?;
            let e = session.episodes.opening_end_sec.get(i).copied().flatten()?;
            (e > s).then_some((
                u16::try_from(s).unwrap_or(u16::MAX),
                u16::try_from(e).unwrap_or(u16::MAX),
            ))
        });

        let req = MpvLaunchRequest {
            media_id,
            episode: episode.get(),
            title: SmolStr::from(format!("{} — Серия {}", session.title, episode.get())),
            source: MediaSource::Remote(stream.url),
            resume_sec: session.resume_sec,
            referer: stream.referer,
            opening_skip,
            upscale_mode: settings.player_upscale,
            auto_skip_opening: settings.auto_skip_opening,
        };
        self.last_request = Some(req.clone());
        bridge.play_in_mpv(req);

        // Pre-resolve the next episode's stream URL in the background for instant episode switching.
        if let Some(next_ep) = self.next_episode() {
            if let Ok(ep) = EpisodeNumber::try_from(next_ep) {
                if let Some(ref s) = self.session {
                    bridge.dispatch(CoreCommand::PrefetchStream {
                        media_id: s.media_id,
                        source: s.source,
                        translation_id: s.translation_id.clone(),
                        episode: ep,
                        quality: s.quality,
                    });
                }
            }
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
        bridge.stop_player();
        self.release_video_texture(ctx);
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
        self.hide_deadline = Some(Instant::now() + AUTO_HIDE_DELAY);
    }

    fn update_hud_visibility(&mut self, ctx: &mut Context, is_playing: bool) {
        let now = Instant::now();
        if let Some(pos) = ctx.input.pointer {
            let moved = self
                .last_pointer_pos
                .is_none_or(|prev| (pos - prev).length() > 1.5);
            if moved {
                self.last_pointer_pos = Some(pos);
                self.reveal_hud();
            }
        }

        if is_playing && !self.was_playing {
            self.reveal_hud();
        }
        self.was_playing = is_playing;

        if ctx.input.pointer.is_none()
            && is_playing
            && !self.drawer_open
            && !self.seek_dragging
            && !self.volume_dragging
        {
            let soon = now + Duration::from_millis(350);
            self.hide_deadline = Some(self.hide_deadline.map_or(soon, |d| d.min(soon)));
        }

        if !is_playing
            || self.drawer_open
            || self.seek_dragging
            || self.volume_dragging
            || self.pointer_over_hud
        {
            self.hud_visible = true;
            self.hide_deadline = Some(now + AUTO_HIDE_DELAY);
            return;
        }

        match self.hide_deadline {
            None => {
                self.hide_deadline = Some(now + AUTO_HIDE_DELAY);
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

    pub(super) fn cycle_speed(&self, cur_speed_x100: u16, bridge: &CoreBridge) {
        let idx = SPEED_STEPS
            .iter()
            .position(|&s| s == cur_speed_x100)
            .unwrap_or(0);
        let next = SPEED_STEPS[(idx + 1) % SPEED_STEPS.len()];
        bridge.set_speed(next);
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

    pub fn show(&mut self, ctx: &mut Context, bridge: &CoreBridge, pal: ApplePalette) -> bool {
        let mut go_back = false;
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
        self.update_hud_visibility(ctx, is_playing);

        if ctx.input.take_key(Key::Escape) {
            if self.drawer_open {
                self.drawer_open = false;
                self.reveal_hud();
            } else {
                bridge.stop_player();
                self.release_video_texture(ctx);
                go_back = true;
            }
        } else if !self.drawer_open {
            if ctx.input.take_key(Key::Space)
                || ctx.input.take_key(Key::Char('k'))
                || ctx.input.take_key(Key::Char('л'))
            {
                bridge.toggle_pause();
                self.reveal_hud();
            } else if ctx.input.take_key(Key::Left) {
                bridge.seek_relative(-5);
                self.reveal_hud();
            } else if ctx.input.take_key(Key::Right) {
                bridge.seek_relative(5);
                self.reveal_hud();
            } else if ctx.input.take_key(Key::Char('j')) || ctx.input.take_key(Key::Char('о')) {
                bridge.seek_relative(-10);
                self.reveal_hud();
            } else if ctx.input.take_key(Key::Char('l')) || ctx.input.take_key(Key::Char('д')) {
                bridge.seek_relative(10);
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
                    self.switch_episode(next, ctx, bridge);
                }
            } else if ctx.input.take_key(Key::PageUp)
                || ctx.input.take_key(Key::Char('p'))
                || ctx.input.take_key(Key::Char('з'))
            {
                if let Some(prev) = self.prev_episode() {
                    self.switch_episode(prev, ctx, bridge);
                }
            }
        }

        let screen = ctx.screen;
        let next_ep = self.next_episode();
        let is_finished = matches!(self.player_state, PlayerState::Finished { .. });
        let mut stage_next_ep = None;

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

        region(ctx, "player-stage", screen, |ui| {
            let stage_rect = ui.available();
            let resp = ui.interact(Id::new("player-canvas"), stage_rect, Sense::Click);
            if resp.clicked() {
                if self.drawer_open {
                    self.drawer_open = false;
                } else {
                    bridge.toggle_pause();
                }
                self.reveal_hud();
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

            if is_finished {
                if let Some(next) = next_ep {
                    let btn_rect = Rect::from_center_size(
                        stage_rect.center() + vec2(0.0, 22.0),
                        vec2(210.0, 42.0),
                    );
                    ui.in_rect("player-next-finished", btn_rect, |ui| {
                        if ui
                            .add(
                                Button::new("Следующая серия")
                                    .icon(Icon::Forward)
                                    .prominent(),
                            )
                            .clicked()
                        {
                            stage_next_ep = Some(next);
                        }
                    });
                }
            }
        });

        if let Some(ep) = stage_next_ep {
            self.switch_episode(ep, ctx, bridge);
        }

        let hud_alpha = ctx.animate_bool(
            Id::new("player-hud-alpha"),
            self.hud_visible,
            Tuning::new(0.18, 1.0),
        );
        let hud_action = controls::draw_player_hud(self, ctx, bridge, pal, hud_alpha);
        if hud_action.go_back {
            bridge.stop_player();
            self.release_video_texture(ctx);
            go_back = true;
        } else if let Some(ep) = hud_action.switch_episode {
            self.switch_episode(ep, ctx, bridge);
        }

        if self.drawer_open {
            if let Some(ep) = drawer::draw_episodes_drawer(self, ctx, pal) {
                self.switch_episode(ep, ctx, bridge);
                self.drawer_open = false;
            }
        }

        go_back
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
                title: SmolStr::new_static("Test"),
                source: VideoSourceKind::Aniliberty,
                translation_id: SmolStr::new_static("1"),
                translation_name: SmolStr::new_static("AniLiberty"),
                quality: VideoQuality::Q1080,
                episode: cur,
                episodes,
                resume_sec: 0,
            }),
            last_request: None,
            player_state: PlayerState::Idle,
            preferred_upscale: PlayerUpscaleMode::Off,
            hud_visible: true,
            last_pointer_pos: None,
            hide_deadline: None,
            was_playing: false,
            pointer_over_hud: false,
            drawer_open: false,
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
    fn auto_hide_arms_on_resume_and_respects_hover() {
        let mut view = sample_view_with_episodes(&[1, 2], 1);
        let mut ctx = Context::new();
        ctx.begin_frame(
            vec2(1280.0, 720.0),
            1.0,
            0.016,
            &[Event::PointerMoved(vec2(500.0, 300.0))],
        );

        view.update_hud_visibility(&mut ctx, true);
        assert!(view.hud_visible);
        assert!(view.hide_deadline.is_some());

        view.pointer_over_hud = true;
        view.hide_deadline = Some(std::time::Instant::now() - AUTO_HIDE_DELAY);
        view.update_hud_visibility(&mut ctx, true);
        assert!(view.hud_visible);

        view.pointer_over_hud = false;
        view.hide_deadline = Some(std::time::Instant::now() - std::time::Duration::from_millis(10));
        view.update_hud_visibility(&mut ctx, true);
        assert!(!view.hud_visible);

        // Pausing reveals HUD again
        view.update_hud_visibility(&mut ctx, false);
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
        view.player_state = PlayerState::Playing {
            title: SmolStr::new_static("Test — Серия 1"),
            episode: 1,
            position_sec: 100,
            duration_sec: 1000,
            buffered_sec: 300,
            buffering: false,
            volume: 100,
            muted: false,
            speed_x100: 100,
            upscale_mode: PlayerUpscaleMode::Off,
            in_opening: false,
            opening_end_sec: None,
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
}