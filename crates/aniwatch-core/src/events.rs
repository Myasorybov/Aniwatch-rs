use aniwatch_net::ProxySettings;
use aniwatch_store::BlobStats;
use aniwatch_types::soa::{AiringTable, CollectionTable, EpisodeTable};
use aniwatch_types::video::{
    ResolvedStream, TranslationOption, VideoQuality, VideoSourceKind, WatchHistoryEntry,
};
use aniwatch_types::{
    AppSettings, CollectionEntry, EpisodeNumber, HomeSnapshot, ImageKey, MalId, MediaDetail,
    MediaId, NetHealth, ProxyDiagnostics, SafeImageUrl, SearchFilter, SearchResults, UiCommand,
    ViewportRange, WatchStatus,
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
    LoadWatchHistory,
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
            UiCommand::LoadMore { .. } => Self::RefreshHome,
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
    HomeUpdated(Box<HomeSnapshot>),
    MediaLoaded(Box<MediaDetail>),
    SearchLoaded(Box<SearchResults>),
    CollectionUpdated(Box<CollectionTable>),
    AiringLoaded(Box<AiringTable>),
    ImageReady { key: ImageKey, path: Box<str> },
    CacheCleared(BlobStats),
    SettingsUpdated(Box<AppSettings>),
    NetHealthChanged(NetHealth),
    VideoSourcesLoaded {
        media_id: MediaId,
        translations: Box<[TranslationOption]>,
        episodes: Box<EpisodeTable>,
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
    Error(SmolStr),
}

const _: () = assert!(std::mem::size_of::<CoreCommand>() <= 64);
const _: () = assert!(std::mem::size_of::<CoreEvent>() <= 48);
