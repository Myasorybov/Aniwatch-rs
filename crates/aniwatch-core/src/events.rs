use std::sync::Arc;

use aniwatch_net::ProxySettings;
use aniwatch_store::BlobStats;
use aniwatch_types::soa::{AiringTable, CollectionTable, EpisodeTable, MediaCardTable};
use aniwatch_types::video::{
    AnimeThemesList, EpisodeFlags, EpisodeSkipTimes, LibraryInsights, ResolvedStream,
    TranslationOption, VideoQuality, VideoSourceKind, WatchHistoryEntry,
};
use aniwatch_types::{
    AccountSyncSummary, AppSettings, AuthStatus, CollectionEntry, ConnectAccountRequest,
    CreateWatchPartyRequest, DownloadEpisodeRequest, DownloadedEpisode, EpisodeNumber,
    HomeFeedPage, HomeSnapshot, ImageKey, JoinWatchPartyRequest, MalId, MediaDetail, MediaId,
    NetHealth, OAuthProvider, PartyControlMode, PartyPlaybackAction, PartySyncDirective,
    ProxyDiagnostics, SafeImageUrl, Score100, SearchFilter, SearchResults, SharedCollectionPayload,
    SharedCollectionSnapshot, ShikimoriCommentsPage, UiCommand, ViewportRange, WatchPartySnapshot,
    WatchStatus, WifiSyncConfig, WifiSyncSnapshot, WifiSyncSummary,
};
use smol_str::SmolStr;

/// Image URLs associated with a media item for viewport-driven prefetching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageTarget {
    pub media_id: MediaId,
    pub thumb_url: Option<SafeImageUrl>,
    pub cover_url: Option<SafeImageUrl>,
    pub banner_url: Option<SafeImageUrl>,
}

/// Target for speculative hover or idle preloading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefetchTarget {
    pub media_id: MediaId,
    pub mal_id: Option<MalId>,
    pub title: SmolStr,
    pub cover_url: Option<SafeImageUrl>,
}

/// Commands dispatched from UI / FFI into [`crate::AppCore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreCommand {
    LoadHome,
    RefreshHome,
    Search(Box<SearchFilter>),
    LoadDetail(MediaId),
    UpsertCollection(Box<CollectionEntry>),
    DeleteCollection(MediaId),
    SetWatchStatus {
        media_id: MediaId,
        status: WatchStatus,
        progress: u16,
    },
    UpdateViewport {
        range: ViewportRange,
        visible: Box<[ImageTarget]>,
        preload: Box<[ImageTarget]>,
    },
    ClearCache,
    UpdateSettings(Box<AppSettings>),
    UpdateProxy(Box<ProxySettings>),
    LoadAiringSchedule,
    RefreshAiringSchedule,
    LoadVideoSources {
        media_id: MediaId,
        mal_id: Option<MalId>,
        title: SmolStr,
    },
    SelectTranslation {
        media_id: MediaId,
        source: VideoSourceKind,
        translation_id: SmolStr,
    },
    ResolveStream {
        media_id: MediaId,
        source: VideoSourceKind,
        translation_id: SmolStr,
        episode: EpisodeNumber,
        quality: VideoQuality,
    },
    PrefetchStream {
        media_id: MediaId,
        source: VideoSourceKind,
        translation_id: SmolStr,
        episode: EpisodeNumber,
        quality: VideoQuality,
        resume_sec: u32,
    },
    PrefetchMedia(Box<PrefetchTarget>),
    IdlePrefetch(Box<[PrefetchTarget]>),
    SaveWatchPosition {
        media_id: MediaId,
        episode: EpisodeNumber,
        position_sec: u32,
        duration_sec: u32,
    },
    SyncDataset,
    TestProxy,
    ResetAniListCircuitBreaker,
    ResetNetwork,
    LoadWatchHistory,
    ConnectAccount(Box<ConnectAccountRequest>),
    DisconnectAccount(OAuthProvider),
    SyncAccount(OAuthProvider),
    LoadThemes {
        media_id: MediaId,
        mal_id: MalId,
    },
    LoadHomeFeedPage {
        page: u16,
    },
    LoadSpotlight(MediaId),
    PrefetchSpotlight(Box<[MediaId]>),
    LoadDownloads,
    DownloadEpisode(Box<DownloadEpisodeRequest>),
    DownloadSeason(Box<[DownloadEpisodeRequest]>),
    CancelDownload {
        media_id: MediaId,
        episode: EpisodeNumber,
    },
    DeleteDownload {
        media_id: MediaId,
        episode: EpisodeNumber,
    },
    RetryDownload {
        media_id: MediaId,
        episode: EpisodeNumber,
    },
    LoadComments {
        media_id: MediaId,
        mal_id: Option<MalId>,
        page: u16,
        desc: bool,
    },
    ResolveSharedCollection {
        source_url: Box<str>,
        payload: Box<SharedCollectionPayload>,
    },
    LoadSkipTimes {
        media_id: MediaId,
        mal_id: Option<MalId>,
        episode: EpisodeNumber,
    },
    DeleteWatchHistoryItem {
        media_id: MediaId,
        episode: EpisodeNumber,
    },
    ClearWatchHistory,
    SetMediaScore {
        media_id: MediaId,
        score: Option<Score100>,
    },
    MarkEpisodeWatched {
        media_id: MediaId,
        episode: EpisodeNumber,
        watched: bool,
        duration_sec: u32,
    },
    BatchSetWatchStatus {
        media_ids: Box<[MediaId]>,
        status: WatchStatus,
    },
    BatchDeleteCollection(Box<[MediaId]>),
    LoadEpisodeFlags {
        media_id: MediaId,
        mal_id: Option<MalId>,
    },
    LoadPersonalRecommendations,
    LoadLibraryInsights,
    FlushPendingSync,
    StartWifiSync,
    UpdateWifiSyncConfig(Box<WifiSyncConfig>),
    StartWifiPairing,
    StopWifiPairing,
    PairWifiPeer {
        addr: Box<str>,
        pin: SmolStr,
    },
    UnpairWifiPeer(SmolStr),
    SyncWifiPeer {
        device_id: SmolStr,
        include_downloads: bool,
    },
    SyncAllWifiPeers {
        include_downloads: bool,
    },
    ScanWifiPeers,
    CreateWatchParty(Box<CreateWatchPartyRequest>),
    JoinWatchParty(Box<JoinWatchPartyRequest>),
    LeaveWatchParty,
    SetWatchPartyControlMode(PartyControlMode),
    SendWatchPartyChat(Box<str>),
    WatchPartyAction(Box<PartyPlaybackAction>),
    WatchPartyBuffering(bool),
}

