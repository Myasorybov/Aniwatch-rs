//! Core domain types, validated newtypes, SoA tables, and UI/Core contracts for Aniwatch-rs.

pub mod auth;
pub mod ids;
pub mod media;
pub mod soa;
pub mod ui;
pub mod video;

pub use auth::{
    AccountProfile, AccountSyncSummary, AuthStatus, ConnectAccountRequest, OAuthProvider,
};
pub use ids::{
    EpisodeNumber, ImageId, MalId, MediaId, OAuthToken, SafeImageUrl, Score100, ValidationError,
};
pub use media::{
    AiringEntry, CatalogSort, CharacterCard, CollectionEntry, ImageKey, ImageVariant,
    LoadPriority, MediaCard, MediaDetail, MediaFormat, MediaSeason, RelatedMedia, SearchFilter,
    ShelfKind, ShikimoriComment, ShikimoriCommentsPage, WatchStatus,
};
pub use soa::{
    AiringRef, AiringTable, CollectionRef, CollectionTable, EpisodeRef, EpisodeTable,
    MediaCardRef, MediaCardTable,
};
pub use ui::{
    diff_viewport_into, season_and_year_from_unix_secs, select_spotlight_ids, splitmix64,
    AppSettings, CatalogSource, HomeFeedPage, HomeSnapshot, NetHealth, PlayerUpscaleMode,
    ProxyDiagnostics, SearchResults, ServiceProbe, ShelfSnapshot, ThemeSkin, UiCommand, UiEvent,
    ViewportRange, SPOTLIGHT_LIMIT, SPOTLIGHT_MIN_SCORE,
};
pub use video::{
    AnimeThemesList, DownloadEpisodeRequest, DownloadStatus, DownloadedEpisode, ResolvedStream,
    ThemeItem, ThemeKind, TranslationOption, VideoQuality, VideoSourceKind, WatchHistoryEntry,
    WatchPosition,
};
