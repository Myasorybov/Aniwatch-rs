use std::collections::HashSet;
use std::time::{Duration, Instant};

use aniwatch_core::CoreCommand;
use aniwatch_types::{MediaId, NetHealth, PartyMediaTarget, ThemeSkin, VideoSourceKind, WatchStatus};
use rust_glass::input::Key;
use rust_glass::prelude::*;

use crate::deeplink::{start_deeplink_listener, DeepLinkInbox};
use crate::image_cache::L1ImageCache;
use crate::player::PlayerState;
use crate::runtime::CoreBridge;
use crate::theme::{apply_skin, ApplePalette, AppleType};
use crate::views::calendar::CalendarView;
use crate::views::catalog::CatalogView;
use crate::views::detail::{DetailAction, DetailView};
use crate::views::home::{HomeAction, HomeView};
use crate::views::library::{LibraryAction, LibraryView};
use crate::views::lobby::{LobbyAction, LobbyView};
use crate::views::player::PlayerView;
use crate::views::settings::SettingsView;
use crate::views::shared_collection::{SharedCollectionAction, SharedCollectionView};

mod events;
mod now_playing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum NavSection {
    Home = 0,
    Catalog = 1,
    Library = 2,
    Calendar = 3,
    Settings = 4,
    Detail = 5,
    Player = 6,
    SharedCollection = 7,
    Lobby = 8,
}

impl NavSection {
    #[must_use]
    pub const fn title_ru(self) -> &'static str {
        match self {
            Self::Home => "Главная",
            Self::Catalog => "Каталог",
            Self::Library => "Библиотека",
            Self::Calendar => "Календарь",
            Self::Settings => "Настройки",
            Self::Detail => "О тайтле",
            Self::Player => "Плеер",
            Self::SharedCollection => "Коллекция",
            Self::Lobby => "Лобби",
        }
    }
}

const HEADER_HEIGHT: f32 = 68.0;
const PRIMARY_TABS: [NavSection; 6] = [
    NavSection::Home,
    NavSection::Catalog,
    NavSection::Library,
    NavSection::Calendar,
    NavSection::Lobby,
    NavSection::Settings,
];

/// The player overlays either a tab or its open anime detail page.
struct Navigation {
    tab: NavSection,
    detail_open: bool,
    shared_collection_open: bool,
    player_open: bool,
}

impl Navigation {
    fn new() -> Self {
        Self {
            tab: NavSection::Home,
            detail_open: false,
            shared_collection_open: false,
            player_open: false,
        }
    }

    fn active(&self) -> NavSection {
        if self.player_open {
            NavSection::Player
        } else if self.detail_open {
            NavSection::Detail
        } else if self.shared_collection_open {
            NavSection::SharedCollection
        } else {
            self.tab
        }
    }

    fn open(&mut self, section: NavSection) {
        self.player_open = section == NavSection::Player;
        match section {
            NavSection::Player => {}
            NavSection::Detail => self.detail_open = true,
            NavSection::SharedCollection => {
                self.shared_collection_open = true;
                self.detail_open = false;
            }
            tab => {
                self.tab = tab;
                self.detail_open = false;
                self.shared_collection_open = false;
            }
        }
    }

    fn back(&mut self) {
        if self.player_open {
            self.player_open = false;
        } else if self.detail_open {
            self.detail_open = false;
        } else {
            self.shared_collection_open = false;
        }
    }
}

type PendingPartyAutoplay = (
    MediaId,
    Option<u16>,
    Option<(VideoSourceKind, smol_str::SmolStr)>,
    bool,
);

pub struct AniwatchApp {
    pub(super) bridge: CoreBridge,
    pub(super) cache: L1ImageCache,
    nav: Navigation,
    pub(super) theme_skin: ThemeSkin,
    last_applied_skin: Option<(ThemeSkin, u32, bool)>,
    airing_requested: bool,
    started_at: Instant,
    pub(super) censorship_enabled: bool,
    pub(super) net_health: NetHealth,
    pub(super) active_downloads: usize,
    pub(super) player_state: PlayerState,
    window_focused: bool,
    pub(super) last_recovery_at: Option<Instant>,
    pub(super) pending_autoplay: Option<(MediaId, Option<u16>)>,
    pub(super) pending_party_autoplay: Option<PendingPartyAutoplay>,
    last_window_size: (f32, f32),
    deeplink_inbox: DeepLinkInbox,
    pending_link: Option<String>,
    link_bar_open: bool,
    link_input: String,
    link_focus_requested: bool,