impl From<UiCommand> for CoreCommand {
    fn from(cmd: UiCommand) -> Self {
        match cmd {
            UiCommand::LoadHome => Self::LoadHome,
            UiCommand::RefreshHome => Self::RefreshHome,
            UiCommand::UpdateViewport(range) => Self::UpdateViewport {
                range,
                visible: Box::new([]),
                preload: Box::new([]),
            },
            UiCommand::Search(filter) => Self::Search(filter),
            UiCommand::OpenMedia(id) => Self::LoadDetail(id),
            UiCommand::LoadMore { page, .. } => Self::LoadHomeFeedPage { page },
            UiCommand::SetWatchStatus {
                media_id,
                status,
                progress,
            } => Self::SetWatchStatus {
                media_id,
                status,
                progress,
            },
            UiCommand::UpdateSettings(settings) => Self::UpdateSettings(Box::new(settings)),
        }
    }
}

/// Events emitted by [`crate::AppCore`] over a bounded `broadcast` channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreEvent {
    HomeUpdated(Arc<HomeSnapshot>),
    MediaLoaded(Arc<MediaDetail>),
    SearchLoaded(Arc<SearchResults>),
    CollectionUpdated(Arc<CollectionTable>),
    AiringLoaded(Arc<AiringTable>),
    ImageReady { key: ImageKey, path: Box<str> },
    CacheCleared(BlobStats),
    SettingsUpdated(Box<AppSettings>),
    NetHealthChanged(NetHealth),
    VideoSourcesLoaded {
        media_id: MediaId,
        translations: Box<[TranslationOption]>,
        episodes: Arc<EpisodeTable>,
    },
    StreamResolved {
        media_id: MediaId,
        episode: EpisodeNumber,
        stream: Box<ResolvedStream>,
    },
    DatasetSynced {
        titles_count: u32,
        pairs_count: u32,
    },
    ProxyDiagnostics(Box<ProxyDiagnostics>),
    WatchHistoryLoaded(Box<[WatchHistoryEntry]>),
    AuthStatusChanged(Box<AuthStatus>),
    AccountSynced(Box<AccountSyncSummary>),
    ThemesLoaded {
        media_id: MediaId,
        themes: Box<AnimeThemesList>,
    },
    HomeFeedPageLoaded(Arc<HomeFeedPage>),
    SpotlightLoaded(Arc<MediaDetail>),
    DownloadsUpdated(Box<[DownloadedEpisode]>),
    CommentsLoaded(Arc<ShikimoriCommentsPage>),
    CommentsFailed {
        media_id: MediaId,
        message: SmolStr,
    },
    SharedCollectionLoaded(Arc<SharedCollectionSnapshot>),
    SkipTimesLoaded {
        media_id: MediaId,
        episode: EpisodeNumber,
        skips: Box<EpisodeSkipTimes>,
    },
    EpisodeFlagsLoaded {
        media_id: MediaId,
        flags: Box<[EpisodeFlags]>,
    },
    RecommendationsLoaded(Arc<MediaCardTable>),
    LibraryInsightsLoaded(Box<LibraryInsights>),
    PendingSyncCountChanged(u32),
    WifiSyncStatusChanged(Arc<WifiSyncSnapshot>),
    WifiSyncCompleted(Box<WifiSyncSummary>),
    WatchPartyUpdated(Arc<WatchPartySnapshot>),
    WatchPartyPlaybackSync(Box<PartySyncDirective>),
    Error(SmolStr),
}

const _: () = assert!(std::mem::size_of::<CoreCommand>() <= 64);
const _: () = assert!(std::mem::size_of::<CoreEvent>() <= 48);
