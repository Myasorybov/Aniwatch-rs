use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

use crate::ids::{EpisodeNumber, MediaId, SafeImageUrl};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum VideoSourceKind {
    Aniliberty = 0,
    Kodik = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum VideoQuality {
    Q480 = 0,
    Q720 = 1,
    Q1080 = 2,
}

impl VideoQuality {
    #[inline]
    pub const fn height_px(self) -> u16 {
        match self {
            Self::Q480 => 480,
            Self::Q720 => 720,
            Self::Q1080 => 1080,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationOption {
    pub id: SmolStr,
    pub title: SmolStr,
    pub kind: VideoSourceKind,
    pub episodes_count: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedStream {
    pub url: SafeImageUrl,
    pub quality: VideoQuality,
    pub source: VideoSourceKind,
    pub referer: Option<Box<str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchPosition {
    pub media_id: MediaId,
    pub episode: EpisodeNumber,
    pub position_sec: u32,
    pub duration_sec: u32,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchHistoryEntry {
    pub media_id: MediaId,
    pub episode: EpisodeNumber,
    pub position_sec: u32,
    pub duration_sec: u32,
    pub updated_at_ms: u64,
    pub title: SmolStr,
    pub russian_title: Option<SmolStr>,
    pub thumb_url: Option<SafeImageUrl>,
}

const _: () = assert!(std::mem::size_of::<VideoSourceKind>() == 1);
const _: () = assert!(std::mem::size_of::<VideoQuality>() == 1);
const _: () = assert!(std::mem::size_of::<WatchPosition>() <= 24);
const _: () = assert!(std::mem::size_of::<TranslationOption>() <= 64);
const _: () = assert!(std::mem::size_of::<ResolvedStream>() <= 40);
