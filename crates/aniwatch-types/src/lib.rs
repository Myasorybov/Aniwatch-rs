//! Core domain types, validated newtypes, SoA tables, and UI/Core contracts for Aniwatch-rs.

pub mod ids;
pub mod media;
pub mod soa;
pub mod ui;
pub mod video;

pub use ids::{
    EpisodeNumber, ImageId, MalId, MediaId, SafeImageUrl, Score100, ValidationError,
};
pub use media::{
    AiringEntry, CharacterCard, CollectionEntry, ImageKey, ImageVariant, LoadPriority, MediaCard,
    MediaDetail, MediaFormat, MediaSeason, RelatedMedia, SearchFilter, ShelfKind, WatchStatus,
};
pub use soa::{
    AiringRef, AiringTable, CollectionRef, CollectionTable, EpisodeRef, EpisodeTable,
    MediaCardRef, MediaCardTable,
};
pub use ui::{
    AppSettings, CatalogSource, HomeSnapshot, NetHealth, ProxyDiagnostics, SearchResults,
    ServiceProbe, ShelfSnapshot, ThemeSkin, UiCommand, UiEvent, ViewportRange,
};
pub use video::{
    ResolvedStream, TranslationOption, VideoQuality, VideoSourceKind, WatchHistoryEntry,
    WatchPosition,
};
