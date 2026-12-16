use std::ops::Range;
use std::sync::Arc;

use serde::de;
use serde::{Deserialize, Deserializer, Serialize};
use smol_str::SmolStr;

use crate::ids::{EpisodeNumber, MalId, MediaId, SafeImageUrl, Score100};
use crate::media::{CollectionEntry, MediaCard, MediaFormat, WatchStatus};

#[inline]
fn pick_display_title<'a>(
    title: &'a str,
    russian_title: Option<&'a str>,
    prefer_russian: bool,
) -> &'a str {
    if prefer_russian {
        if let Some(ru) = russian_title {
            if !ru.is_empty() {
                return ru;
            }
        }
    }
    title
}

/// Borrowed zero-copy view of a single row in `MediaCardTable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaCardRef<'a> {
    pub id: MediaId,
    pub mal_id: Option<MalId>,
    pub episodes: Option<u16>,
    pub year: Option<u16>,
    pub score: Option<Score100>,
    pub format: MediaFormat,
    pub watch_status: Option<WatchStatus>,
    pub title: &'a str,
    pub russian_title: Option<&'a str>,
    pub thumb_url: Option<&'a SafeImageUrl>,
    pub cover_url: Option<&'a SafeImageUrl>,
    pub genres: &'a [SmolStr],
}

impl<'a> MediaCardRef<'a> {
    #[inline]
    pub fn display_title(&self, prefer_russian: bool) -> &'a str {
        pick_display_title(self.title, self.russian_title, prefer_russian)
    }
}

/// Struct-of-Arrays table for media cards: dense hot scalar columns separated from cold strings/URLs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct MediaCardTable {
    // Hot scalar columns
    pub ids: Vec<MediaId>,
    pub mal_ids: Vec<Option<MalId>>,
    pub episodes: Vec<Option<u16>>,
    pub years: Vec<Option<u16>>,
    pub scores: Vec<Option<Score100>>,
    pub formats: Vec<MediaFormat>,
    pub watch_statuses: Vec<Option<WatchStatus>>,

    // Cold string/URL columns
    pub titles: Vec<SmolStr>,
    pub russian_titles: Vec<Option<SmolStr>>,
    pub thumb_urls: Vec<Option<SafeImageUrl>>,
    pub cover_urls: Vec<Option<SafeImageUrl>>,
    pub genres: Vec<Arc<[SmolStr]>>,
}

