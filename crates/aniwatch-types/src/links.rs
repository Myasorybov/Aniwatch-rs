use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

use crate::ids::{MalId, MediaId, Score100};
use crate::media::{MediaCard, WatchStatus};
use crate::watch_party::WatchPartyInvite;

/// Compact entry encoded inside a shareable collection magic link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedCollectionEntry {
    pub media_id: MediaId,
    pub mal_id: Option<MalId>,
    pub status: WatchStatus,
    pub progress: u16,
    pub score: Option<Score100>,
}

/// Decoded payload of a shared collection magic link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedCollectionPayload {
    pub title: SmolStr,
    pub entries: Box<[SharedCollectionEntry]>,
}

/// Parsed target of an Aniwatch magic link (`https://...` or `aniwatch://...`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MagicLink {
    Anime {
        media_id: MediaId,
        mal_id: Option<MalId>,
    },
    Collection(SharedCollectionPayload),
    WatchParty(WatchPartyInvite),
}

/// A shared collection entry enriched with fetched card metadata (when available).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedCollectionItem {
    pub entry: SharedCollectionEntry,
    pub card: Option<MediaCard>,
    pub russian_title: Option<SmolStr>,
}

/// Resolved preview snapshot for a shared collection magic link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedCollectionSnapshot {
    pub title: SmolStr,
    pub source_url: Box<str>,
    pub items: Box<[SharedCollectionItem]>,
}
