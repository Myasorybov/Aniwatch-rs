use std::sync::Arc;

use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use smol_str::SmolStr;

use crate::ids::{EpisodeNumber, ImageId, MalId, MediaId, SafeImageUrl, Score100};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum WatchStatus {
    Watching = 0,
    Completed = 1,
    Paused = 2,
    Dropped = 3,
    Planning = 4,
    Repeating = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum MediaFormat {
    Tv = 0,
    TvShort = 1,
    Movie = 2,
    Special = 3,
    Ova = 4,
    Ona = 5,
    Music = 6,
    Unknown = 7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum MediaSeason {
    Winter = 0,
    Spring = 1,
    Summer = 2,
    Fall = 3,
}

/// Image resolution tier used for smallest-variant-first loading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ImageVariant {
    Thumb = 0,
    Cover = 1,
    Banner = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ImageKey {
    pub id: ImageId,
    pub variant: ImageVariant,
}

/// Priority level assigned by the viewport scheduler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum LoadPriority {
    Visible = 0,
    Preload = 1,
    Background = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ShelfKind {
    Airing = 0,
    Trending = 1,
    Top = 2,
    Genre = 3,
    Recommended = 4,
}

/// Compact card projection for virtualized shelves and catalog grids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaCard {
    pub id: MediaId,
    pub mal_id: Option<MalId>,
    pub title: SmolStr,
    pub thumb_url: Option<SafeImageUrl>,
    pub cover_url: Option<SafeImageUrl>,
    pub genres: Arc<[SmolStr]>,
    pub episodes: Option<u16>,
    pub year: Option<u16>,
    pub score: Option<Score100>,
    pub format: MediaFormat,
    pub watch_status: Option<WatchStatus>,
}

/// Related title reference on a `MediaDetail` page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedMedia {
    pub id: MediaId,
    pub mal_id: Option<MalId>,
    pub title: SmolStr,
    pub russian_title: Option<SmolStr>,
    pub relation: SmolStr,
    pub thumb_url: Option<SafeImageUrl>,
    pub cover_url: Option<SafeImageUrl>,
}

/// Character + voice actor card on a `MediaDetail` page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterCard {
    pub name: SmolStr,
    pub role: SmolStr,
    pub actor: Option<SmolStr>,
    pub image_url: Option<SafeImageUrl>,
}

/// User comment from a Shikimori anime discussion topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShikimoriComment {
    pub id: u64,
    pub author: SmolStr,
    pub avatar_url: Option<SafeImageUrl>,
    pub body: Box<str>,
    pub created_at_sec: i64,
    pub is_offtopic: bool,
    pub is_summary: bool,
    pub has_spoiler: bool,
}

/// Paginated Shikimori comments response for a media item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShikimoriCommentsPage {
    pub media_id: MediaId,
    pub mal_id: Option<MalId>,
    pub topic_id: Option<u32>,
    pub page: u16,
    pub desc: bool,
    pub has_more: bool,
    pub comments: Box<[ShikimoriComment]>,
}

/// Full media details loaded on demand when opening a title page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaDetail {
    pub card: MediaCard,
    pub native_title: Option<SmolStr>,
    pub russian_title: Option<SmolStr>,
    pub banner_url: Option<SafeImageUrl>,
    pub description: Box<str>,
    pub studios: SmallVec<[SmolStr; 4]>,
    pub tags: Box<[SmolStr]>,
    pub duration_mins: Option<u16>,
    pub season: Option<MediaSeason>,
    pub is_adult: bool,
    pub shiki_score: Option<Score100>,
    pub related: Box<[RelatedMedia]>,
    pub characters: Box<[CharacterCard]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionEntry {
    pub media_id: MediaId,
    pub mal_id: Option<MalId>,
    pub status: WatchStatus,
    pub progress: u16,
    pub score: Option<Score100>,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiringEntry {
    pub media_id: MediaId,
    pub episode: EpisodeNumber,
    pub airing_at_sec: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum CatalogSort {
    #[default]
    Popularity = 0,
    Score = 1,
    Trending = 2,
    Newest = 3,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchFilter {
    pub query: SmolStr,
    pub format: Option<MediaFormat>,
    pub season: Option<MediaSeason>,
    pub year: Option<u16>,
    pub genres: SmallVec<[SmolStr; 4]>,
    #[serde(default)]
    pub studio: Option<SmolStr>,
    pub page: u16,
    #[serde(default)]
    pub sort: CatalogSort,
}

const _: () = assert!(std::mem::size_of::<CatalogSort>() == 1);
const _: () = assert!(std::mem::size_of::<ImageKey>() <= 8);
const _: () = assert!(std::mem::size_of::<MediaCard>() <= 112);