impl MediaCardTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            ids: Vec::with_capacity(cap),
            mal_ids: Vec::with_capacity(cap),
            episodes: Vec::with_capacity(cap),
            years: Vec::with_capacity(cap),
            scores: Vec::with_capacity(cap),
            formats: Vec::with_capacity(cap),
            watch_statuses: Vec::with_capacity(cap),
            titles: Vec::with_capacity(cap),
            russian_titles: Vec::with_capacity(cap),
            thumb_urls: Vec::with_capacity(cap),
            cover_urls: Vec::with_capacity(cap),
            genres: Vec::with_capacity(cap),
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn clear(&mut self) {
        self.ids.clear();
        self.mal_ids.clear();
        self.episodes.clear();
        self.years.clear();
        self.scores.clear();
        self.formats.clear();
        self.watch_statuses.clear();
        self.titles.clear();
        self.russian_titles.clear();
        self.thumb_urls.clear();
        self.cover_urls.clear();
        self.genres.clear();
    }

    pub fn push(&mut self, card: MediaCard, russian_title: Option<SmolStr>) {
        self.ids.push(card.id);
        self.mal_ids.push(card.mal_id);
        self.episodes.push(card.episodes);
        self.years.push(card.year);
        self.scores.push(card.score);
        self.formats.push(card.format);
        self.watch_statuses.push(card.watch_status);
        self.titles.push(card.title);
        self.russian_titles.push(russian_title);
        self.thumb_urls.push(card.thumb_url);
        self.cover_urls.push(card.cover_url);
        self.genres.push(card.genres);
        self.debug_assert_invariants();
    }

    pub fn from_cards(cards: impl IntoIterator<Item = MediaCard>) -> Self {
        let iter = cards.into_iter();
        let (lower, _) = iter.size_hint();
        let mut table = Self::with_capacity(lower);
        for card in iter {
            table.push(card, None);
        }
        table
    }

    #[inline]
    pub fn get(&self, idx: usize) -> Option<MediaCardRef<'_>> {
        if idx >= self.ids.len() {
            return None;
        }
        Some(MediaCardRef {
            id: self.ids[idx],
            mal_id: self.mal_ids[idx],
            episodes: self.episodes[idx],
            year: self.years[idx],
            score: self.scores[idx],
            format: self.formats[idx],
            watch_status: self.watch_statuses[idx],
            title: self.titles[idx].as_str(),
            russian_title: self.russian_titles[idx].as_deref(),
            thumb_url: self.thumb_urls[idx].as_ref(),
            cover_url: self.cover_urls[idx].as_ref(),
            genres: &self.genres[idx],
        })
    }

    pub fn to_card(&self, idx: usize) -> Option<MediaCard> {
        if idx >= self.ids.len() {
            return None;
        }
        Some(MediaCard {
            id: self.ids[idx],
            mal_id: self.mal_ids[idx],
            title: self.titles[idx].clone(),
            thumb_url: self.thumb_urls[idx].clone(),
            cover_url: self.cover_urls[idx].clone(),
            genres: Arc::clone(&self.genres[idx]),
            episodes: self.episodes[idx],
            year: self.years[idx],
            score: self.scores[idx],
            format: self.formats[idx],
            watch_status: self.watch_statuses[idx],
        })
    }

    /// Returns a clamped slice of `MediaId`s for the requested range without touching cold columns.
    #[inline]
    pub fn ids_slice(&self, range: Range<usize>) -> &[MediaId] {
        let len = self.ids.len();
        let start = range.start.min(len);
        let end = range.end.min(len).max(start);
        &self.ids[start..end]
    }

    /// Filters row indices using only hot scalar columns into a caller-provided buffer.
    pub fn filter_indices_into(
        &self,
        format: Option<MediaFormat>,
        min_score: Option<Score100>,
        status: Option<WatchStatus>,
        out: &mut Vec<usize>,
    ) {
        out.clear();
        let len = self.ids.len();
        for i in 0..len {
            if let Some(fmt) = format {
                if self.formats[i] != fmt {
                    continue;
                }
            }
            if let Some(min) = min_score {
                match self.scores[i] {
                    Some(s) if s.get() >= min.get() => {}
                    _ => continue,
                }
            }
            if let Some(st) = status {
                if self.watch_statuses[i] != Some(st) {
                    continue;
                }
            }
            out.push(i);
        }
    }

    /// Filters row indices using only hot scalar columns.
    pub fn filter_indices(
        &self,
        format: Option<MediaFormat>,
        min_score: Option<Score100>,
        status: Option<WatchStatus>,
    ) -> Vec<usize> {
        let mut out = Vec::new();
        self.filter_indices_into(format, min_score, status, &mut out);
        out
    }

    pub fn set_watch_status(&mut self, media_id: MediaId, status: Option<WatchStatus>) -> bool {
        if let Some(idx) = self.ids.iter().position(|&id| id == media_id) {
            self.watch_statuses[idx] = status;
            true
        } else {
            false
        }
    }

    pub fn set_russian_title(&mut self, idx: usize, title: Option<SmolStr>) {
        if idx < self.russian_titles.len() {
            self.russian_titles[idx] = title;
        }
    }

    pub fn assert_invariants(&self) {
        let n = self.ids.len();
        assert_eq!(self.mal_ids.len(), n);
        assert_eq!(self.episodes.len(), n);
        assert_eq!(self.years.len(), n);
        assert_eq!(self.scores.len(), n);
        assert_eq!(self.formats.len(), n);
        assert_eq!(self.watch_statuses.len(), n);
        assert_eq!(self.titles.len(), n);
        assert_eq!(self.russian_titles.len(), n);
        assert_eq!(self.thumb_urls.len(), n);
        assert_eq!(self.cover_urls.len(), n);
        assert_eq!(self.genres.len(), n);
    }

    #[inline]
    fn debug_assert_invariants(&self) {
        #[cfg(debug_assertions)]
        self.assert_invariants();
    }
}

