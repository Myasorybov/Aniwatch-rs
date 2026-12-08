//! Core domain types, validated newtypes, and UI/Core contracts for Aniwatch-rs.

pub mod ids;
pub mod media;
pub mod ui;

pub use ids::{
    EpisodeNumber, ImageId, MalId, MediaId, SafeImageUrl, Score100, ValidationError,
};
pub use media::{
    AiringEntry, CollectionEntry, ImageKey, ImageVariant, LoadPriority, MediaCard, MediaDetail,
    MediaFormat, MediaSeason, SearchFilter, ShelfKind, WatchStatus,
};
pub use ui::{
    AppSettings, HomeSnapshot, NetHealth, SearchResults, ShelfSnapshot, UiCommand, UiEvent,
    ViewportRange,
};