    pub(super) home: HomeView,
    pub(super) catalog: CatalogView,
    pub(super) library: LibraryView,
    pub(super) calendar: CalendarView,
    pub(super) lobby: LobbyView,
    pub(super) detail: DetailView,
    pub(super) player: PlayerView,
    pub(super) settings: SettingsView,
    pub(super) shared_collection: SharedCollectionView,
}

impl Default for AniwatchApp {
    fn default() -> Self {
        Self::new()
    }
}

impl AniwatchApp {
    #[must_use]
    pub fn new() -> Self {
        Self::new_with_link(None)
    }

    #[must_use]
    pub fn new_with_link(initial_link: Option<String>) -> Self {
        let bridge = CoreBridge::start().expect("start aniwatch-core bridge");
        let saved_settings = bridge.core().get_settings().unwrap_or_default();
        let theme_skin = saved_settings.theme_skin;
        let prefer_ru = saved_settings.prefer_russian_titles;
        let censorship_enabled = saved_settings.censorship_enabled;

        let collection = bridge.core().list_collection().unwrap_or_default();
        let completed_ids: HashSet<MediaId> = collection
            .iter()
            .filter(|e| e.status == WatchStatus::Completed)
            .map(|e| e.media_id)
            .collect();
        let my_ids: HashSet<MediaId> = collection
            .iter()
            .filter(|e| e.status != WatchStatus::Dropped)
            .map(|e| e.media_id)
            .collect();

        let home = HomeView::new(prefer_ru);
        let catalog = CatalogView::new(&bridge, completed_ids, prefer_ru, censorship_enabled);
        let mut library = LibraryView::new(prefer_ru);
        library.reload_tags(&bridge);
        bridge.dispatch(CoreCommand::LoadLibraryInsights);
        bridge.dispatch(CoreCommand::FlushPendingSync);
        bridge.dispatch(CoreCommand::StartWifiSync);
        let mut calendar = CalendarView::new(prefer_ru);
        calendar.set_my_media_ids(my_ids);
        let last_window_size = bridge
            .core()
            .get_window_size()
            .ok()
            .flatten()
            .map_or((1360.0, 860.0), |s| (s.width, s.height));
        let detail = DetailView::new(prefer_ru);
        let lobby = LobbyView::new(&bridge);
        let player = PlayerView::new(&bridge);
        let settings = SettingsView::new(&bridge, saved_settings);
        let shared_collection = SharedCollectionView::new(prefer_ru);
        let player_state = bridge.latest_player_state();
        let net_health = bridge.core().net_health();

        Self {
            bridge,
            cache: L1ImageCache::with_defaults(),
            nav: Navigation::new(),
            theme_skin,
            last_applied_skin: None,
            airing_requested: false,
            started_at: Instant::now(),
            censorship_enabled,
            net_health,
            active_downloads: 0,
            player_state,
            window_focused: true,
            last_recovery_at: None,
            pending_autoplay: None,
            pending_party_autoplay: None,
            last_window_size,
            deeplink_inbox: DeepLinkInbox::new(),
            pending_link: initial_link,
            link_bar_open: false,
            link_input: String::new(),
            link_focus_requested: false,
            home,
            catalog,
            library,
            calendar,
            lobby,
            detail,
            player,
            settings,
            shared_collection,
        }
    }