impl<'de> Deserialize<'de> for MediaCardTable {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct RawMediaCardTable {
            ids: Vec<MediaId>,
            mal_ids: Vec<Option<MalId>>,
            episodes: Vec<Option<u16>>,
            years: Vec<Option<u16>>,
            scores: Vec<Option<Score100>>,
            formats: Vec<MediaFormat>,
            watch_statuses: Vec<Option<WatchStatus>>,
            titles: Vec<SmolStr>,
            russian_titles: Vec<Option<SmolStr>>,
            thumb_urls: Vec<Option<SafeImageUrl>>,
            cover_urls: Vec<Option<SafeImageUrl>>,
            genres: Vec<Arc<[SmolStr]>>,
        }

        let raw = RawMediaCardTable::deserialize(deserializer)?;
        let n = raw.ids.len();
        if raw.mal_ids.len() != n
            || raw.episodes.len() != n
            || raw.years.len() != n
            || raw.scores.len() != n
            || raw.formats.len() != n
            || raw.watch_statuses.len() != n
            || raw.titles.len() != n
            || raw.russian_titles.len() != n
            || raw.thumb_urls.len() != n
            || raw.cover_urls.len() != n
            || raw.genres.len() != n
        {
            return Err(de::Error::custom("mismatched MediaCardTable column lengths"));
        }
        Ok(Self {
            ids: raw.ids,
            mal_ids: raw.mal_ids,
            episodes: raw.episodes,
            years: raw.years,
            scores: raw.scores,
            formats: raw.formats,
            watch_statuses: raw.watch_statuses,
            titles: raw.titles,
            russian_titles: raw.russian_titles,
            thumb_urls: raw.thumb_urls,
            cover_urls: raw.cover_urls,
            genres: raw.genres,
        })
    }
}

/// Borrowed zero-copy view of a single row in `CollectionTable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollectionRef<'a> {
    pub media_id: MediaId,
    pub mal_id: Option<MalId>,
    pub status: WatchStatus,
    pub progress: u16,
    pub score: Option<Score100>,
    pub updated_at_ms: u64,
    pub episodes: Option<u16>,
    pub title: &'a str,
    pub russian_title: Option<&'a str>,
    pub thumb_url: Option<&'a SafeImageUrl>,
}

impl<'a> CollectionRef<'a> {
    #[inline]
    pub fn display_title(&self, prefer_russian: bool) -> &'a str {
        pick_display_title(self.title, self.russian_title, prefer_russian)
    }
}

/// Struct-of-Arrays table for user collection entries + joined display columns.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CollectionTable {
    // Hot scalar columns
    pub media_ids: Vec<MediaId>,
    pub mal_ids: Vec<Option<MalId>>,
    pub statuses: Vec<WatchStatus>,
    pub progress: Vec<u16>,
    pub scores: Vec<Option<Score100>>,
    pub updated_at_ms: Vec<u64>,
    pub episodes: Vec<Option<u16>>,

    // Cold display columns
    pub titles: Vec<SmolStr>,
    pub russian_titles: Vec<Option<SmolStr>>,
    pub thumb_urls: Vec<Option<SafeImageUrl>>,
}

