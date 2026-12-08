use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

use crate::ids::{MediaId, ValidationError};
use crate::media::{ImageKey, MediaDetail, SearchFilter, ShelfKind, WatchStatus};
use crate::soa::{AiringTable, MediaCardTable};

/// Visible and preload index ranges reported by virtualized UI lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ViewportRange {
    pub surface_id: u16,
    pub visible_start: u32,
    pub visible_end: u32,
    pub preload_start: u32,
    pub preload_end: u32,
}

impl ViewportRange {
    pub fn new(
        surface_id: u16,
        visible_start: u32,
        visible_end: u32,
        preload_start: u32,
        preload_end: u32,
    ) -> Result<Self, ValidationError> {
        if visible_start > visible_end {
            return Err(ValidationError::OutOfRange(
                "visible_start",
                i64::from(visible_start),
            ));
        }
        if preload_start > preload_end {
            return Err(ValidationError::OutOfRange(
                "preload_start",
                i64::from(preload_start),
            ));
        }
        Ok(Self {
            surface_id,
            visible_start,
            visible_end,
            preload_start,
            preload_end,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NetHealth {
    pub online: bool,
    pub anilist_rate_limited: bool,
    pub retry_after_secs: u16,
    pub in_flight: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    pub prefer_russian_titles: bool,
    pub cover_cache_budget_mib: u16,
    pub max_concurrent_images: u8,
    pub preferred_quality: u16,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            prefer_russian_titles: true,
            cover_cache_budget_mib: 256,
            max_concurrent_images: 4,
            preferred_quality: 1080,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShelfSnapshot {
    pub kind: ShelfKind,
    pub title: SmolStr,
    pub cards: MediaCardTable,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeSnapshot {
    pub shelves: Box<[ShelfSnapshot]>,
    pub airing: AiringTable,
    pub net_health: NetHealth,
    pub from_cache: bool,
    pub generated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResults {
    pub query: SmolStr,
    pub cards: MediaCardTable,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UiCommand {
    LoadHome,
    RefreshHome,
    UpdateViewport(ViewportRange),
    Search(Box<SearchFilter>),
    OpenMedia(MediaId),
    LoadMore {
        shelf: ShelfKind,
        page: u16,
    },
    SetWatchStatus {
        media_id: MediaId,
        status: WatchStatus,
        progress: u16,
    },
    UpdateSettings(AppSettings),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UiEvent {
    HomeUpdated(Box<HomeSnapshot>),
    MediaLoaded(Box<MediaDetail>),
    SearchLoaded(Box<SearchResults>),
    ImageReady { key: ImageKey, path: Box<str> },
    NetHealthChanged(NetHealth),
    Error(SmolStr),
}

const _: () = assert!(std::mem::size_of::<UiCommand>() <= 32);
const _: () = assert!(std::mem::size_of::<UiEvent>() <= 32);
