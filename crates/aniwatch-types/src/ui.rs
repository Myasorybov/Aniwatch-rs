use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use smol_str::SmolStr;

use crate::ids::{MediaId, ValidationError};
use crate::media::{ImageKey, MediaDetail, MediaSeason, SearchFilter, ShelfKind, WatchStatus};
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

/// Computes indices leaving the previous viewport (`cancel_out`), newly visible indices
/// (`visible_out`), and newly preloaded non-visible indices (`preload_out`) using caller-owned
/// reusable buffers with zero heap allocations once capacities are warmed.
pub fn diff_viewport_into(
    prev: ViewportRange,
    next: ViewportRange,
    cancel_out: &mut Vec<u32>,
    visible_out: &mut Vec<u32>,
    preload_out: &mut Vec<u32>,
) {
    cancel_out.clear();
    visible_out.clear();
    preload_out.clear();

    if prev.surface_id != next.surface_id {
        for idx in prev.preload_start..prev.preload_end {
            cancel_out.push(idx);
        }
        for idx in prev.visible_start..prev.visible_end {
            if idx < prev.preload_start || idx >= prev.preload_end {
                cancel_out.push(idx);
            }
        }
        for idx in next.visible_start..next.visible_end {
            visible_out.push(idx);
        }
        for idx in next.preload_start..next.preload_end {
            if idx < next.visible_start || idx >= next.visible_end {
                preload_out.push(idx);
            }
        }
        return;
    }

    let in_range = |idx: u32, start: u32, end: u32| idx >= start && idx < end;

    // Indices in prev (visible or preload) that are no longer in next (visible or preload).
    // When the two prev intervals overlap or touch, scan the single contiguous span;
    // when disjoint, scan each interval separately to avoid iterating huge empty gaps.
    let disjoint = prev.visible_end < prev.preload_start || prev.preload_end < prev.visible_start;
    if !disjoint {
        let prev_min = prev.visible_start.min(prev.preload_start);
        let prev_max = prev.visible_end.max(prev.preload_end);
        for idx in prev_min..prev_max {
            let in_next = in_range(idx, next.visible_start, next.visible_end)
                || in_range(idx, next.preload_start, next.preload_end);
            if !in_next {
                cancel_out.push(idx);
            }
        }
    } else {
        for idx in prev.visible_start..prev.visible_end {
            if !in_range(idx, next.visible_start, next.visible_end)
                && !in_range(idx, next.preload_start, next.preload_end)
            {
                cancel_out.push(idx);
            }
        }
        for idx in prev.preload_start..prev.preload_end {
            if !in_range(idx, next.visible_start, next.visible_end)
                && !in_range(idx, next.preload_start, next.preload_end)
            {
                cancel_out.push(idx);
            }
        }
    }

    // Newly visible indices (not previously visible).
    for idx in next.visible_start..next.visible_end {
        if !in_range(idx, prev.visible_start, prev.visible_end) {
            visible_out.push(idx);
        }
    }

    // Newly preloaded indices (outside next.visible and outside prev preload/visible).
    for idx in next.preload_start..next.preload_end {
        if !in_range(idx, next.visible_start, next.visible_end)
            && !in_range(idx, prev.visible_start, prev.visible_end)
            && !in_range(idx, prev.preload_start, prev.preload_end)
        {
            preload_out.push(idx);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum CatalogSource {
    #[default]
    Auto = 0,
    AniList = 1,
    Shikimori = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ThemeSkin {
    Dark = 0,
    Light = 1,
    #[default]
    Amoled = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum PlayerUpscaleMode {
    Off = 0,
    #[default]
    HighQuality = 1,
    Anime4kFast = 2,
    Anime4kQuality = 3,
    Anime4kDenoise = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NetHealth {
    pub online: bool,
    pub anilist_rate_limited: bool,
    pub anilist_blocked: bool,
    pub active_source: CatalogSource,
    pub retry_after_secs: u16,
    pub in_flight: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceProbe {
    pub name: SmolStr,
    pub ok: bool,
    pub latency_ms: u16,
    pub detail: SmolStr,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyDiagnostics {
    pub probes: SmallVec<[ServiceProbe; 4]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    pub prefer_russian_titles: bool,
    pub enable_ncnn_upscale: bool,
    pub auto_skip_opening: bool,
    pub auto_next_episode: bool,
    pub cover_cache_budget_mib: u16,
    pub max_concurrent_images: u8,
    pub preferred_quality: u16,
    pub catalog_source: CatalogSource,
    pub theme_skin: ThemeSkin,
    pub player_upscale: PlayerUpscaleMode,
    pub censorship_enabled: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            prefer_russian_titles: true,
            enable_ncnn_upscale: true,
            auto_skip_opening: false,
            auto_next_episode: true,
            cover_cache_budget_mib: 256,
            max_concurrent_images: 8,
            preferred_quality: 1080,
            catalog_source: CatalogSource::Auto,
            theme_skin: ThemeSkin::Amoled,
            player_upscale: PlayerUpscaleMode::HighQuality,
            censorship_enabled: true,
        }
    }
}

const _: () = assert!(std::mem::size_of::<CatalogSource>() == 1);
const _: () = assert!(std::mem::size_of::<ThemeSkin>() == 1);
const _: () = assert!(std::mem::size_of::<PlayerUpscaleMode>() == 1);
const _: () = assert!(std::mem::size_of::<NetHealth>() <= 12);
const _: () = assert!(std::mem::size_of::<AppSettings>() <= 16);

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
    #[serde(default)]
    pub page: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeFeedPage {
    pub page: u16,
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

pub const SPOTLIGHT_MIN_SCORE: u8 = 60;
pub const SPOTLIGHT_LIMIT: usize = 8;

/// SplitMix64 mixing step used for deterministic Spotlight rotation.
#[inline]
#[must_use]
pub const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Computes `(MediaSeason, year)` from a UTC Unix timestamp in seconds using standard anime quarters.
#[must_use]
pub const fn season_and_year_from_unix_secs(secs: u64) -> (MediaSeason, u16) {
    let days = (secs / 86_400) as i64;
    // Howard Hinnant's civil-from-days algorithm (exact leap years).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + if m <= 2 { 1 } else { 0 }) as u16;
    let season = match m {
        1..=3 => MediaSeason::Winter,
        4..=6 => MediaSeason::Spring,
        7..=9 => MediaSeason::Summer,
        _ => MediaSeason::Fall,
    };
    (season, year)
}

/// Selects up to `limit` distinct `MediaId`s for the Home Spotlight carousel.
///
/// Prioritizes newly releasing (`ShelfKind::Airing`, release year `>= current_year - 1`) anime
/// rated above 6.0 (`score > 60`), falling back cleanly through lower tiers when sparse.
/// When `seed != 0`, each tier is shuffled and entries not in `avoid_ids` come first.
#[must_use]
pub fn select_spotlight_ids(
    shelves: &[ShelfSnapshot],
    current_year: u16,
    seed: u64,
    avoid_ids: &[MediaId],
    limit: usize,
) -> Vec<MediaId> {
    if limit == 0 || shelves.is_empty() {
        return Vec::new();
    }
    let recent_min_year = current_year.saturating_sub(1);
    let mut seen = Vec::<MediaId>::new();
    let mut tiers: [Vec<MediaId>; 6] = Default::default();

    // Process Airing shelves first so ongoing shows claim duplicates before Trending/Top.
    for airing_pass in [true, false] {
        for shelf in shelves {
            let is_airing = shelf.kind == ShelfKind::Airing;
            if is_airing != airing_pass {
                continue;
            }
            let cards = &shelf.cards;
            for i in 0..cards.len() {
                let id = cards.ids[i];
                if seen.contains(&id) {
                    continue;
                }
                seen.push(id);

                let good_score = cards.scores[i].is_some_and(|s| s.get() > SPOTLIGHT_MIN_SCORE);
                let is_new = cards.years[i].is_some_and(|y| y >= recent_min_year);
                let tier = match (is_airing, good_score, is_new) {
                    (true, true, true) => 0,
                    (true, true, false) => 1,
                    (false, true, true) => 2,
                    (false, true, false) => 3,
                    (true, false, _) => 4,
                    (false, false, _) => 5,
                };
                tiers[tier].push(id);
            }
        }
    }

    let mut out = Vec::with_capacity(limit);
    for (idx, tier) in tiers.iter_mut().enumerate() {
        if out.len() >= limit {
            break;
        }
        if tier.is_empty() {
            continue;
        }
        if seed != 0 {
            let mut state = splitmix64(seed ^ (idx as u64).wrapping_add(1));
            for i in (1..tier.len()).rev() {
                state = splitmix64(state);
                let j = (state as usize) % (i + 1);
                tier.swap(i, j);
            }
            if !avoid_ids.is_empty() {
                let mut unseen = Vec::with_capacity(tier.len());
                let mut repeated = Vec::new();
                for &id in tier.iter() {
                    if avoid_ids.contains(&id) {
                        repeated.push(id);
                    } else {
                        unseen.push(id);
                    }
                }
                *tier = unseen;
                tier.extend(repeated);
            }
        }
        let remaining = limit - out.len();
        out.extend(tier.iter().copied().take(remaining));
    }
    out
}

const _: () = assert!(std::mem::size_of::<UiCommand>() <= 32);
const _: () = assert!(std::mem::size_of::<UiEvent>() <= 32);