impl CollectionTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            media_ids: Vec::with_capacity(cap),
            mal_ids: Vec::with_capacity(cap),
            statuses: Vec::with_capacity(cap),
            progress: Vec::with_capacity(cap),
            scores: Vec::with_capacity(cap),
            updated_at_ms: Vec::with_capacity(cap),
            episodes: Vec::with_capacity(cap),
            titles: Vec::with_capacity(cap),
            russian_titles: Vec::with_capacity(cap),
            thumb_urls: Vec::with_capacity(cap),
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.media_ids.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.media_ids.is_empty()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push(
        &mut self,
        entry: &CollectionEntry,
        episodes: Option<u16>,
        title: SmolStr,
        russian_title: Option<SmolStr>,
        thumb_url: Option<SafeImageUrl>,
    ) {
        self.media_ids.push(entry.media_id);
        self.mal_ids.push(entry.mal_id);
        self.statuses.push(entry.status);
        self.progress.push(entry.progress);
        self.scores.push(entry.score);
        self.updated_at_ms.push(entry.updated_at_ms);
        self.episodes.push(episodes);
        self.titles.push(title);
        self.russian_titles.push(russian_title);
        self.thumb_urls.push(thumb_url);
        #[cfg(debug_assertions)]
        self.assert_invariants();
    }

    #[inline]
    pub fn get(&self, idx: usize) -> Option<CollectionRef<'_>> {
        if idx >= self.media_ids.len() {
            return None;
        }
        Some(CollectionRef {
            media_id: self.media_ids[idx],
            mal_id: self.mal_ids[idx],
            status: self.statuses[idx],
            progress: self.progress[idx],
            score: self.scores[idx],
            updated_at_ms: self.updated_at_ms[idx],
            episodes: self.episodes[idx],
            title: self.titles[idx].as_str(),
            russian_title: self.russian_titles[idx].as_deref(),
            thumb_url: self.thumb_urls[idx].as_ref(),
        })
    }

    pub fn to_entry(&self, idx: usize) -> Option<CollectionEntry> {
        if idx >= self.media_ids.len() {
            return None;
        }
        Some(CollectionEntry {
            media_id: self.media_ids[idx],
            mal_id: self.mal_ids[idx],
            status: self.statuses[idx],
            progress: self.progress[idx],
            score: self.scores[idx],
            updated_at_ms: self.updated_at_ms[idx],
        })
    }

    /// Filters row indices matching `status` into a caller-provided buffer.
    pub fn filter_by_status_into(&self, status: Option<WatchStatus>, out: &mut Vec<usize>) {
        out.clear();
        match status {
            None => out.extend(0..self.media_ids.len()),
            Some(target) => {
                for (i, &st) in self.statuses.iter().enumerate() {
                    if st == target {
                        out.push(i);
                    }
                }
            }
        }
    }

    /// Returns row indices matching `status` (or all indices if `None`) scanning only `statuses`.
    pub fn filter_by_status(&self, status: Option<WatchStatus>) -> Vec<usize> {
        let mut out = Vec::new();
        self.filter_by_status_into(status, &mut out);
        out
    }

    #[inline]
    pub fn find_index(&self, media_id: MediaId) -> Option<usize> {
        self.media_ids.iter().position(|&id| id == media_id)
    }

    pub fn assert_invariants(&self) {
        let n = self.media_ids.len();
        assert_eq!(self.mal_ids.len(), n);
        assert_eq!(self.statuses.len(), n);
        assert_eq!(self.progress.len(), n);
        assert_eq!(self.scores.len(), n);
        assert_eq!(self.updated_at_ms.len(), n);
        assert_eq!(self.episodes.len(), n);
        assert_eq!(self.titles.len(), n);
        assert_eq!(self.russian_titles.len(), n);
        assert_eq!(self.thumb_urls.len(), n);
    }
}

impl<'de> Deserialize<'de> for CollectionTable {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct RawCollectionTable {
            media_ids: Vec<MediaId>,
            mal_ids: Vec<Option<MalId>>,
            statuses: Vec<WatchStatus>,
            progress: Vec<u16>,
            scores: Vec<Option<Score100>>,
            updated_at_ms: Vec<u64>,
            episodes: Vec<Option<u16>>,
            titles: Vec<SmolStr>,
            russian_titles: Vec<Option<SmolStr>>,
            thumb_urls: Vec<Option<SafeImageUrl>>,
        }

