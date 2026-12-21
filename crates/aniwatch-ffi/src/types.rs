use aniwatch_store::{BlobStats, DatasetStats, StoredMediaTranslation, StoredProxyConfig, StoredProxyMode};
use aniwatch_types::soa::{AiringTable, CollectionTable, EpisodeTable, MediaCardTable};
use aniwatch_types::video::{
    AnimeThemesList, ResolvedStream, ThemeItem, ThemeKind, TranslationOption, VideoQuality,
    VideoSourceKind, WatchHistoryEntry,
};
use aniwatch_types::{
    AccountProfile, AccountSyncSummary, AppSettings, AuthStatus, CatalogSort, CatalogSource,
    DownloadEpisodeRequest, DownloadStatus, DownloadedEpisode, EpisodeNumber,
    HomeFeedPage, HomeSnapshot, ImageVariant, LoadPriority, MagicLink, MalId, MediaDetail,
    MediaFormat, MediaId, MediaSeason, NetHealth, OAuthProvider, PlayerUpscaleMode,
    ProxyDiagnostics, SafeImageUrl, SearchFilter, SearchResults, SharedCollectionEntry,
    SharedCollectionItem, SharedCollectionSnapshot, ShelfKind, ShelfSnapshot,
    ShikimoriCommentsPage, ThemeSkin, ValidationError, ViewportRange, WatchStatus,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMediaFormat {
    Tv,
    TvShort,
    Movie,
    Ova,
    Ona,
    Special,
    Music,
    Unknown,
}

impl From<MediaFormat> for FfiMediaFormat {
    fn from(v: MediaFormat) -> Self {
        match v {
            MediaFormat::Tv => Self::Tv,
            MediaFormat::TvShort => Self::TvShort,
            MediaFormat::Movie => Self::Movie,
            MediaFormat::Ova => Self::Ova,
            MediaFormat::Ona => Self::Ona,
            MediaFormat::Special => Self::Special,
            MediaFormat::Music => Self::Music,
            MediaFormat::Unknown => Self::Unknown,
        }
    }
}

impl From<FfiMediaFormat> for MediaFormat {
    fn from(v: FfiMediaFormat) -> Self {
        match v {
            FfiMediaFormat::Tv => Self::Tv,
            FfiMediaFormat::TvShort => Self::TvShort,
            FfiMediaFormat::Movie => Self::Movie,
            FfiMediaFormat::Ova => Self::Ova,
            FfiMediaFormat::Ona => Self::Ona,
            FfiMediaFormat::Special => Self::Special,
            FfiMediaFormat::Music => Self::Music,
            FfiMediaFormat::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMediaSeason {
    Winter,
    Spring,
    Summer,
    Fall,
}

impl From<MediaSeason> for FfiMediaSeason {
    fn from(v: MediaSeason) -> Self {
        match v {
            MediaSeason::Winter => Self::Winter,
            MediaSeason::Spring => Self::Spring,
            MediaSeason::Summer => Self::Summer,
            MediaSeason::Fall => Self::Fall,
        }
    }
}

impl From<FfiMediaSeason> for MediaSeason {
    fn from(v: FfiMediaSeason) -> Self {
        match v {
            FfiMediaSeason::Winter => Self::Winter,
            FfiMediaSeason::Spring => Self::Spring,
            FfiMediaSeason::Summer => Self::Summer,
            FfiMediaSeason::Fall => Self::Fall,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCatalogSort {
    Popularity,
    Trending,
    Score,
    Newest,
}

impl From<FfiCatalogSort> for CatalogSort {
    fn from(v: FfiCatalogSort) -> Self {
        match v {
            FfiCatalogSort::Popularity => Self::Popularity,
            FfiCatalogSort::Trending => Self::Trending,
            FfiCatalogSort::Score => Self::Score,
            FfiCatalogSort::Newest => Self::Newest,
        }
    }
}

impl From<CatalogSort> for FfiCatalogSort {
    fn from(v: CatalogSort) -> Self {
        match v {
            CatalogSort::Popularity => Self::Popularity,
            CatalogSort::Trending => Self::Trending,
            CatalogSort::Score => Self::Score,
            CatalogSort::Newest => Self::Newest,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiWatchStatus {
    Watching,
    Completed,
    Paused,
    Dropped,
    Planning,
    Repeating,
}

impl From<WatchStatus> for FfiWatchStatus {
    fn from(v: WatchStatus) -> Self {
        match v {
            WatchStatus::Watching => Self::Watching,
            WatchStatus::Completed => Self::Completed,
            WatchStatus::Paused => Self::Paused,
            WatchStatus::Dropped => Self::Dropped,
            WatchStatus::Planning => Self::Planning,
            WatchStatus::Repeating => Self::Repeating,
        }
    }
}

impl From<FfiWatchStatus> for WatchStatus {
    fn from(v: FfiWatchStatus) -> Self {
        match v {
            FfiWatchStatus::Watching => Self::Watching,
            FfiWatchStatus::Completed => Self::Completed,
            FfiWatchStatus::Paused => Self::Paused,
            FfiWatchStatus::Dropped => Self::Dropped,
            FfiWatchStatus::Planning => Self::Planning,
            FfiWatchStatus::Repeating => Self::Repeating,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiShelfKind {
    Airing,
    Trending,
    Top,
    Genre,
    Recommended,
}

impl From<ShelfKind> for FfiShelfKind {
    fn from(v: ShelfKind) -> Self {
        match v {
            ShelfKind::Airing => Self::Airing,
            ShelfKind::Trending => Self::Trending,
            ShelfKind::Top => Self::Top,
            ShelfKind::Genre => Self::Genre,
            ShelfKind::Recommended => Self::Recommended,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiImageVariant {
    Thumb,
    Cover,
    Banner,
}

impl From<ImageVariant> for FfiImageVariant {
    fn from(v: ImageVariant) -> Self {
        match v {
            ImageVariant::Thumb => Self::Thumb,
            ImageVariant::Cover => Self::Cover,
            ImageVariant::Banner => Self::Banner,
        }
    }
}

impl From<FfiImageVariant> for ImageVariant {
    fn from(v: FfiImageVariant) -> Self {
        match v {
            FfiImageVariant::Thumb => Self::Thumb,
            FfiImageVariant::Cover => Self::Cover,
            FfiImageVariant::Banner => Self::Banner,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLoadPriority {
    Visible,
    Preload,
    Background,
}

impl From<FfiLoadPriority> for LoadPriority {
    fn from(v: FfiLoadPriority) -> Self {
        match v {
            FfiLoadPriority::Visible => Self::Visible,
            FfiLoadPriority::Preload => Self::Preload,
            FfiLoadPriority::Background => Self::Background,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCatalogSource {
    Auto,
    AniList,
    Shikimori,
}

impl From<CatalogSource> for FfiCatalogSource {
    fn from(v: CatalogSource) -> Self {
        match v {
            CatalogSource::Auto => Self::Auto,
            CatalogSource::AniList => Self::AniList,
            CatalogSource::Shikimori => Self::Shikimori,
        }
    }
}

impl From<FfiCatalogSource> for CatalogSource {
    fn from(v: FfiCatalogSource) -> Self {
        match v {
            FfiCatalogSource::Auto => Self::Auto,
            FfiCatalogSource::AniList => Self::AniList,
            FfiCatalogSource::Shikimori => Self::Shikimori,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThemeSkin {
    Dark,
    Light,
    Amoled,
}

impl From<ThemeSkin> for FfiThemeSkin {
    fn from(v: ThemeSkin) -> Self {
        match v {
            ThemeSkin::Dark => Self::Dark,
            ThemeSkin::Light => Self::Light,
            ThemeSkin::Amoled => Self::Amoled,
        }
    }
}

impl From<FfiThemeSkin> for ThemeSkin {
    fn from(v: FfiThemeSkin) -> Self {
        match v {
            FfiThemeSkin::Dark => Self::Dark,
            FfiThemeSkin::Light => Self::Light,
            FfiThemeSkin::Amoled => Self::Amoled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPlayerUpscaleMode {
    Off,
    HighQuality,
    Anime4kFast,
    Anime4kQuality,
    Anime4kDenoise,
    RtxVsr,
}

impl From<PlayerUpscaleMode> for FfiPlayerUpscaleMode {
    fn from(v: PlayerUpscaleMode) -> Self {
        match v {
            PlayerUpscaleMode::Off => Self::Off,
            // Android's Media3 player has no AMF backend.
            PlayerUpscaleMode::HighQuality | PlayerUpscaleMode::AmdVideoSr => Self::HighQuality,
            PlayerUpscaleMode::Anime4kFast => Self::Anime4kFast,
            PlayerUpscaleMode::Anime4kQuality => Self::Anime4kQuality,
            PlayerUpscaleMode::Anime4kDenoise => Self::Anime4kDenoise,
            PlayerUpscaleMode::RtxVsr => Self::RtxVsr,
        }
    }
}

impl From<FfiPlayerUpscaleMode> for PlayerUpscaleMode {
    fn from(v: FfiPlayerUpscaleMode) -> Self {
        match v {
            FfiPlayerUpscaleMode::Off => Self::Off,
            FfiPlayerUpscaleMode::HighQuality => Self::HighQuality,
            FfiPlayerUpscaleMode::Anime4kFast => Self::Anime4kFast,
            FfiPlayerUpscaleMode::Anime4kQuality => Self::Anime4kQuality,
            FfiPlayerUpscaleMode::Anime4kDenoise => Self::Anime4kDenoise,
            FfiPlayerUpscaleMode::RtxVsr => Self::RtxVsr,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiVideoSourceKind {
    Aniliberty,
    Kodik,
}

impl From<VideoSourceKind> for FfiVideoSourceKind {
    fn from(v: VideoSourceKind) -> Self {
        match v {
            VideoSourceKind::Aniliberty => Self::Aniliberty,
            VideoSourceKind::Kodik => Self::Kodik,
        }
    }
}

impl From<FfiVideoSourceKind> for VideoSourceKind {
    fn from(v: FfiVideoSourceKind) -> Self {
        match v {
            FfiVideoSourceKind::Aniliberty => Self::Aniliberty,
            FfiVideoSourceKind::Kodik => Self::Kodik,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiVideoQuality {
    Q480,
    Q720,
    Q1080,
}

impl From<VideoQuality> for FfiVideoQuality {
    fn from(v: VideoQuality) -> Self {
        match v {
            VideoQuality::Q480 => Self::Q480,
            VideoQuality::Q720 => Self::Q720,
            VideoQuality::Q1080 => Self::Q1080,
        }
    }
}

impl From<FfiVideoQuality> for VideoQuality {
    fn from(v: FfiVideoQuality) -> Self {
        match v {
            FfiVideoQuality::Q480 => Self::Q480,
            FfiVideoQuality::Q720 => Self::Q720,
            FfiVideoQuality::Q1080 => Self::Q1080,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOAuthProvider {
    AniList,
    Shikimori,
}

impl From<OAuthProvider> for FfiOAuthProvider {
    fn from(v: OAuthProvider) -> Self {
        match v {
            OAuthProvider::AniList => Self::AniList,
            OAuthProvider::Shikimori => Self::Shikimori,
        }
    }
}

impl From<FfiOAuthProvider> for OAuthProvider {
    fn from(v: FfiOAuthProvider) -> Self {
        match v {
            FfiOAuthProvider::AniList => Self::AniList,
            FfiOAuthProvider::Shikimori => Self::Shikimori,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThemeKind {
    Opening,
    Ending,
}

impl From<ThemeKind> for FfiThemeKind {
    fn from(v: ThemeKind) -> Self {
        match v {
            ThemeKind::Opening => Self::Opening,
            ThemeKind::Ending => Self::Ending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMediaCard {
    pub id: u32,
    pub mal_id: Option<u32>,
    pub title: String,
    pub russian_title: Option<String>,
    pub thumb_url: Option<String>,
    pub cover_url: Option<String>,
    pub episodes: Option<u16>,
    pub year: Option<u16>,
    pub score: Option<u8>,
    pub format: FfiMediaFormat,
    pub watch_status: Option<FfiWatchStatus>,
    pub genres: Vec<String>,
}

pub fn cards_from_soa(table: &MediaCardTable) -> Vec<FfiMediaCard> {
    let mut out = Vec::with_capacity(table.len());
    for i in 0..table.len() {
        if let Some(row) = table.get(i) {
            out.push(FfiMediaCard {
                id: row.id.get(),
                mal_id: row.mal_id.map(|m| m.get()),
                title: row.title.to_owned(),
                russian_title: row.russian_title.map(ToOwned::to_owned),
                thumb_url: row.thumb_url.map(|u| u.as_str().to_owned()),
                cover_url: row.cover_url.map(|u| u.as_str().to_owned()),
                episodes: row.episodes,
                year: row.year,
                score: row.score.map(|s| s.get()),
                format: row.format.into(),
                watch_status: row.watch_status.map(Into::into),
                genres: row.genres.iter().map(|g| g.as_ref().to_owned()).collect(),
            });
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiShelfSnapshot {
    pub kind: FfiShelfKind,
    pub title: String,
    pub cards: Vec<FfiMediaCard>,
    pub has_more: bool,
}

impl From<&ShelfSnapshot> for FfiShelfSnapshot {
    fn from(s: &ShelfSnapshot) -> Self {
        Self {
            kind: s.kind.into(),
            title: s.title.to_string(),
            cards: cards_from_soa(&s.cards),
            has_more: s.has_more,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAiringEntry {
    pub media_id: u32,
    pub episode: u16,
    pub airing_at_sec: i64,
    pub title: String,
    pub russian_title: Option<String>,
    pub thumb_url: Option<String>,
}

pub fn airing_from_soa(table: &AiringTable) -> Vec<FfiAiringEntry> {
    let mut out = Vec::with_capacity(table.len());
    for i in 0..table.len() {
        if let Some(row) = table.get(i) {
            out.push(FfiAiringEntry {
                media_id: row.media_id.get(),
                episode: row.episode.get(),
                airing_at_sec: row.airing_at_sec,
                title: row.title.to_owned(),
                russian_title: row.russian_title.map(ToOwned::to_owned),
                thumb_url: row.thumb_url.map(|u| u.as_str().to_owned()),
            });
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNetHealth {
    pub online: bool,
    pub anilist_rate_limited: bool,
    pub anilist_blocked: bool,
    pub active_source: FfiCatalogSource,
    pub retry_after_secs: u16,
    pub in_flight: u16,
}

impl From<NetHealth> for FfiNetHealth {
    fn from(v: NetHealth) -> Self {
        Self {
            online: v.online,
            anilist_rate_limited: v.anilist_rate_limited,
            anilist_blocked: v.anilist_blocked,
            active_source: v.active_source.into(),
            retry_after_secs: v.retry_after_secs,
            in_flight: v.in_flight,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHomeSnapshot {
    pub shelves: Vec<FfiShelfSnapshot>,
    pub airing: Vec<FfiAiringEntry>,
    pub net_health: FfiNetHealth,
    pub from_cache: bool,
    pub generated_at_ms: u64,
}

impl From<&HomeSnapshot> for FfiHomeSnapshot {
    fn from(h: &HomeSnapshot) -> Self {
        Self {
            shelves: h.shelves.iter().map(Into::into).collect(),
            airing: airing_from_soa(&h.airing),
            net_health: h.net_health.into(),
            from_cache: h.from_cache,
            generated_at_ms: h.generated_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchResults {
    pub query: String,
    pub cards: Vec<FfiMediaCard>,
    pub has_more: bool,
    pub page: u16,
}

impl From<&SearchResults> for FfiSearchResults {
    fn from(r: &SearchResults) -> Self {
        Self {
            query: r.query.to_string(),
            cards: cards_from_soa(&r.cards),
            has_more: r.has_more,
            page: r.page,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchFilter {
    pub query: String,
    pub format: Option<FfiMediaFormat>,
    pub season: Option<FfiMediaSeason>,
    pub year: Option<u16>,
    pub genres: Vec<String>,
    pub studio: Option<String>,
    pub sort: FfiCatalogSort,
    pub page: u16,
}

impl From<FfiSearchFilter> for SearchFilter {
    fn from(f: FfiSearchFilter) -> Self {
        Self {
            query: f.query.into(),
            format: f.format.map(Into::into),
            season: f.season.map(Into::into),
            year: f.year,
            genres: f.genres.into_iter().map(Into::into).collect(),
            studio: f
                .studio
                .and_then(|s| {
                    let trimmed = s.trim();
                    (!trimmed.is_empty()).then(|| trimmed.into())
                }),
            page: f.page.max(1),
            sort: f.sort.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRelatedMedia {
    pub id: u32,
    pub mal_id: Option<u32>,
    pub title: String,
    pub russian_title: Option<String>,
    pub relation_type: String,
    pub thumb_url: Option<String>,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCharacterCard {
    pub name: String,
    pub role: String,
    pub actor: Option<String>,
    pub image_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMediaDetail {
    pub card: FfiMediaCard,
    pub russian_title: Option<String>,
    pub native_title: Option<String>,
    pub banner_url: Option<String>,
    pub synopsis: String,
    pub studio: Option<String>,
    pub studios: Vec<String>,
    pub tags: Vec<String>,
    pub duration_mins: Option<u16>,
    pub season: Option<FfiMediaSeason>,
    pub season_year: Option<u16>,
    pub is_adult: bool,
    pub shikimori_score: Option<u8>,
    pub related: Vec<FfiRelatedMedia>,
    pub characters: Vec<FfiCharacterCard>,
}

impl From<&MediaDetail> for FfiMediaDetail {
    fn from(d: &MediaDetail) -> Self {
        let russian_title = d.russian_title.as_ref().map(ToString::to_string);
        Self {
            card: FfiMediaCard {
                id: d.card.id.get(),
                mal_id: d.card.mal_id.map(|m| m.get()),
                title: d.card.title.to_string(),
                russian_title: russian_title.clone(),
                thumb_url: d.card.thumb_url.as_ref().map(|u| u.as_str().to_owned()),
                cover_url: d.card.cover_url.as_ref().map(|u| u.as_str().to_owned()),
                episodes: d.card.episodes,
                year: d.card.year,
                score: d.card.score.map(|s| s.get()),
                format: d.card.format.into(),
                watch_status: d.card.watch_status.map(Into::into),
                genres: d.card.genres.iter().map(|g| g.as_ref().to_owned()).collect(),
            },
            russian_title,
            native_title: d.native_title.as_ref().map(ToString::to_string),
            banner_url: d.banner_url.as_ref().map(|u| u.as_str().to_owned()),
            synopsis: d.description.to_string(),
            studio: d.studios.first().map(ToString::to_string),
            studios: d.studios.iter().map(ToString::to_string).collect(),
            tags: d.tags.iter().map(ToString::to_string).collect(),
            duration_mins: d.duration_mins,
            season: d.season.map(Into::into),
            season_year: d.card.year,
            is_adult: d.is_adult,
            shikimori_score: d.shiki_score.map(|s| s.get()),
            related: d
                .related
                .iter()
                .map(|r| FfiRelatedMedia {
                    id: r.id.get(),
                    mal_id: r.mal_id.map(|m| m.get()),
                    title: r.title.to_string(),
                    russian_title: r.russian_title.as_ref().map(ToString::to_string),
                    relation_type: r.relation.to_string(),
                    thumb_url: r.thumb_url.as_ref().map(|u| u.as_str().to_owned()),
                    cover_url: r.cover_url.as_ref().map(|u| u.as_str().to_owned()),
                })
                .collect(),
            characters: d
                .characters
                .iter()
                .map(|c| FfiCharacterCard {
                    name: c.name.to_string(),
                    role: c.role.to_string(),
                    actor: c.actor.as_ref().map(ToString::to_string),
                    image_url: c.image_url.as_ref().map(|u| u.as_str().to_owned()),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCollectionItem {
    pub media_id: u32,
    pub mal_id: Option<u32>,
    pub status: FfiWatchStatus,
    pub progress: u16,
    pub score: Option<u8>,
    pub updated_at_ms: u64,
    pub episodes: Option<u16>,
    pub title: String,
    pub russian_title: Option<String>,
    pub thumb_url: Option<String>,
}

pub fn collection_from_soa(table: &CollectionTable) -> Vec<FfiCollectionItem> {
    let mut out = Vec::with_capacity(table.len());
    for i in 0..table.len() {
        if let Some(row) = table.get(i) {
            out.push(FfiCollectionItem {
                media_id: row.media_id.get(),
                mal_id: row.mal_id.map(|m| m.get()),
                status: row.status.into(),
                progress: row.progress,
                score: row.score.map(|s| s.get()),
                updated_at_ms: row.updated_at_ms,
                episodes: row.episodes,
                title: row.title.to_owned(),
                russian_title: row.russian_title.map(ToOwned::to_owned),
                thumb_url: row.thumb_url.map(|u| u.as_str().to_owned()),
            });
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAppSettings {
    pub prefer_russian_titles: bool,
    pub auto_skip_opening: bool,
    pub auto_next_episode: bool,
    pub cover_cache_budget_mib: u16,
    pub max_concurrent_images: u8,
    pub preferred_quality: u16,
    pub catalog_source: FfiCatalogSource,
    pub theme_skin: FfiThemeSkin,
    pub player_upscale: FfiPlayerUpscaleMode,
    pub censorship_enabled: bool,
}

impl From<FfiAppSettings> for AppSettings {
    fn from(s: FfiAppSettings) -> Self {
        Self {
            prefer_russian_titles: s.prefer_russian_titles,
            auto_skip_opening: s.auto_skip_opening,
            auto_next_episode: s.auto_next_episode,
            cover_cache_budget_mib: s.cover_cache_budget_mib,
            max_concurrent_images: s.max_concurrent_images,
            preferred_quality: s.preferred_quality,
            catalog_source: s.catalog_source.into(),
            theme_skin: s.theme_skin.into(),
            player_upscale: s.player_upscale.into(),
            censorship_enabled: s.censorship_enabled,
        }
    }
}

impl From<AppSettings> for FfiAppSettings {
    fn from(s: AppSettings) -> Self {
        Self {
            prefer_russian_titles: s.prefer_russian_titles,
            auto_skip_opening: s.auto_skip_opening,
            auto_next_episode: s.auto_next_episode,
            cover_cache_budget_mib: s.cover_cache_budget_mib,
            max_concurrent_images: s.max_concurrent_images,
            preferred_quality: s.preferred_quality,
            catalog_source: s.catalog_source.into(),
            theme_skin: s.theme_skin.into(),
            player_upscale: s.player_upscale.into(),
            censorship_enabled: s.censorship_enabled,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBlobStats {
    pub count: u64,
    pub total_bytes: u64,
    pub max_bytes: u64,
}

impl From<BlobStats> for FfiBlobStats {
    fn from(b: BlobStats) -> Self {
        Self {
            count: b.count as u64,
            total_bytes: b.total_bytes,
            max_bytes: b.max_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTranslationOption {
    pub id: String,
    pub title: String,
    pub kind: FfiVideoSourceKind,
    pub episodes_count: u16,
}

impl From<&TranslationOption> for FfiTranslationOption {
    fn from(t: &TranslationOption) -> Self {
        Self {
            id: t.id.to_string(),
            title: t.title.to_string(),
            kind: t.kind.into(),
            episodes_count: t.episodes_count,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiEpisodeRow {
    pub number: u16,
    pub title: String,
    pub duration_sec: u32,
    pub position_sec: u32,
    pub watched: bool,
    pub opening_start_sec: Option<u32>,
    pub opening_end_sec: Option<u32>,
    pub has_480: bool,
    pub has_720: bool,
    pub has_1080: bool,
}

pub fn episodes_from_soa(table: &EpisodeTable) -> Vec<FfiEpisodeRow> {
    let mut out = Vec::with_capacity(table.len());
    for i in 0..table.len() {
        if let Some(row) = table.get(i) {
            out.push(FfiEpisodeRow {
                number: row.number,
                title: row.title.to_owned(),
                duration_sec: row.duration_sec,
                position_sec: row.position_sec,
                watched: row.watched,
                opening_start_sec: row.opening_start_sec,
                opening_end_sec: row.opening_end_sec,
                has_480: row.hls_480.is_some(),
                has_720: row.hls_720.is_some(),
                has_1080: row.hls_1080.is_some(),
            });
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiResolvedStream {
    pub url: String,
    pub quality: FfiVideoQuality,
    pub source: FfiVideoSourceKind,
    pub referer: Option<String>,
}

impl From<&ResolvedStream> for FfiResolvedStream {
    fn from(s: &ResolvedStream) -> Self {
        Self {
            url: s.url.as_str().to_owned(),
            quality: s.quality.into(),
            source: s.source.into(),
            referer: s.referer.as_deref().map(ToOwned::to_owned),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThemeItem {
    pub kind: FfiThemeKind,
    pub seq: u16,
    pub slug: String,
    pub title: String,
    pub artist: String,
    pub video_url: Option<String>,
    pub audio_url: Option<String>,
}

impl From<&ThemeItem> for FfiThemeItem {
    fn from(t: &ThemeItem) -> Self {
        Self {
            kind: t.kind.into(),
            seq: t.seq,
            slug: t.slug.to_string(),
            title: t.title.to_string(),
            artist: t.artist.to_string(),
            video_url: t.video_url.as_ref().map(|u| u.as_str().to_owned()),
            audio_url: t.audio_url.as_ref().map(|u| u.as_str().to_owned()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAnimeThemesList {
    pub mal_id: u32,
    pub openings: Vec<FfiThemeItem>,
    pub endings: Vec<FfiThemeItem>,
}

impl From<&AnimeThemesList> for FfiAnimeThemesList {
    fn from(list: &AnimeThemesList) -> Self {
        Self {
            mal_id: list.mal_id.get(),
            openings: list.openings.iter().map(Into::into).collect(),
            endings: list.endings.iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAccountProfile {
    pub provider: FfiOAuthProvider,
    pub user_id: u64,
    pub username: String,
    pub avatar_url: Option<String>,
    pub synced_at_ms: Option<u64>,
}

impl From<&AccountProfile> for FfiAccountProfile {
    fn from(p: &AccountProfile) -> Self {
        Self {
            provider: p.provider.into(),
            user_id: p.user_id,
            username: p.username.to_string(),
            avatar_url: p.avatar_url.as_ref().map(|u| u.as_str().to_owned()),
            synced_at_ms: p.synced_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAuthStatus {
    pub anilist: Option<FfiAccountProfile>,
    pub shikimori: Option<FfiAccountProfile>,
}

impl From<&AuthStatus> for FfiAuthStatus {
    fn from(a: &AuthStatus) -> Self {
        Self {
            anilist: a.anilist.as_ref().map(Into::into),
            shikimori: a.shikimori.as_ref().map(Into::into),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAccountSyncSummary {
    pub provider: FfiOAuthProvider,
    pub imported: u32,
    pub pushed: u32,
    pub skipped: u32,
    pub synced_at_ms: u64,
}

impl From<AccountSyncSummary> for FfiAccountSyncSummary {
    fn from(s: AccountSyncSummary) -> Self {
        Self {
            provider: s.provider.into(),
            imported: s.imported,
            pushed: s.pushed,
            skipped: s.skipped,
            synced_at_ms: s.synced_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWatchHistoryEntry {
    pub media_id: u32,
    pub episode: u16,
    pub position_sec: u32,
    pub duration_sec: u32,
    pub updated_at_ms: u64,
    pub title: String,
    pub russian_title: Option<String>,
    pub thumb_url: Option<String>,
}

impl From<&WatchHistoryEntry> for FfiWatchHistoryEntry {
    fn from(w: &WatchHistoryEntry) -> Self {
        Self {
            media_id: w.media_id.get(),
            episode: w.episode.get(),
            position_sec: w.position_sec,
            duration_sec: w.duration_sec,
            updated_at_ms: w.updated_at_ms,
            title: w.title.to_string(),
            russian_title: w.russian_title.as_ref().map(ToString::to_string),
            thumb_url: w.thumb_url.as_ref().map(|u| u.as_str().to_owned()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiViewportRange {
    pub surface_id: u16,
    pub visible_start: u32,
    pub visible_end: u32,
    pub preload_start: u32,
    pub preload_end: u32,
}

impl TryFrom<FfiViewportRange> for ViewportRange {
    type Error = aniwatch_types::ValidationError;

    fn try_from(v: FfiViewportRange) -> Result<Self, Self::Error> {
        Self::new(
            v.surface_id,
            v.visible_start,
            v.visible_end,
            v.preload_start,
            v.preload_end,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiImageTarget {
    pub media_id: u32,
    pub thumb_url: Option<String>,
    pub cover_url: Option<String>,
    pub banner_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHomeFeedPage {
    pub page: u16,
    pub has_more: bool,
    pub cards: Vec<FfiMediaCard>,
}

impl From<&HomeFeedPage> for FfiHomeFeedPage {
    fn from(p: &HomeFeedPage) -> Self {
        Self {
            page: p.page,
            has_more: p.has_more,
            cards: cards_from_soa(&p.cards),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiComment {
    pub id: u64,
    pub author: String,
    pub avatar_url: Option<String>,
    pub body: String,
    pub created_at_sec: i64,
    pub is_offtopic: bool,
    pub is_summary: bool,
    pub has_spoiler: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCommentsPage {
    pub media_id: u32,
    pub mal_id: Option<u32>,
    pub topic_id: Option<u32>,
    pub page: u16,
    pub desc: bool,
    pub has_more: bool,
    pub comments: Vec<FfiComment>,
}

impl From<&ShikimoriCommentsPage> for FfiCommentsPage {
    fn from(p: &ShikimoriCommentsPage) -> Self {
        Self {
            media_id: p.media_id.get(),
            mal_id: p.mal_id.map(|m| m.get()),
            topic_id: p.topic_id,
            page: p.page,
            desc: p.desc,
            has_more: p.has_more,
            comments: p
                .comments
                .iter()
                .map(|c| FfiComment {
                    id: c.id,
                    author: c.author.to_string(),
                    avatar_url: c.avatar_url.as_ref().map(|u| u.as_str().to_owned()),
                    body: c.body.to_string(),
                    created_at_sec: c.created_at_sec,
                    is_offtopic: c.is_offtopic,
                    is_summary: c.is_summary,
                    has_spoiler: c.has_spoiler,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDownloadStatus {
    Queued,
    Downloading,
    Completed,
    Failed,
    Cancelled,
}

impl From<DownloadStatus> for FfiDownloadStatus {
    fn from(v: DownloadStatus) -> Self {
        match v {
            DownloadStatus::Queued => Self::Queued,
            DownloadStatus::Downloading => Self::Downloading,
            DownloadStatus::Completed => Self::Completed,
            DownloadStatus::Failed => Self::Failed,
            DownloadStatus::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDownloadedEpisode {
    pub media_id: u32,
    pub episode: u16,
    pub source: FfiVideoSourceKind,
    pub translation_id: String,
    pub translation_title: String,
    pub quality: FfiVideoQuality,
    pub media_title: String,
    pub russian_title: Option<String>,
    pub episode_title: String,
    pub thumb_url: Option<String>,
    pub file_path: String,
    pub status: FfiDownloadStatus,
    pub progress_pct: u8,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub duration_sec: u32,
    pub opening_start_sec: Option<u32>,
    pub opening_end_sec: Option<u32>,
    pub error_msg: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl From<&DownloadedEpisode> for FfiDownloadedEpisode {
    fn from(d: &DownloadedEpisode) -> Self {
        Self {
            media_id: d.media_id.get(),
            episode: d.episode.get(),
            source: d.source.into(),
            translation_id: d.translation_id.to_string(),
            translation_title: d.translation_title.to_string(),
            quality: d.quality.into(),
            media_title: d.media_title.to_string(),
            russian_title: d.russian_title.as_ref().map(ToString::to_string),
            episode_title: d.episode_title.to_string(),
            thumb_url: d.thumb_url.as_ref().map(|u| u.as_str().to_owned()),
            file_path: d.file_path.to_string(),
            status: d.status.into(),
            progress_pct: d.progress_pct,
            downloaded_bytes: d.downloaded_bytes,
            total_bytes: d.total_bytes,
            duration_sec: d.duration_sec,
            opening_start_sec: d.opening_start_sec,
            opening_end_sec: d.opening_end_sec,
            error_msg: d.error_msg.as_ref().map(ToString::to_string),
            created_at_ms: d.created_at_ms,
            updated_at_ms: d.updated_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDownloadEpisodeRequest {
    pub media_id: u32,
    pub mal_id: Option<u32>,
    pub episode: u16,
    pub source: FfiVideoSourceKind,
    pub translation_id: String,
    pub translation_title: String,
    pub quality: FfiVideoQuality,
    pub media_title: String,
    pub russian_title: Option<String>,
    pub episode_title: String,
    pub thumb_url: Option<String>,
    pub duration_sec: u32,
    pub opening_start_sec: Option<u32>,
    pub opening_end_sec: Option<u32>,
}

impl TryFrom<FfiDownloadEpisodeRequest> for DownloadEpisodeRequest {
    type Error = ValidationError;

    fn try_from(r: FfiDownloadEpisodeRequest) -> Result<Self, Self::Error> {
        Ok(Self {
            media_id: MediaId::try_from(r.media_id)?,
            mal_id: r.mal_id.map(MalId::try_from).transpose()?,
            episode: EpisodeNumber::try_from(r.episode)?,
            source: r.source.into(),
            translation_id: r.translation_id.into(),
            translation_title: r.translation_title.into(),
            quality: r.quality.into(),
            media_title: r.media_title.into(),
            russian_title: r.russian_title.map(Into::into),
            episode_title: r.episode_title.into(),
            thumb_url: r.thumb_url.map(SafeImageUrl::try_from).transpose()?,
            duration_sec: r.duration_sec,
            opening_start_sec: r.opening_start_sec,
            opening_end_sec: r.opening_end_sec,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiProxyMode {
    None,
    System,
    Http,
    Socks5,
}

impl From<StoredProxyMode> for FfiProxyMode {
    fn from(v: StoredProxyMode) -> Self {
        match v {
            StoredProxyMode::None => Self::None,
            StoredProxyMode::System => Self::System,
            StoredProxyMode::Http => Self::Http,
            StoredProxyMode::Socks5 => Self::Socks5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProxyConfig {
    pub mode: FfiProxyMode,
    pub url: String,
}

impl From<&StoredProxyConfig> for FfiProxyConfig {
    fn from(c: &StoredProxyConfig) -> Self {
        Self {
            mode: c.mode.into(),
            url: c.url.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDatasetStats {
    pub titles_count: u32,
    pub pairs_count: u32,
    pub built_at: Option<String>,
}

impl From<DatasetStats> for FfiDatasetStats {
    fn from(s: DatasetStats) -> Self {
        Self {
            titles_count: s.titles_count,
            pairs_count: s.pairs_count,
            built_at: s.built_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTranslationPref {
    pub source: FfiVideoSourceKind,
    pub translation_id: String,
}

impl From<&StoredMediaTranslation> for FfiTranslationPref {
    fn from(t: &StoredMediaTranslation) -> Self {
        Self {
            source: t.source.into(),
            translation_id: t.translation_id.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiServiceProbe {
    pub name: String,
    pub ok: bool,
    pub latency_ms: u16,
    pub detail: String,
}

pub fn probes_from_diagnostics(d: &ProxyDiagnostics) -> Vec<FfiServiceProbe> {
    d.probes
        .iter()
        .map(|p| FfiServiceProbe {
            name: p.name.to_string(),
            ok: p.ok,
            latency_ms: p.latency_ms,
            detail: p.detail.to_string(),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiConnectAccountRequest {
    AniListToken {
        token: String,
    },
    ShikimoriToken {
        token: String,
        refresh_token: Option<String>,
        expires_at_ms: Option<u64>,
    },
    ShikimoriNickname {
        nickname: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiEvent {
    HomeUpdated {
        snapshot: FfiHomeSnapshot,
    },
    MediaLoaded {
        detail: FfiMediaDetail,
    },
    SearchLoaded {
        results: FfiSearchResults,
    },
    CollectionUpdated {
        items: Vec<FfiCollectionItem>,
    },
    AiringLoaded {
        entries: Vec<FfiAiringEntry>,
    },
    ImageReady {
        media_id: u32,
        variant: FfiImageVariant,
        path: String,
    },
    CacheCleared {
        stats: FfiBlobStats,
    },
    SettingsUpdated {
        settings: FfiAppSettings,
    },
    NetHealthChanged {
        health: FfiNetHealth,
    },
    VideoSourcesLoaded {
        media_id: u32,
        translations: Vec<FfiTranslationOption>,
        episodes: Vec<FfiEpisodeRow>,
    },
    StreamResolved {
        media_id: u32,
        episode: u16,
        stream: FfiResolvedStream,
    },
    ThemesLoaded {
        media_id: u32,
        themes: FfiAnimeThemesList,
    },
    AuthStatusChanged {
        status: FfiAuthStatus,
    },
    AccountSynced {
        summary: FfiAccountSyncSummary,
    },
    DatasetSynced {
        titles_count: u32,
        pairs_count: u32,
    },
    WatchHistoryLoaded {
        entries: Vec<FfiWatchHistoryEntry>,
    },
    HomeFeedPageLoaded {
        page: FfiHomeFeedPage,
    },
    SpotlightLoaded {
        detail: FfiMediaDetail,
    },
    DownloadsUpdated {
        items: Vec<FfiDownloadedEpisode>,
    },
    CommentsLoaded {
        page: FfiCommentsPage,
        media_id: u32,
    },
    CommentsFailed {
        media_id: u32,
        message: String,
    },
    SharedCollectionLoaded {
        snapshot: FfiSharedCollectionSnapshot,
    },
    SkipTimesLoaded {
        media_id: u32,
        episode: u16,
        skips: FfiEpisodeSkipTimes,
    },
    EpisodeFlagsLoaded {
        media_id: u32,
        flags: Vec<FfiEpisodeFlags>,
    },
    RecommendationsLoaded {
        cards: Vec<FfiMediaCard>,
    },
    LibraryInsightsLoaded {
        insights: FfiLibraryInsights,
    },
    PendingSyncCountChanged {
        count: u32,
    },
    WifiSyncStatusChanged {
        snapshot: FfiWifiSyncSnapshot,
    },
    WifiSyncCompleted {
        summary: FfiWifiSyncSummary,
    },
    WatchPartyUpdated {
        snapshot: FfiWatchPartySnapshot,
    },
    WatchPartyPlaybackSync {
        directive: FfiPartySyncDirective,
    },
    ProxyDiagnostics {
        probes: Vec<FfiServiceProbe>,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSharedCollectionEntry {
    pub media_id: u32,
    pub mal_id: Option<u32>,
    pub status: FfiWatchStatus,
    pub progress: u16,
    pub score: Option<u8>,
}

impl From<&SharedCollectionEntry> for FfiSharedCollectionEntry {
    fn from(e: &SharedCollectionEntry) -> Self {
        Self {
            media_id: e.media_id.get(),
            mal_id: e.mal_id.map(MalId::get),
            status: e.status.into(),
            progress: e.progress,
            score: e.score.map(aniwatch_types::Score100::get),
        }
    }
}

impl TryFrom<FfiSharedCollectionEntry> for SharedCollectionEntry {
    type Error = ValidationError;

    fn try_from(e: FfiSharedCollectionEntry) -> Result<Self, Self::Error> {
        Ok(Self {
            media_id: MediaId::try_from(e.media_id)?,
            mal_id: e.mal_id.map(MalId::try_from).transpose()?,
            status: e.status.into(),
            progress: e.progress,
            score: e.score.map(aniwatch_types::Score100::try_from).transpose()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSharedCollectionItem {
    pub entry: FfiSharedCollectionEntry,
    pub card: Option<FfiMediaCard>,
}

impl From<&SharedCollectionItem> for FfiSharedCollectionItem {
    fn from(i: &SharedCollectionItem) -> Self {
        let card = i.card.as_ref().map(|c| FfiMediaCard {
            id: c.id.get(),
            mal_id: c.mal_id.map(MalId::get),
            title: c.title.to_string(),
            russian_title: i.russian_title.as_ref().map(ToString::to_string),
            thumb_url: c.thumb_url.as_ref().map(|u| u.as_str().to_owned()),
            cover_url: c.cover_url.as_ref().map(|u| u.as_str().to_owned()),
            episodes: c.episodes,
            year: c.year,
            score: c.score.map(aniwatch_types::Score100::get),
            format: c.format.into(),
            watch_status: c.watch_status.map(Into::into),
            genres: c.genres.iter().map(|g| g.as_ref().to_owned()).collect(),
        });
        Self {
            entry: (&i.entry).into(),
            card,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiSkipSegment {
    pub start_sec: u32,
    pub end_sec: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiEpisodeSkipTimes {
    pub opening: Option<FfiSkipSegment>,
    pub ending: Option<FfiSkipSegment>,
}

impl From<&aniwatch_types::EpisodeSkipTimes> for FfiEpisodeSkipTimes {
    fn from(s: &aniwatch_types::EpisodeSkipTimes) -> Self {
        Self {
            opening: s.opening.map(|seg| FfiSkipSegment {
                start_sec: seg.start_sec,
                end_sec: seg.end_sec,
            }),
            ending: s.ending.map(|seg| FfiSkipSegment {
                start_sec: seg.start_sec,
                end_sec: seg.end_sec,
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiEpisodeFlags {
    pub episode: u16,
    pub filler: bool,
    pub recap: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCountEntry {
    pub label: String,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLibraryInsights {
    pub top_genres: Vec<FfiCountEntry>,
    pub top_studios: Vec<FfiCountEntry>,
    pub by_year: Vec<FfiCountEntry>,
    pub by_month: Vec<FfiCountEntry>,
    pub recommended_genres: Vec<String>,
}

impl From<&aniwatch_types::LibraryInsights> for FfiLibraryInsights {
    fn from(i: &aniwatch_types::LibraryInsights) -> Self {
        Self {
            top_genres: i
                .top_genres
                .iter()
                .map(|(l, c)| FfiCountEntry {
                    label: l.to_string(),
                    count: *c,
                })
                .collect(),
            top_studios: i
                .top_studios
                .iter()
                .map(|(l, c)| FfiCountEntry {
                    label: l.to_string(),
                    count: *c,
                })
                .collect(),
            by_year: i
                .by_year
                .iter()
                .map(|(y, c)| FfiCountEntry {
                    label: y.to_string(),
                    count: *c,
                })
                .collect(),
            by_month: i
                .by_month
                .iter()
                .map(|(m, c)| FfiCountEntry {
                    label: m.to_string(),
                    count: *c,
                })
                .collect(),
            recommended_genres: i.recommended_genres.iter().map(ToString::to_string).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMediaTags {
    pub media_id: u32,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAiringNotification {
    pub media_id: u32,
    pub episode: u16,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSharedCollectionSnapshot {
    pub title: String,
    pub source_url: String,
    pub items: Vec<FfiSharedCollectionItem>,
}

impl From<&SharedCollectionSnapshot> for FfiSharedCollectionSnapshot {
    fn from(s: &SharedCollectionSnapshot) -> Self {
        Self {
            title: s.title.to_string(),
            source_url: s.source_url.to_string(),
            items: s.items.iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMagicLink {
    Anime {
        media_id: u32,
        mal_id: Option<u32>,
    },
    Collection {
        title: String,
        entries: Vec<FfiSharedCollectionEntry>,
    },
    WatchParty {
        invite: FfiWatchPartyInvite,
    },
}

impl From<MagicLink> for FfiMagicLink {
    fn from(link: MagicLink) -> Self {
        match link {
            MagicLink::Anime { media_id, mal_id } => Self::Anime {
                media_id: media_id.get(),
                mal_id: mal_id.map(MalId::get),
            },
            MagicLink::Collection(payload) => Self::Collection {
                title: payload.title.to_string(),
                entries: payload.entries.iter().map(Into::into).collect(),
            },
            MagicLink::WatchParty(invite) => Self::WatchParty {
                invite: (&invite).into(),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiWifiDevicePlatform {
    Desktop,
    Android,
    Unknown,
}

impl From<aniwatch_types::WifiDevicePlatform> for FfiWifiDevicePlatform {
    fn from(p: aniwatch_types::WifiDevicePlatform) -> Self {
        match p {
            aniwatch_types::WifiDevicePlatform::Desktop => Self::Desktop,
            aniwatch_types::WifiDevicePlatform::Android => Self::Android,
            aniwatch_types::WifiDevicePlatform::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWifiSyncConfig {
    pub enabled: bool,
    pub device_name: String,
    pub auto_sync: bool,
    pub sync_downloads: bool,
}

impl From<&aniwatch_types::WifiSyncConfig> for FfiWifiSyncConfig {
    fn from(c: &aniwatch_types::WifiSyncConfig) -> Self {
        Self {
            enabled: c.enabled,
            device_name: c.device_name.to_string(),
            auto_sync: c.auto_sync,
            sync_downloads: c.sync_downloads,
        }
    }
}

impl From<FfiWifiSyncConfig> for aniwatch_types::WifiSyncConfig {
    fn from(c: FfiWifiSyncConfig) -> Self {
        Self {
            enabled: c.enabled,
            device_name: smol_str::SmolStr::from(c.device_name),
            auto_sync: c.auto_sync,
            sync_downloads: c.sync_downloads,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWifiPairingSession {
    pub pin: String,
    pub expires_at_ms: u64,
    pub local_addr: String,
    pub port: u16,
}

impl From<&aniwatch_types::WifiPairingSession> for FfiWifiPairingSession {
    fn from(p: &aniwatch_types::WifiPairingSession) -> Self {
        Self {
            pin: p.pin.to_string(),
            expires_at_ms: p.expires_at_ms,
            local_addr: p.local_addr.to_string(),
            port: p.port,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWifiDiscoveredPeer {
    pub device_id: String,
    pub device_name: String,
    pub addr: String,
    pub port: u16,
    pub platform: FfiWifiDevicePlatform,
    pub pairing_open: bool,
    pub paired: bool,
    pub last_seen_ms: u64,
}

impl From<&aniwatch_types::WifiDiscoveredPeer> for FfiWifiDiscoveredPeer {
    fn from(p: &aniwatch_types::WifiDiscoveredPeer) -> Self {
        Self {
            device_id: p.device_id.to_string(),
            device_name: p.device_name.to_string(),
            addr: p.addr.to_string(),
            port: p.port,
            platform: p.platform.into(),
            pairing_open: p.pairing_open,
            paired: p.paired,
            last_seen_ms: p.last_seen_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWifiPairedPeer {
    pub device_id: String,
    pub device_name: String,
    pub last_addr: Option<String>,
    pub last_synced_at_ms: Option<u64>,
    pub paired_at_ms: u64,
    pub online: bool,
    pub remote_downloads_count: u32,
}

impl From<&aniwatch_types::WifiPairedPeer> for FfiWifiPairedPeer {
    fn from(p: &aniwatch_types::WifiPairedPeer) -> Self {
        Self {
            device_id: p.device_id.to_string(),
            device_name: p.device_name.to_string(),
            last_addr: p.last_addr.as_ref().map(ToString::to_string),
            last_synced_at_ms: p.last_synced_at_ms,
            paired_at_ms: p.paired_at_ms,
            online: p.online,
            remote_downloads_count: p.remote_downloads_count,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWifiTransferProgress {
    pub peer_name: String,
    pub media_title: String,
    pub episode: u16,
    pub completed_files: u32,
    pub total_files: u32,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
}

impl From<&aniwatch_types::WifiTransferProgress> for FfiWifiTransferProgress {
    fn from(t: &aniwatch_types::WifiTransferProgress) -> Self {
        Self {
            peer_name: t.peer_name.to_string(),
            media_title: t.media_title.to_string(),
            episode: t.episode,
            completed_files: t.completed_files,
            total_files: t.total_files,
            bytes_transferred: t.bytes_transferred,
            total_bytes: t.total_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWifiSyncSummary {
    pub peer_device_id: String,
    pub peer_name: String,
    pub collection_imported: u32,
    pub collection_pushed: u32,
    pub history_imported: u32,
    pub tags_merged: u32,
    pub translations_merged: u32,
    pub settings_updated: bool,
    pub downloads_transferred: u32,
    pub synced_at_ms: u64,
}

impl From<&aniwatch_types::WifiSyncSummary> for FfiWifiSyncSummary {
    fn from(s: &aniwatch_types::WifiSyncSummary) -> Self {
        Self {
            peer_device_id: s.peer_device_id.to_string(),
            peer_name: s.peer_name.to_string(),
            collection_imported: s.collection_imported,
            collection_pushed: s.collection_pushed,
            history_imported: s.history_imported,
            tags_merged: s.tags_merged,
            translations_merged: s.translations_merged,
            settings_updated: s.settings_updated,
            downloads_transferred: s.downloads_transferred,
            synced_at_ms: s.synced_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWifiSyncSnapshot {
    pub config: FfiWifiSyncConfig,
    pub running: bool,
    pub device_id: String,
    pub local_ip: Option<String>,
    pub listen_port: u16,
    pub pairing: Option<FfiWifiPairingSession>,
    pub discovered_peers: Vec<FfiWifiDiscoveredPeer>,
    pub paired_peers: Vec<FfiWifiPairedPeer>,
    pub syncing: bool,
    pub transfer: Option<FfiWifiTransferProgress>,
    pub last_summary: Option<FfiWifiSyncSummary>,
    pub last_error: Option<String>,
}

impl From<&aniwatch_types::WifiSyncSnapshot> for FfiWifiSyncSnapshot {
    fn from(s: &aniwatch_types::WifiSyncSnapshot) -> Self {
        Self {
            config: (&s.config).into(),
            running: s.running,
            device_id: s.device_id.to_string(),
            local_ip: s.local_ip.as_ref().map(ToString::to_string),
            listen_port: s.listen_port,
            pairing: s.pairing.as_ref().map(Into::into),
            discovered_peers: s.discovered_peers.iter().map(Into::into).collect(),
            paired_peers: s.paired_peers.iter().map(Into::into).collect(),
            syncing: s.syncing,
            transfer: s.transfer.as_ref().map(Into::into),
            last_summary: s.last_summary.as_ref().map(Into::into),
            last_error: s.last_error.as_ref().map(ToString::to_string),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPortablePlayerPrefs {
    pub auto_skip_ending: bool,
    pub auto_next_on_ending: bool,
    pub hud_auto_hide_ms: u32,
    pub preferred_audio_lang: Option<String>,
    pub preferred_sub_lang: Option<String>,
    pub sub_scale_pct: u16,
    pub sub_pos: u8,
    pub sub_delay_ms: i32,
    pub audio_normalize: bool,
    pub remember_volume: bool,
    pub remember_speed: bool,
    pub source_priority: u8,
    pub auto_fallback_source: bool,
    pub airing_notifications: bool,
    pub hide_fillers_default: bool,
}

impl From<&aniwatch_types::PortablePlayerPrefs> for FfiPortablePlayerPrefs {
    fn from(p: &aniwatch_types::PortablePlayerPrefs) -> Self {
        Self {
            auto_skip_ending: p.auto_skip_ending,
            auto_next_on_ending: p.auto_next_on_ending,
            hud_auto_hide_ms: p.hud_auto_hide_ms,
            preferred_audio_lang: p.preferred_audio_lang.as_ref().map(ToString::to_string),
            preferred_sub_lang: p.preferred_sub_lang.as_ref().map(ToString::to_string),
            sub_scale_pct: p.sub_scale_pct,
            sub_pos: p.sub_pos,
            sub_delay_ms: p.sub_delay_ms,
            audio_normalize: p.audio_normalize,
            remember_volume: p.remember_volume,
            remember_speed: p.remember_speed,
            source_priority: p.source_priority,
            auto_fallback_source: p.auto_fallback_source,
            airing_notifications: p.airing_notifications,
            hide_fillers_default: p.hide_fillers_default,
        }
    }
}

impl From<FfiPortablePlayerPrefs> for aniwatch_types::PortablePlayerPrefs {
    fn from(p: FfiPortablePlayerPrefs) -> Self {
        Self {
            auto_skip_ending: p.auto_skip_ending,
            auto_next_on_ending: p.auto_next_on_ending,
            hud_auto_hide_ms: p.hud_auto_hide_ms,
            preferred_audio_lang: p.preferred_audio_lang.map(smol_str::SmolStr::from),
            preferred_sub_lang: p.preferred_sub_lang.map(smol_str::SmolStr::from),
            sub_scale_pct: p.sub_scale_pct,
            sub_pos: p.sub_pos,
            sub_delay_ms: p.sub_delay_ms,
            audio_normalize: p.audio_normalize,
            remember_volume: p.remember_volume,
            remember_speed: p.remember_speed,
            source_priority: p.source_priority,
            auto_fallback_source: p.auto_fallback_source,
            airing_notifications: p.airing_notifications,
            hide_fillers_default: p.hide_fillers_default,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPartyRole {
    Host,
    Guest,
}

impl From<aniwatch_types::PartyRole> for FfiPartyRole {
    fn from(v: aniwatch_types::PartyRole) -> Self {
        match v {
            aniwatch_types::PartyRole::Host => Self::Host,
            aniwatch_types::PartyRole::Guest => Self::Guest,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPartyControlMode {
    Everyone,
    HostOnly,
}

impl From<aniwatch_types::PartyControlMode> for FfiPartyControlMode {
    fn from(v: aniwatch_types::PartyControlMode) -> Self {
        match v {
            aniwatch_types::PartyControlMode::Everyone => Self::Everyone,
            aniwatch_types::PartyControlMode::HostOnly => Self::HostOnly,
        }
    }
}

impl From<FfiPartyControlMode> for aniwatch_types::PartyControlMode {
    fn from(v: FfiPartyControlMode) -> Self {
        match v {
            FfiPartyControlMode::Everyone => Self::Everyone,
            FfiPartyControlMode::HostOnly => Self::HostOnly,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPartyConnectionState {
    Idle,
    Starting,
    Connecting,
    Connected,
    Reconnecting,
    Error,
}

impl From<aniwatch_types::PartyConnectionState> for FfiPartyConnectionState {
    fn from(v: aniwatch_types::PartyConnectionState) -> Self {
        match v {
            aniwatch_types::PartyConnectionState::Idle => Self::Idle,
            aniwatch_types::PartyConnectionState::Starting => Self::Starting,
            aniwatch_types::PartyConnectionState::Connecting => Self::Connecting,
            aniwatch_types::PartyConnectionState::Connected => Self::Connected,
            aniwatch_types::PartyConnectionState::Reconnecting => Self::Reconnecting,
            aniwatch_types::PartyConnectionState::Error => Self::Error,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPartyConnectionPath {
    Unknown,
    Direct,
    Relay,
    Local,
}

impl From<aniwatch_types::PartyConnectionPath> for FfiPartyConnectionPath {
    fn from(v: aniwatch_types::PartyConnectionPath) -> Self {
        match v {
            aniwatch_types::PartyConnectionPath::Unknown => Self::Unknown,
            aniwatch_types::PartyConnectionPath::Direct => Self::Direct,
            aniwatch_types::PartyConnectionPath::Relay => Self::Relay,
            aniwatch_types::PartyConnectionPath::Local => Self::Local,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWatchPartyInvite {
    pub host_id: Vec<u8>,
    pub room_secret: Vec<u8>,
    pub relay_url: Option<String>,
    pub direct_addrs: Vec<String>,
    pub media_id: Option<u32>,
    pub mal_id: Option<u32>,
    pub episode: Option<u16>,
}

impl From<&aniwatch_types::WatchPartyInvite> for FfiWatchPartyInvite {
    fn from(i: &aniwatch_types::WatchPartyInvite) -> Self {
        Self {
            host_id: i.host_id.to_vec(),
            room_secret: i.room_secret.to_vec(),
            relay_url: i.relay_url.as_ref().map(ToString::to_string),
            direct_addrs: i.direct_addrs.iter().map(ToString::to_string).collect(),
            media_id: i.media_id.map(MediaId::get),
            mal_id: i.mal_id.map(MalId::get),
            episode: i.episode,
        }
    }
}

impl TryFrom<FfiWatchPartyInvite> for aniwatch_types::WatchPartyInvite {
    type Error = crate::error::AniwatchFfiError;

    fn try_from(i: FfiWatchPartyInvite) -> Result<Self, Self::Error> {
        let host_id: [u8; 32] = i.host_id.try_into().map_err(|_| {
            crate::error::AniwatchFfiError::Validation {
                msg: "host_id must be 32 bytes".to_owned(),
            }
        })?;
        let room_secret: [u8; 16] = i.room_secret.try_into().map_err(|_| {
            crate::error::AniwatchFfiError::Validation {
                msg: "room_secret must be 16 bytes".to_owned(),
            }
        })?;
        let media_id = i.media_id.map(MediaId::try_from).transpose()?;
        let mal_id = i.mal_id.map(MalId::try_from).transpose()?;
        Ok(Self {
            host_id,
            room_secret,
            relay_url: i.relay_url.map(smol_str::SmolStr::from),
            direct_addrs: i
                .direct_addrs
                .into_iter()
                .map(smol_str::SmolStr::from)
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            media_id,
            mal_id,
            episode: i.episode,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPartyMediaTarget {
    pub media_id: u32,
    pub mal_id: Option<u32>,
    pub title: String,
    pub episode: u16,
    pub source: FfiVideoSourceKind,
    pub translation_id: String,
    pub translation_name: String,
}

impl From<&aniwatch_types::PartyMediaTarget> for FfiPartyMediaTarget {
    fn from(m: &aniwatch_types::PartyMediaTarget) -> Self {
        Self {
            media_id: m.media_id.get(),
            mal_id: m.mal_id.map(MalId::get),
            title: m.title.to_string(),
            episode: m.episode,
            source: m.source.into(),
            translation_id: m.translation_id.to_string(),
            translation_name: m.translation_name.to_string(),
        }
    }
}

impl TryFrom<FfiPartyMediaTarget> for aniwatch_types::PartyMediaTarget {
    type Error = crate::error::AniwatchFfiError;

    fn try_from(m: FfiPartyMediaTarget) -> Result<Self, Self::Error> {
        Ok(Self {
            media_id: MediaId::try_from(m.media_id)?,
            mal_id: m.mal_id.map(MalId::try_from).transpose()?,
            title: smol_str::SmolStr::from(m.title),
            episode: m.episode,
            source: m.source.into(),
            translation_id: smol_str::SmolStr::from(m.translation_id),
            translation_name: smol_str::SmolStr::from(m.translation_name),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPartyPlaybackState {
    pub seq: u64,
    pub media: Option<FfiPartyMediaTarget>,
    pub playing: bool,
    pub anchor_pos_ms: u64,
    pub anchor_room_ms: i64,
    pub speed_x100: u16,
    pub waiting_for_peer: Option<String>,
}

impl From<&aniwatch_types::PartyPlaybackState> for FfiPartyPlaybackState {
    fn from(s: &aniwatch_types::PartyPlaybackState) -> Self {
        Self {
            seq: s.seq,
            media: s.media.as_ref().map(Into::into),
            playing: s.playing,
            anchor_pos_ms: s.anchor_pos_ms,
            anchor_room_ms: s.anchor_room_ms,
            speed_x100: s.speed_x100,
            waiting_for_peer: s.waiting_for_peer.as_ref().map(ToString::to_string),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPartyMember {
    pub peer_id: String,
    pub nickname: String,
    pub role: FfiPartyRole,
    pub buffering: bool,
    pub rtt_ms: Option<u32>,
    pub is_self: bool,
}

impl From<&aniwatch_types::PartyMember> for FfiPartyMember {
    fn from(m: &aniwatch_types::PartyMember) -> Self {
        Self {
            peer_id: m.peer_id.to_string(),
            nickname: m.nickname.to_string(),
            role: m.role.into(),
            buffering: m.buffering,
            rtt_ms: m.rtt_ms,
            is_self: m.is_self,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPartyChatMessage {
    pub id: u64,
    pub sender_id: String,
    pub sender_name: String,
    pub text: String,
    pub timestamp_ms: u64,
    pub system: bool,
}

impl From<&aniwatch_types::PartyChatMessage> for FfiPartyChatMessage {
    fn from(m: &aniwatch_types::PartyChatMessage) -> Self {
        Self {
            id: m.id,
            sender_id: m.sender_id.to_string(),
            sender_name: m.sender_name.to_string(),
            text: m.text.to_string(),
            timestamp_ms: m.timestamp_ms,
            system: m.system,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWatchPartySnapshot {
    pub active: bool,
    pub role: FfiPartyRole,
    pub state: FfiPartyConnectionState,
    pub path: FfiPartyConnectionPath,
    pub control_mode: FfiPartyControlMode,
    pub invite_url: Option<String>,
    pub self_nickname: String,
    pub clock_offset_ms: i64,
    pub playback: FfiPartyPlaybackState,
    pub members: Vec<FfiPartyMember>,
    pub messages: Vec<FfiPartyChatMessage>,
    pub last_error: Option<String>,
}

impl From<&aniwatch_types::WatchPartySnapshot> for FfiWatchPartySnapshot {
    fn from(s: &aniwatch_types::WatchPartySnapshot) -> Self {
        Self {
            active: s.active,
            role: s.role.into(),
            state: s.state.into(),
            path: s.path.into(),
            control_mode: s.control_mode.into(),
            invite_url: s.invite_url.as_ref().map(ToString::to_string),
            self_nickname: s.self_nickname.to_string(),
            clock_offset_ms: s.clock_offset_ms,
            playback: (&s.playback).into(),
            members: s.members.iter().map(Into::into).collect(),
            messages: s.messages.iter().map(Into::into).collect(),
            last_error: s.last_error.as_ref().map(ToString::to_string),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPartySyncDirective {
    pub seq: u64,
    pub media: Option<FfiPartyMediaTarget>,
    pub should_play: bool,
    pub target_pos_ms: u64,
    pub speed_x100: u16,
    pub force_seek: bool,
    pub reason: String,
}

impl From<&aniwatch_types::PartySyncDirective> for FfiPartySyncDirective {
    fn from(d: &aniwatch_types::PartySyncDirective) -> Self {
        Self {
            seq: d.seq,
            media: d.media.as_ref().map(Into::into),
            should_play: d.should_play,
            target_pos_ms: d.target_pos_ms,
            speed_x100: d.speed_x100,
            force_seek: d.force_seek,
            reason: d.reason.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPartyPlaybackAction {
    Play {
        pos_ms: u64,
    },
    Pause {
        pos_ms: u64,
    },
    Seek {
        pos_ms: u64,
    },
    SetSpeed {
        speed_x100: u16,
        pos_ms: u64,
    },
    SwitchMedia {
        media: FfiPartyMediaTarget,
        pos_ms: u64,
        playing: bool,
    },
}

impl TryFrom<FfiPartyPlaybackAction> for aniwatch_types::PartyPlaybackAction {
    type Error = crate::error::AniwatchFfiError;

    fn try_from(a: FfiPartyPlaybackAction) -> Result<Self, Self::Error> {
        Ok(match a {
            FfiPartyPlaybackAction::Play { pos_ms } => Self::Play { pos_ms },
            FfiPartyPlaybackAction::Pause { pos_ms } => Self::Pause { pos_ms },
            FfiPartyPlaybackAction::Seek { pos_ms } => Self::Seek { pos_ms },
            FfiPartyPlaybackAction::SetSpeed { speed_x100, pos_ms } => {
                Self::SetSpeed { speed_x100, pos_ms }
            }
            FfiPartyPlaybackAction::SwitchMedia {
                media,
                pos_ms,
                playing,
            } => Self::SwitchMedia {
                media: Box::new(media.try_into()?),
                pos_ms,
                playing,
            },
        })
    }
}