    pub(super) fn open_magic_link(&mut self, raw: &str, ctx: &mut Context) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        match aniwatch_core::parse_magic_link(trimmed) {
            Ok(aniwatch_types::MagicLink::Anime { media_id, mal_id }) => {
                let target_id = self
                    .bridge
                    .core()
                    .resolve_magic_link_media_id(media_id, mal_id);
                self.open_detail(target_id);
            }
            Ok(aniwatch_types::MagicLink::Collection(payload)) => {
                self.nav.open(NavSection::SharedCollection);
                self.shared_collection.begin_loading();
                self.bridge.dispatch(CoreCommand::ResolveSharedCollection {
                    source_url: trimmed.into(),
                    payload: Box::new(payload),
                });
            }
            Ok(aniwatch_types::MagicLink::WatchParty(invite)) => {
                let nickname = self
                    .bridge
                    .core()
                    .auth_status()
                    .ok()
                    .and_then(|s| s.anilist.or(s.shikimori))
                    .map_or_else(
                        || smol_str::SmolStr::new_static("Гость"),
                        |p| p.username,
                    );
                self.bridge.dispatch(CoreCommand::JoinWatchParty(Box::new(
                    aniwatch_types::JoinWatchPartyRequest {
                        invite: invite.clone(),
                        nickname,
                    },
                )));
                self.nav.open(NavSection::Lobby);
                if let Some(mid) = invite.media_id {
                    let target_id = self
                        .bridge
                        .core()
                        .resolve_magic_link_media_id(mid, invite.mal_id);
                    self.pending_party_autoplay = Some((target_id, invite.episode, None, false));
                    self.detail.open(target_id, &self.bridge, &mut self.cache);
                }
                ctx.toast(Some(Icon::Wifi), "Подключение к лобби…");
            }
            Err(err) => {
                ctx.toast(Some(Icon::Warning), format!("Не удалось открыть ссылку: {err}"));
            }
        }
    }

    fn has_recoverable_failure(&self) -> bool {
        !self.net_health.online
            || self.net_health.anilist_blocked
            || self.home.needs_recovery()
            || self.catalog.needs_recovery()
            || self.calendar.needs_recovery()
            || (self.nav.detail_open && self.detail.needs_recovery())
    }

    fn recover_network(&mut self, ctx: &mut Context, force: bool) {
        let now = Instant::now();
        if !force
            && self
                .last_recovery_at
                .is_some_and(|prev| now.duration_since(prev) < Duration::from_millis(1500))
        {
            return;
        }
        self.last_recovery_at = Some(now);

        let mut cmds = Vec::new();
        self.home.prepare_recovery(&mut cmds);
        self.catalog.prepare_recovery(&mut cmds);
        self.calendar.prepare_recovery(&mut cmds);
        if self.nav.detail_open {
            self.detail.prepare_recovery(&mut cmds);
        }
        self.bridge.reset_network_and_reload(cmds);
        ctx.request_repaint();
    }

    #[must_use]
    pub fn saved_window_size(&self) -> (f32, f32) {
        self.last_window_size
    }

    pub(super) fn try_pending_autoplay(&mut self, ctx: &mut Context) {
        let Some((target_id, target_ep)) = self.pending_autoplay else {
            return;
        };
        if !self.detail.is_detail_ready_for(target_id)
            || !self.detail.is_sources_ready_for(target_id)
        {
            return;
        }
        self.pending_autoplay = None;
        if let Some(meta) = self
            .detail
            .build_autoplay_session(target_id, target_ep, &self.bridge)
        {
            self.nav.open(NavSection::Player);
            self.player.release_video_texture(ctx);
            self.player.open_session(&meta, &self.bridge);
            self.player.broadcast_session_to_party(&meta, ctx, &self.bridge);
        }
    }

    pub(super) fn start_party_media_autoplay(
        &mut self,
        target: &PartyMediaTarget,
        ctx: &mut Context,
    ) {
        let target_id = self
            .bridge
            .core()
            .resolve_magic_link_media_id(target.media_id, target.mal_id);
        self.pending_party_autoplay = Some((
            target_id,
            Some(target.episode),
            Some((target.source, target.translation_id.clone())),
            false,
        ));
        self.detail.open(target_id, &self.bridge, &mut self.cache);
        self.try_pending_party_autoplay(ctx);
    }

    pub(super) fn try_pending_party_autoplay(&mut self, ctx: &mut Context) {
        let Some((target_id, target_ep, ref preferred_tr, attempted)) =
            self.pending_party_autoplay.clone()
        else {
            return;
        };
        if !self.detail.is_detail_ready_for(target_id)
            || !self.detail.is_sources_ready_for(target_id)
        {
            return;
        }
        if !attempted {
            if let Some((src, ref tr_id)) = preferred_tr {
                self.pending_party_autoplay =
                    Some((target_id, target_ep, preferred_tr.clone(), true));
                if self.detail.select_preferred_translation_if_available(
                    target_id,
                    *src,
                    tr_id.as_str(),
                    &self.bridge,
                ) {
                    return;
                }
            }
        }
        self.pending_party_autoplay = None;
        if let Some(meta) = self
            .detail
            .build_autoplay_session(target_id, target_ep, &self.bridge)
        {
            self.nav.open(NavSection::Player);
            self.player.release_video_texture(ctx);
            self.player.open_session(&meta, &self.bridge);
        }
    }

    pub(super) fn open_detail(&mut self, id: MediaId) {
        self.nav.open(NavSection::Detail);
        self.detail.open(id, &self.bridge, &mut self.cache);
    }

    fn cycle_theme(&mut self, ctx: &mut Context) {
        let next = match self.theme_skin {
            ThemeSkin::Light => ThemeSkin::Amoled,
            ThemeSkin::Amoled => ThemeSkin::Dark,
            ThemeSkin::Dark => ThemeSkin::Light,
        };
        self.theme_skin = next;
        apply_skin(
            next,
            self.settings.glass_tint,
            self.settings.reduce_transparency,
            ctx,
        );
        let mut settings = self.settings.settings;
        settings.theme_skin = next;
        self.bridge
            .dispatch(CoreCommand::UpdateSettings(Box::new(settings)));
    }

    fn handle_shortcuts(&mut self, ctx: &mut Context) {
        if ctx.input.modifiers.command {
            if ctx.input.take_key(Key::Char('k')) {
                self.nav.open(NavSection::Catalog);
                self.catalog.focus_search();
            } else if ctx.input.take_key(Key::Char('1')) {
                self.nav.open(NavSection::Home);
            } else if ctx.input.take_key(Key::Char('2')) {
                self.nav.open(NavSection::Catalog);
            } else if ctx.input.take_key(Key::Char('3')) {
                self.nav.open(NavSection::Library);
            } else if ctx.input.take_key(Key::Char('4')) {
                self.nav.open(NavSection::Calendar);
            } else if ctx.input.take_key(Key::Char('5')) {
                self.nav.open(NavSection::Lobby);
            } else if ctx.input.take_key(Key::Char('6')) || ctx.input.take_key(Key::Char(',')) {
                self.nav.open(NavSection::Settings);
            }
        } else if self.link_bar_open && ctx.input.take_key(Key::Escape) {
            self.link_bar_open = false;
        } else if matches!(
            self.nav.active(),
            NavSection::Detail | NavSection::SharedCollection
        ) && ctx.input.take_key(Key::Escape)
        {
            self.nav.back();
        }
    }

    fn draw_header(&mut self, ctx: &mut Context, pal: ApplePalette) {
        let bar = rect(0.0, 0.0, ctx.screen.width(), HEADER_HEIGHT);
        let mut cycle_theme = false;
        let mut trigger_network_recovery = false;
        region(ctx, "desktop-header", bar, |ui| {
            let compact = bar.width() < 1120.0;
            let mid = bar.center().y;
            let mut p = ui.painter();
            p.fill(bar, 0.0, pal.canvas);
            p.fill(
                rect(0.0, bar.max.y - 1.0, bar.width(), 1.0),
                0.0,
                pal.divider_soft,
            );

            let left = rect(24.0, 0.0, 160.0, HEADER_HEIGHT);
            if self.nav.detail_open || self.nav.shared_collection_open {
                ui.ctx.theme.accent = pal.link;
                ui.row_in_rect("back", left, |ui| {
                    if ui
                        .add(Button::new("Назад").icon(Icon::ChevronLeft).plain())
                        .clicked()
                    {
                        self.nav.back();
                    }
                });
            } else {
                let mark = rect(left.min.x, mid - 16.0, 32.0, 32.0);
                let name = ui.layout_text("Aniwatch", &AppleType::tagline());
                let mut p = ui.painter();
                p.gradient(
                    mark,
                    10.0,
                    Color::hex(0x899AFF),
                    pal.accent,
                    vec2(0.75, 1.0),
                );
                p.icon(mark.center(), 22.0, Icon::Play, Color::WHITE);
                p.text(
                    vec2(mark.max.x + 10.0, mid - name.size.y * 0.5),
                    &name,
                    pal.ink,
                );
            }

            let tabs = rect(
                if compact { 160.0 } else { 205.0 },
                0.0,
                660.0,
                HEADER_HEIGHT,
            );
            ui.row_in_rect("tabs", tabs, |ui| {
                ui.spacing = if compact { 0.0 } else { 4.0 };
                for tab in PRIMARY_TABS {
                    let active = self.nav.tab == tab;
                    let lobby_live = (tab == NavSection::Lobby)
                        .then(|| self.lobby.active_member_count())
                        .flatten();
                    let label = match lobby_live {
                        Some(n) if self.lobby.unread_count() > 0 => {
                            format!("Лобби · {n} ({})", self.lobby.unread_count())
                        }
                        Some(n) => format!("Лобби · {n}"),
                        None => tab.title_ru().to_owned(),
                    };
                    ui.ctx.theme.accent = if active {
                        pal.link
                    } else if lobby_live.is_some() {
                        pal.green
                    } else {
                        pal.ink_secondary
                    };
                    let r = ui.add(Button::new(&label).plain().selected(active));
                    if active {
                        ui.painter().fill(
                            rect(
                                r.rect.min.x + 15.0,
                                bar.max.y - 3.0,
                                r.rect.width() - 30.0,
                                3.0,
                            ),
                            Corner::Capsule,
                            pal.link,
                        );
                    }
                    if r.clicked() {
                        self.nav.open(tab);
                    }
                }
            });

            ui.ctx.theme.accent = pal.ink_secondary;
            let tools = rect(0.0, mid - 18.0, bar.width() - 24.0, 36.0);
            ui.in_rect("tools", tools, |ui| {
                ui.horizontal_right(|ui| {
                    ui.spacing = 8.0;
                    if !self.net_health.online {
                        ui.ctx.theme.accent = pal.red;
                        if ui
                            .add(Button::new("Офлайн").small().plain())
                            .on_hover_text(ui, "Сбросить сеть и обновить")
                            .clicked()
                        {
                            trigger_network_recovery = true;
                        }
                    } else if self.net_health.anilist_blocked {
                        ui.ctx.theme.accent = pal.orange;
                        if ui
                            .add(Button::new("Shikimori").small().plain())
                            .on_hover_text(ui, "Сбросить сеть и попробовать AniList снова")
                            .clicked()
                        {
                            trigger_network_recovery = true;
                        }
                    } else if self.net_health.anilist_rate_limited {
                        ui.styled_text("Лимит API", AppleType::caption_strong(), pal.orange);
                    }
                    if self.active_downloads > 0 {
                        let count = self.active_downloads.to_string();
                        if ui
                            .add(Button::new(&count).icon(Icon::Download).plain())
                            .on_hover_text(ui, "Загрузки")
                            .clicked()
                        {
                            self.library.show_downloads();
                            self.nav.open(NavSection::Library);
                        }
                    }
                    let search = if compact || self.nav.active() == NavSection::Catalog {
                        Button::icon_only(Icon::Search).plain()
                    } else {
                        Button::new("Поиск").icon(Icon::Search).width(118.0)
                    };
                    if ui
                        .add(search)
                        .on_hover_text(ui, "Поиск аниме (Ctrl+K)")
                        .clicked()
                    {
                        self.nav.open(NavSection::Catalog);
                        self.catalog.focus_search();
                    }
                    if ui
                        .add(Button::icon_only(Icon::Link).plain())
                        .on_hover_text(ui, "Открыть ссылку")
                        .clicked()
                    {
                        self.link_bar_open = !self.link_bar_open;
                        if self.link_bar_open {
                            self.link_focus_requested = true;
                        }
                    }
                    let icon = if pal.is_dark { Icon::Moon } else { Icon::Sun };
                    cycle_theme = ui
                        .add(Button::icon_only(icon).plain())
                        .on_hover_text(ui, "Сменить тему")
                        .clicked();
                });
            });
            ui.ctx.theme.accent = pal.accent;
        });
        if cycle_theme {
            self.cycle_theme(ctx);
        }
        if trigger_network_recovery {
            self.recover_network(ctx, true);
        }
    }
    pub(super) fn trigger_stage1_warmup(&mut self) {
        self.catalog.ensure_loaded(&self.bridge);
        if !self.airing_requested {
            self.airing_requested = true;
            self.bridge.dispatch(CoreCommand::LoadAiringSchedule);
        }
    }

    fn sync_skin(&mut self, ctx: &mut Context) {
        let key = (
            self.theme_skin,
            self.settings.glass_tint.to_bits(),
            self.settings.reduce_transparency,
        );
        if self.last_applied_skin != Some(key) {
            self.last_applied_skin = Some(key);
            apply_skin(
                self.theme_skin,
                self.settings.glass_tint,
                self.settings.reduce_transparency,
                ctx,
            );
        }
    }
}