        let raw = RawCollectionTable::deserialize(deserializer)?;
        let n = raw.media_ids.len();
        if raw.mal_ids.len() != n
            || raw.statuses.len() != n
            || raw.progress.len() != n
            || raw.scores.len() != n
            || raw.updated_at_ms.len() != n
            || raw.episodes.len() != n
            || raw.titles.len() != n
            || raw.russian_titles.len() != n
            || raw.thumb_urls.len() != n
        {
            return Err(de::Error::custom("mismatched CollectionTable column lengths"));
        }
        Ok(Self {
            media_ids: raw.media_ids,
            mal_ids: raw.mal_ids,
            statuses: raw.statuses,
            progress: raw.progress,
            scores: raw.scores,
            updated_at_ms: raw.updated_at_ms,
            episodes: raw.episodes,
            titles: raw.titles,
            russian_titles: raw.russian_titles,
            thumb_urls: raw.thumb_urls,
        })
    }
}

/// Borrowed zero-copy view of a single row in `AiringTable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiringRef<'a> {
    pub media_id: MediaId,
    pub episode: EpisodeNumber,
    pub airing_at_sec: i64,
    pub title: &'a str,
    pub russian_title: Option<&'a str>,
    pub thumb_url: Option<&'a SafeImageUrl>,
}

impl<'a> AiringRef<'a> {
    #[inline]
    pub fn display_title(&self, prefer_russian: bool) -> &'a str {
        pick_display_title(self.title, self.russian_title, prefer_russian)
    }
}

/// Struct-of-Arrays table for airing schedule entries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AiringTable {
    pub media_ids: Vec<MediaId>,
    pub episodes: Vec<EpisodeNumber>,
    pub airing_at_secs: Vec<i64>,
    pub titles: Vec<SmolStr>,
    pub russian_titles: Vec<Option<SmolStr>>,
    pub thumb_urls: Vec<Option<SafeImageUrl>>,
}

impl AiringTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            media_ids: Vec::with_capacity(cap),
            episodes: Vec::with_capacity(cap),
            airing_at_secs: Vec::with_capacity(cap),
            titles: Vec::with_capacity(cap),
            russian_titles: Vec::with_capacity(cap),
            thumb_urls: Vec::with_capacity(cap),
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.media_ids.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.media_ids.is_empty()
    }

    pub fn push(
        &mut self,
        media_id: MediaId,
        episode: EpisodeNumber,
        airing_at_sec: i64,
        title: SmolStr,
        russian_title: Option<SmolStr>,
        thumb_url: Option<SafeImageUrl>,
    ) {
        self.media_ids.push(media_id);
        self.episodes.push(episode);
        self.airing_at_secs.push(airing_at_sec);
        self.titles.push(title);
        self.russian_titles.push(russian_title);
        self.thumb_urls.push(thumb_url);
        #[cfg(debug_assertions)]
        self.assert_invariants();
    }

    #[inline]
    pub fn get(&self, idx: usize) -> Option<AiringRef<'_>> {
        if idx >= self.media_ids.len() {
            return None;
        }
        Some(AiringRef {
            media_id: self.media_ids[idx],
            episode: self.episodes[idx],
            airing_at_sec: self.airing_at_secs[idx],
            title: self.titles[idx].as_str(),
            russian_title: self.russian_titles[idx].as_deref(),
            thumb_url: self.thumb_urls[idx].as_ref(),
        })
    }

    /// Sorts all columns in ascending order by `(airing_at_secs, media_ids)` in place.
    pub fn sort_by_airing_at(&mut self) {
        let n = self.media_ids.len();
        if n <= 1 {
            return;
        }
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_unstable_by_key(|&i| (self.airing_at_secs[i], self.media_ids[i].get()));
        apply_permutation_in_place(
            &mut order,
            &mut self.media_ids,
            &mut self.episodes,
            &mut self.airing_at_secs,
            &mut self.titles,
            &mut self.russian_titles,
            &mut self.thumb_urls,
        );
    }

    pub fn assert_invariants(&self) {
        let n = self.media_ids.len();
        assert_eq!(self.episodes.len(), n);
        assert_eq!(self.airing_at_secs.len(), n);
        assert_eq!(self.titles.len(), n);
        assert_eq!(self.russian_titles.len(), n);
        assert_eq!(self.thumb_urls.len(), n);
    }
}

