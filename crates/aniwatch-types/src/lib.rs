//! Core domain types, validated newtypes, SoA tables, and UI/Core contracts for Aniwatch-rs.

pub mod auth;
pub mod ids;
pub mod links;
pub mod media;
pub mod soa;
pub mod ui;
pub mod video;
pub mod watch_party;
pub mod wifi_sync;

pub use auth::{
    AccountProfile, AccountSyncSummary, AuthStatus, ConnectAccountRequest, OAuthProvider,
};
pub use ids::{
    EpisodeNumber, ImageId, MalId, MediaId, OAuthToken, SafeImageUrl, Score100, ValidationError,
};
pub use links::{
    MagicLink, SharedCollectionEntry, SharedCollectionItem, SharedCollectionPayload,
    SharedCollectionSnapshot,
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
    AiringNotification, AnimeThemesList, DownloadEpisodeRequest, DownloadStatus,
    DownloadedEpisode, EpisodeFlags, EpisodeSkipTimes, LibraryInsights, ResolvedStream,
    SkipSegment, ThemeItem, ThemeKind, TranslationOption, VideoQuality, VideoSourceKind,
    WatchHistoryEntry, WatchPosition,
};
pub use watch_party::{
    CreateWatchPartyRequest, JoinWatchPartyRequest, PartyChatMessage, PartyConnectionPath,
    PartyConnectionState, PartyControlMode, PartyMediaTarget, PartyMember, PartyPlaybackAction,
    PartyPlaybackState, PartyRole, PartySyncDirective, WatchPartyInvite, WatchPartySnapshot,
    MAX_PARTY_CHAT_BYTES, MAX_PARTY_CHAT_MESSAGES, MAX_PARTY_DIRECT_ADDRS, MAX_PARTY_MEMBERS,
    MAX_PARTY_NICKNAME_BYTES,
};
pub use wifi_sync::{
    PortablePlayerPrefs, WifiDevicePlatform, WifiDiscoveredPeer, WifiPairedPeer,
    WifiPairingSession, WifiPin, WifiSyncConfig, WifiSyncSnapshot, WifiSyncSummary,
    WifiTransferProgress,
};

/// Unix time in milliseconds for persisted timestamps and cache expiry.
#[must_use]
pub fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