impl App for AniwatchApp {
    fn setup(&mut self, ctx: &mut Context) {
        self.bridge.attach_waker(ctx.waker());
        if let Some(waker) = ctx.waker() {
            start_deeplink_listener(self.deeplink_inbox.clone(), waker);
        }
        self.sync_skin(ctx);
        self.bridge.dispatch(CoreCommand::LoadHome);
        self.bridge.dispatch(CoreCommand::LoadDownloads);
        self.bridge.dispatch(CoreCommand::LoadWatchHistory);
        if let Some(link) = self.pending_link.take() {
            self.open_magic_link(&link, ctx);
        }
    }

    fn update(&mut self, ctx: &mut Context, _info: &FrameInfo) {
        for ev in self.bridge.drain_events() {
            self.handle_core_event(ev, ctx);
        }
        while let Some(link) = self.deeplink_inbox.pop() {
            self.open_magic_link(&link, ctx);
        }

        let net_changed = self.bridge.take_network_changed();
        let regained_focus = !self.window_focused && ctx.input.focused;
        self.window_focused = ctx.input.focused;
        if net_changed || (regained_focus && self.has_recoverable_failure()) {
            self.recover_network(ctx, net_changed);
        }

        let (decoded, has_more) = self.bridge.drain_decoded_images(12);
        for (key, img) in decoded {
            self.cache.insert(key, img, ctx);
        }
        if has_more {
            ctx.request_repaint();
        }

        let active_tab = self.nav.active();
        if active_tab == NavSection::Catalog {
            self.catalog.ensure_loaded(&self.bridge);
        }
        if !self.airing_requested
            && (active_tab == NavSection::Calendar
                || self.started_at.elapsed() >= Duration::from_secs(2))
        {
            self.trigger_stage1_warmup();
        }

        self.player_state = self.bridge.latest_player_state();
        self.sync_skin(ctx);

        let pal = ApplePalette::for_skin(self.theme_skin);
        self.handle_shortcuts(ctx);

        if self.nav.active() == NavSection::Player {
            match self.player.show(ctx, &self.bridge, pal) {
                crate::views::player::PlayerExitAction::None => {}
                crate::views::player::PlayerExitAction::Back => {
                    self.player.clear_session();
                    self.nav.back();
                    ctx.request_repaint();
                    if self.nav.active() == NavSection::Detail {
                        self.detail.refresh_episodes(&self.bridge);
                        self.bridge.dispatch(CoreCommand::LoadWatchHistory);
                    }
                }
                crate::views::player::PlayerExitAction::OpenRelated(id) => {
                    self.player.clear_session();
                    self.open_detail(id);
                    ctx.request_repaint();
                }
            }
            return;
        }

        // Extend canvas fill by 64pt so edge Liquid Glass refracts cleanly.
        let screen = ctx.screen;
        if screen.width() >= 960.0 && screen.height() >= 640.0 {
            self.last_window_size = (screen.width(), screen.height());
        }
        ctx.background().fill(screen.expand(64.0), 0.0, pal.canvas);

        let active = self.nav.active();
        if !matches!(active, NavSection::Calendar | NavSection::Detail) {
            self.calendar.cancel_active_requests();
        }
        let mut next_open_detail: Option<MediaId> = None;
        let mut next_open_genre: Option<smol_str::SmolStr> = None;
        let mut next_open_studio: Option<smol_str::SmolStr> = None;
        let mut next_quick_nav = None;
        let mut next_offline = None;
        let mut next_player_meta = None;
        let mut next_party_media: Option<PartyMediaTarget> = None;
        let mut next_theme = None;
        let mut next_skin = None;

        let content = Rect {
            min: screen.min + vec2(0.0, HEADER_HEIGHT),
            max: screen.max,
        };
        region(ctx, "main-content", content, |ui| {
            ui.clip = content;
            match active {
                NavSection::Home => match self.home.show(ui, &self.bridge, &mut self.cache, pal) {
                    HomeAction::None => {}
                    HomeAction::OpenDetail(id) => next_open_detail = Some(id),
                    HomeAction::ResumeDetail(id) => {
                        self.pending_autoplay = Some((id, None));
                        next_open_detail = Some(id);
                    }
                    HomeAction::QuickNav(sort) => next_quick_nav = Some(sort),
                },
                NavSection::Catalog => {
                    next_open_detail = self.catalog.show(ui, &self.bridge, &mut self.cache, pal);
                }
                NavSection::Library => {
                    match self.library.show(ui, &self.bridge, &mut self.cache, pal) {
                        LibraryAction::None => {}
                        LibraryAction::OpenCatalog => self.nav.open(NavSection::Catalog),
                        LibraryAction::OpenDetail(id) => next_open_detail = Some(id),
                        LibraryAction::ResumeEpisode(id, ep) => {
                            self.pending_autoplay = Some((id, Some(ep)));
                            next_open_detail = Some(id);
                        }
                        LibraryAction::PlayOffline(req) => next_offline = Some(req),
                    }
                }
                NavSection::Calendar => {
                    next_open_detail = self.calendar.show(ui, &self.bridge, &mut self.cache, pal);
                }
                NavSection::Lobby => match self.lobby.show(ui, &self.bridge, pal) {
                    LobbyAction::None => {}
                    LobbyAction::OpenCatalog => self.nav.open(NavSection::Catalog),
                    LobbyAction::OpenLibrary => self.nav.open(NavSection::Library),
                    LobbyAction::OpenPlayer => self.nav.open(NavSection::Player),
                    LobbyAction::OpenPartyMedia(target) => next_party_media = Some(target),
                },
                NavSection::Detail => {
                    match self.detail.show(ui, &self.bridge, &mut self.cache, pal) {
                        DetailAction::None => {}
                        DetailAction::OpenDetail(id) => next_open_detail = Some(id),
                        DetailAction::OpenGenre(genre) => next_open_genre = Some(genre),
                        DetailAction::OpenStudio(studio) => next_open_studio = Some(studio),
                        DetailAction::OpenInPlayer(meta) => next_player_meta = Some(meta),
                        DetailAction::OpenTheme {
                            media_id,
                            title,
                            url,
                        } => next_theme = Some((media_id, title, url)),
                    }
                }
                NavSection::Settings => {
                    next_skin = self.settings.show(ui, &self.bridge, &mut self.cache, pal);
                    if self.settings.take_extra_prefs_dirty() {
                        self.player.reload_extra_prefs(&self.bridge);
                    }
                }
                NavSection::SharedCollection => {
                    match self
                        .shared_collection
                        .show(ui, &self.bridge, &mut self.cache, pal)
                    {
                        SharedCollectionAction::None => {}
                        SharedCollectionAction::OpenDetail(id) => next_open_detail = Some(id),
                    }
                }
                NavSection::Player => {}
            }
        });

        if let Some(id) = next_open_detail {
            self.open_detail(id);
        }
        if let Some(sort) = next_quick_nav {
            self.catalog.apply_sort(sort, &self.bridge);
            self.nav.open(NavSection::Catalog);
        }
        if let Some(genre) = next_open_genre {
            self.catalog.apply_genre(genre, &self.bridge);
            self.nav.open(NavSection::Catalog);
        }
        if let Some(studio) = next_open_studio {
            self.catalog.apply_studio(&studio, &self.bridge);
            self.nav.open(NavSection::Catalog);
        }
        if let Some(req) = next_offline {
            self.nav.open(NavSection::Player);
            self.player.open_offline(&req, &self.bridge);
        }
        if let Some(meta) = next_player_meta {
            self.nav.open(NavSection::Player);
            self.player.release_video_texture(ctx);
            self.player.open_session(&meta, &self.bridge);
            self.player.broadcast_session_to_party(&meta, ctx, &self.bridge);
        }
        if let Some(target) = next_party_media {
            self.start_party_media_autoplay(&target, ctx);
        }
        if let Some((media_id, title, url)) = next_theme {
            self.nav.open(NavSection::Player);
            self.player.release_video_texture(ctx);
            self.player.open_theme(media_id, title, url, &self.bridge);
        }
        if let Some(skin) = next_skin {
            self.theme_skin = skin;
            self.sync_skin(ctx);
        }

        self.draw_header(ctx, pal);
        if self.link_bar_open {
            let mut submit_link: Option<String> = None;
            let bar_w = 460.0_f32.min((screen.width() - 48.0).max(240.0));
            let pop = rect(screen.max.x - bar_w - 24.0, HEADER_HEIGHT + 8.0, bar_w, 56.0);
            region(ctx, "magic-link-bar", pop, |ui| {
                ui.card(|ui| {
                    ui.padded(vec2(10.0, 8.0), |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing = 8.0;
                            let input_w = (ui.available_width() - 104.0).max(120.0);
                            let resp = ui.add(
                                TextEdit::new(&mut self.link_input)
                                    .hint("Вставьте ссылку aniwatch:// или https://…")
                                    .width(input_w),
                            );
                            if self.link_focus_requested {
                                self.link_focus_requested = false;
                                ui.ctx.set_focus(Some(resp.id));
                            }
                            let enter = ui.ctx.shows_focus(resp.id)
                                && ui.ctx.input.take_key(Key::Enter);
                            if enter || ui.add(Button::new("Открыть").small().prominent()).clicked() {
                                submit_link = Some(self.link_input.trim().to_owned());
                            }
                        });
                    });
                });
            });
            if let Some(url) = submit_link {
                self.link_input.clear();
                self.link_bar_open = false;
                self.open_magic_link(&url, ctx);
            }
        }
        let np_center = vec2(screen.center().x, screen.max.y - 44.0);
        match now_playing::draw_now_playing_capsule(
            &self.player_state,
            ctx,
            &self.bridge,
            pal,
            np_center,
        ) {
            now_playing::NowPlayingAction::None => {}
            now_playing::NowPlayingAction::OpenPlayer => self.nav.open(NavSection::Player),
            now_playing::NowPlayingAction::TogglePause => {
                self.player.party_toggle_pause(ctx, &self.bridge);
            }
        }
    }

    fn close_requested(&mut self, _ctx: &mut Context) -> bool {
        let (width, height) = self.last_window_size;
        let _ = self.bridge.core().save_window_size(aniwatch_store::StoredWindowSize {
            width,
            height,
        });
        true
    }
}