impl<'de> Deserialize<'de> for AiringTable {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct RawAiringTable {
            media_ids: Vec<MediaId>,
            episodes: Vec<EpisodeNumber>,
            airing_at_secs: Vec<i64>,
            titles: Vec<SmolStr>,
            russian_titles: Vec<Option<SmolStr>>,
            thumb_urls: Vec<Option<SafeImageUrl>>,
        }

        let raw = RawAiringTable::deserialize(deserializer)?;
        let n = raw.media_ids.len();
        if raw.episodes.len() != n
            || raw.airing_at_secs.len() != n
            || raw.titles.len() != n
            || raw.russian_titles.len() != n
            || raw.thumb_urls.len() != n
        {
            return Err(de::Error::custom("mismatched AiringTable column lengths"));
        }
        Ok(Self {
            media_ids: raw.media_ids,
            episodes: raw.episodes,
            airing_at_secs: raw.airing_at_secs,
            titles: raw.titles,
            russian_titles: raw.russian_titles,
            thumb_urls: raw.thumb_urls,
        })
    }
}

/// Borrowed zero-copy view of a single row in `EpisodeTable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EpisodeRef<'a> {
    pub number: u16,
    pub title: &'a str,
    pub hls_1080: Option<&'a SafeImageUrl>,
    pub hls_720: Option<&'a SafeImageUrl>,
    pub hls_480: Option<&'a SafeImageUrl>,
    pub opening_start_sec: Option<u32>,
    pub opening_end_sec: Option<u32>,
    pub watched: bool,
    pub position_sec: u32,
    pub duration_sec: u32,
}

/// Struct-of-Arrays table for episodes, stream URLs, OP skip markers, and watch progress.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EpisodeTable {
    // Hot scalar columns
    pub numbers: Vec<u16>,
    pub opening_start_sec: Vec<Option<u32>>,
    pub opening_end_sec: Vec<Option<u32>>,
    pub watched: Vec<bool>,
    pub position_sec: Vec<u32>,
    pub duration_sec: Vec<u32>,

    // Cold string/URL columns
    pub titles: Vec<SmolStr>,
    pub hls_1080: Vec<Option<SafeImageUrl>>,
    pub hls_720: Vec<Option<SafeImageUrl>>,
    pub hls_480: Vec<Option<SafeImageUrl>>,
}

impl EpisodeTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            numbers: Vec::with_capacity(cap),
            opening_start_sec: Vec::with_capacity(cap),
            opening_end_sec: Vec::with_capacity(cap),
            watched: Vec::with_capacity(cap),
            position_sec: Vec::with_capacity(cap),
            duration_sec: Vec::with_capacity(cap),
            titles: Vec::with_capacity(cap),
            hls_1080: Vec::with_capacity(cap),
            hls_720: Vec::with_capacity(cap),
            hls_480: Vec::with_capacity(cap),
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.numbers.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.numbers.is_empty()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push(
        &mut self,
        number: u16,
        title: SmolStr,
        hls_1080: Option<SafeImageUrl>,
        hls_720: Option<SafeImageUrl>,
        hls_480: Option<SafeImageUrl>,
        opening_start_sec: Option<u32>,
        opening_end_sec: Option<u32>,
        watched: bool,
        position_sec: u32,
        duration_sec: u32,
    ) {
        self.numbers.push(number);
        self.titles.push(title);
        self.hls_1080.push(hls_1080);
        self.hls_720.push(hls_720);
        self.hls_480.push(hls_480);
        self.opening_start_sec.push(opening_start_sec);
        self.opening_end_sec.push(opening_end_sec);
        self.watched.push(watched);
        self.position_sec.push(position_sec);
        self.duration_sec.push(duration_sec);
        #[cfg(debug_assertions)]
        self.assert_invariants();
    }

    #[inline]
    pub fn get(&self, idx: usize) -> Option<EpisodeRef<'_>> {
        if idx >= self.numbers.len() {
            return None;
        }
        Some(EpisodeRef {
            number: self.numbers[idx],
            title: self.titles[idx].as_str(),
            hls_1080: self.hls_1080[idx].as_ref(),
            hls_720: self.hls_720[idx].as_ref(),
            hls_480: self.hls_480[idx].as_ref(),
            opening_start_sec: self.opening_start_sec[idx],
            opening_end_sec: self.opening_end_sec[idx],
            watched: self.watched[idx],
            position_sec: self.position_sec[idx],
            duration_sec: self.duration_sec[idx],
        })
    }

    #[inline]
    pub fn find_by_number(&self, number: u16) -> Option<usize> {
        self.numbers.iter().position(|&n| n == number)
    }

    pub fn assert_invariants(&self) {
        let n = self.numbers.len();
        assert_eq!(self.titles.len(), n);
        assert_eq!(self.hls_1080.len(), n);
        assert_eq!(self.hls_720.len(), n);
        assert_eq!(self.hls_480.len(), n);
        assert_eq!(self.opening_start_sec.len(), n);
        assert_eq!(self.opening_end_sec.len(), n);
        assert_eq!(self.watched.len(), n);
        assert_eq!(self.position_sec.len(), n);
        assert_eq!(self.duration_sec.len(), n);
    }
}

impl<'de> Deserialize<'de> for EpisodeTable {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct RawEpisodeTable {
            numbers: Vec<u16>,
            opening_start_sec: Vec<Option<u32>>,
            opening_end_sec: Vec<Option<u32>>,
            watched: Vec<bool>,
            position_sec: Vec<u32>,
            duration_sec: Vec<u32>,
            titles: Vec<SmolStr>,
            hls_1080: Vec<Option<SafeImageUrl>>,
            hls_720: Vec<Option<SafeImageUrl>>,
            hls_480: Vec<Option<SafeImageUrl>>,
        }

        let raw = RawEpisodeTable::deserialize(deserializer)?;
        let n = raw.numbers.len();
        if raw.opening_start_sec.len() != n
            || raw.opening_end_sec.len() != n
            || raw.watched.len() != n
            || raw.position_sec.len() != n
            || raw.duration_sec.len() != n
            || raw.titles.len() != n
            || raw.hls_1080.len() != n
            || raw.hls_720.len() != n
            || raw.hls_480.len() != n
        {
            return Err(de::Error::custom("mismatched EpisodeTable column lengths"));
        }
        Ok(Self {
            numbers: raw.numbers,
            opening_start_sec: raw.opening_start_sec,
            opening_end_sec: raw.opening_end_sec,
            watched: raw.watched,
            position_sec: raw.position_sec,
            duration_sec: raw.duration_sec,
            titles: raw.titles,
            hls_1080: raw.hls_1080,
            hls_720: raw.hls_720,
            hls_480: raw.hls_480,
        })
    }
}

fn apply_permutation_in_place<T0, T1, T2, T3, T4, T5>(
    order: &mut [usize],
    c0: &mut [T0],
    c1: &mut [T1],
    c2: &mut [T2],
    c3: &mut [T3],
    c4: &mut [T4],
    c5: &mut [T5],
) {
    for i in 0..order.len() {
        if order[i] == i {
            continue;
        }
        let mut cur = i;
        loop {
            let next = order[cur];
            order[cur] = cur;
            if next == i {
                break;
            }
            c0.swap(cur, next);
            c1.swap(cur, next);
            c2.swap(cur, next);
            c3.swap(cur, next);
            c4.swap(cur, next);
            c5.swap(cur, next);
            cur = next;
        }
    }
}