impl AniwatchApp {
    /// Renders key application screens offscreen via `rust_glass::headless::Headless` into PNGs.
    pub fn capture_ui_screens(&mut self, dir: &std::path::Path) -> Result<(), String> {
        use std::thread::sleep;
        use std::time::Duration;

        use image::RgbaImage;
        use rust_glass::headless::Headless;
        use rust_glass::input::Event;

        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;

        let width = 1360u32;
        let height = 860u32;
        let mut h = Headless::new(width, height, 1.0)?;
        self.setup(&mut h.ctx);

        let pump = |h: &mut Headless, app: &mut Self, steps: usize, wait_ms: u64| {
            for _ in 0..steps {
                h.step(app, 1.0 / 60.0, &[]);
                if wait_ms > 0 {
                    sleep(Duration::from_millis(wait_ms));
                }
            }
            h.settle(app, 1.0);
        };

        let save = |h: &Headless, name: &str| -> Result<(), String> {
            let pixels = h.pixels();
            let img = RgbaImage::from_raw(width, height, pixels)
                .ok_or_else(|| format!("invalid pixel buffer for {name}"))?;
            img.save(dir.join(name)).map_err(|e| e.to_string())
        };

        let orig_skin = self.theme_skin;
        self.theme_skin = ThemeSkin::Dark;

        // 1. Home (Dark)
        pump(&mut h, self, 90, 50);
        save(&h, "01_home_dark.png")?;

        self.theme_skin = ThemeSkin::Light;
        pump(&mut h, self, 6, 0);
        save(&h, "08_home_light.png")?;
        self.theme_skin = ThemeSkin::Dark;

        // 2. Home scrolled under the fixed desktop header
        h.step(
            self,
            1.0 / 60.0,
            &[
                Event::PointerMoved(vec2(680.0, 430.0)),
                Event::Scroll(vec2(0.0, -480.0)),
            ],
        );
        pump(&mut h, self, 20, 20);
        save(&h, "02_home_scrolled.png")?;

        // 3. Catalog
        self.nav.open(NavSection::Catalog);
        pump(&mut h, self, 45, 45);
        save(&h, "03_catalog.png")?;

        // 4. Library
        self.nav.open(NavSection::Library);
        pump(&mut h, self, 20, 20);
        save(&h, "04_library.png")?;

        // 5. Calendar
        self.nav.open(NavSection::Calendar);
        pump(&mut h, self, 25, 25);
        save(&h, "05_calendar.png")?;

        // 6. Settings
        self.nav.open(NavSection::Settings);
        pump(&mut h, self, 20, 20);
        save(&h, "06_settings.png")?;

        // 7. Detail (if any media loaded)
        if let Some(id) = self.home.first_media_id() {
            self.nav.open(NavSection::Home);
            self.open_detail(id);
            pump(&mut h, self, 55, 45);
            save(&h, "07_detail.png")?;

            if let Some((detail, eps)) = self.detail.detail_and_episodes() {
                let detail_owned = detail.clone();
                let eps_owned = eps.clone();
                self.nav.open(NavSection::Player);
                self.player.open_capture_preview(&detail_owned, eps_owned);
                pump(&mut h, self, 35, 35);
                save(&h, "09_player_minimal.png")?;
            }
        }

        self.theme_skin = orig_skin;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{NavSection, Navigation};

    #[test]
    fn player_returns_to_anime_then_original_tab() {
        for tab in [
            NavSection::Home,
            NavSection::Catalog,
            NavSection::Library,
            NavSection::Calendar,
        ] {
            let mut nav = Navigation::new();
            nav.open(tab);
            nav.open(NavSection::Detail);
            nav.open(NavSection::Player);
            assert_eq!(nav.active(), NavSection::Player);
            nav.back();
            assert_eq!(nav.active(), NavSection::Detail);
            nav.back();
            assert_eq!(nav.active(), tab);
        }
    }

    #[test]
    fn direct_playback_returns_to_the_current_tab_even_after_viewing_details() {
        let mut nav = Navigation::new();
        nav.open(NavSection::Detail);
        nav.open(NavSection::Library);
        nav.open(NavSection::Player);
        nav.back();
        assert_eq!(nav.active(), NavSection::Library);
    }
}
