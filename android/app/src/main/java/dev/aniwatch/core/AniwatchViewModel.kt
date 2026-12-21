package dev.aniwatch.core

import android.app.Application
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.wifi.WifiManager
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import java.time.Instant
import java.time.ZoneOffset
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.aniwatch_ffi.FfiAccountSyncSummary
import uniffi.aniwatch_ffi.FfiAiringEntry
import uniffi.aniwatch_ffi.FfiAnimeThemesList
import uniffi.aniwatch_ffi.FfiAppSettings
import uniffi.aniwatch_ffi.FfiAuthStatus
import uniffi.aniwatch_ffi.FfiBlobStats
import uniffi.aniwatch_ffi.FfiCatalogSort
import uniffi.aniwatch_ffi.FfiCatalogSource
import uniffi.aniwatch_ffi.FfiCollectionItem
import uniffi.aniwatch_ffi.FfiComment
import uniffi.aniwatch_ffi.FfiConnectAccountRequest
import uniffi.aniwatch_ffi.FfiDatasetStats
import uniffi.aniwatch_ffi.FfiDownloadEpisodeRequest
import uniffi.aniwatch_ffi.FfiDownloadStatus
import uniffi.aniwatch_ffi.FfiDownloadedEpisode
import uniffi.aniwatch_ffi.FfiEpisodeFlags
import uniffi.aniwatch_ffi.FfiEpisodeRow
import uniffi.aniwatch_ffi.FfiEvent
import uniffi.aniwatch_ffi.FfiHlsProxySession
import uniffi.aniwatch_ffi.FfiHomeSnapshot
import uniffi.aniwatch_ffi.FfiImageTarget
import uniffi.aniwatch_ffi.FfiImageVariant
import uniffi.aniwatch_ffi.FfiLibraryInsights
import uniffi.aniwatch_ffi.FfiLoadPriority
import uniffi.aniwatch_ffi.FfiMagicLink
import uniffi.aniwatch_ffi.FfiMediaCard
import uniffi.aniwatch_ffi.FfiMediaDetail
import uniffi.aniwatch_ffi.FfiMediaFormat
import uniffi.aniwatch_ffi.FfiMediaSeason
import uniffi.aniwatch_ffi.FfiNetHealth
import uniffi.aniwatch_ffi.FfiOAuthProvider
import uniffi.aniwatch_ffi.FfiPlayerUpscaleMode
import uniffi.aniwatch_ffi.FfiProxyConfig
import uniffi.aniwatch_ffi.FfiProxyMode
import uniffi.aniwatch_ffi.FfiRelatedMedia
import uniffi.aniwatch_ffi.FfiResolvedStream
import uniffi.aniwatch_ffi.FfiSearchFilter
import uniffi.aniwatch_ffi.FfiSearchResults
import uniffi.aniwatch_ffi.FfiServiceProbe
import uniffi.aniwatch_ffi.FfiSharedCollectionSnapshot
import uniffi.aniwatch_ffi.FfiShelfKind
import uniffi.aniwatch_ffi.FfiShelfSnapshot
import uniffi.aniwatch_ffi.FfiThemeSkin
import uniffi.aniwatch_ffi.FfiTranslationOption
import uniffi.aniwatch_ffi.FfiTranslationPref
import uniffi.aniwatch_ffi.FfiVideoQuality
import uniffi.aniwatch_ffi.FfiVideoSourceKind
import uniffi.aniwatch_ffi.FfiViewportRange
import uniffi.aniwatch_ffi.FfiWatchHistoryEntry
import uniffi.aniwatch_ffi.FfiWatchStatus
import uniffi.aniwatch_ffi.FfiPortablePlayerPrefs
import uniffi.aniwatch_ffi.FfiPartyControlMode
import uniffi.aniwatch_ffi.FfiPartyMediaTarget
import uniffi.aniwatch_ffi.FfiPartyPlaybackAction
import uniffi.aniwatch_ffi.FfiPartySyncDirective
import uniffi.aniwatch_ffi.FfiWatchPartyInvite
import uniffi.aniwatch_ffi.FfiWatchPartySnapshot
import uniffi.aniwatch_ffi.FfiWifiSyncConfig
import uniffi.aniwatch_ffi.FfiWifiSyncSnapshot

data class ActivePlayback(
    val mediaId: UInt,
    val episode: UShort,
    val title: String,
    val stream: FfiResolvedStream,
    val proxyUrl: String? = null,
    val isOffline: Boolean = false,
    val localFilePath: String? = null,
    val translation: FfiTranslationOption? = null,
    val quality: FfiVideoQuality = FfiVideoQuality.Q1080,
    val episodes: List<FfiEpisodeRow> = emptyList(),
    val openingStartSec: UInt? = null,
    val openingEndSec: UInt? = null,
    val endingStartSec: UInt? = null,
    val endingEndSec: UInt? = null,
    val initialPositionSec: UInt = 0u,
    val related: List<FfiRelatedMedia> = emptyList(),
)

data class PlaybackProgressHud(
    val isPlaying: Boolean = false,
    val positionSec: Long = 0L,
    val durationSec: Long = 0L,
)

data class AniwatchUiState(
    val home: FfiHomeSnapshot? = null,
    val homeRefreshing: Boolean = false,
    val homeLoadFailed: Boolean = false,
    val spotlightIds: List<UInt> = emptyList(),
    val spotlightSeed: Long = 0L,
    val spotlightLastMs: Long? = null,
    val spotlightDetails: Map<UInt, FfiMediaDetail> = emptyMap(),
    val homeFeedCards: List<FfiMediaCard> = emptyList(),
    val homeFeedPage: UShort = 0u,
    val homeFeedHasMore: Boolean = true,
    val homeFeedLoading: Boolean = false,

    val searchQuery: String = "",
    val searchFormat: FfiMediaFormat? = null,
    val searchSeason: FfiMediaSeason? = null,
    val searchYear: UShort? = null,
    val searchGenres: List<String> = emptyList(),
    val searchStudio: String? = null,
    val searchSort: FfiCatalogSort = FfiCatalogSort.POPULARITY,
    val hideCompleted: Boolean = false,
    val searchLoading: Boolean = false,
    val searchResults: FfiSearchResults? = null,
    val searchCards: List<FfiMediaCard> = emptyList(),

    val activeDetailId: UInt? = null,
    val selectedDetail: FfiMediaDetail? = null,
    val detailLoading: Boolean = false,
    val sourcesLoading: Boolean = false,
    val translations: List<FfiTranslationOption> = emptyList(),
    val selectedTranslationPref: FfiTranslationPref? = null,
    val episodes: List<FfiEpisodeRow> = emptyList(),
    val themes: FfiAnimeThemesList? = null,

    val comments: List<FfiComment> = emptyList(),
    val commentsPage: UShort = 0u,
    val commentsHasMore: Boolean = false,
    val commentsDesc: Boolean = true,
    val commentsLoading: Boolean = false,
    val commentsError: String? = null,

    val collection: List<FfiCollectionItem> = emptyList(),
    val watchHistory: List<FfiWatchHistoryEntry> = emptyList(),
    val downloads: List<FfiDownloadedEpisode> = emptyList(),
    val airing: List<FfiAiringEntry> = emptyList(),
    val airingLoading: Boolean = false,

    val settings: FfiAppSettings = FfiAppSettings(
        preferRussianTitles = true,
        autoSkipOpening = false,
        autoNextEpisode = true,
        coverCacheBudgetMib = 256u,
        maxConcurrentImages = 4u,
        preferredQuality = 1080u,
        catalogSource = FfiCatalogSource.AUTO,
        themeSkin = FfiThemeSkin.AMOLED,
        playerUpscale = FfiPlayerUpscaleMode.HIGH_QUALITY,
        censorshipEnabled = true,
    ),
    val autoSkipEnding: Boolean = false,
    val autoNextOnEnding: Boolean = false,
    val sourcePriority: Int = 0,
    val autoFallbackSource: Boolean = true,
    val airingNotifications: Boolean = true,
    val hideFillersDefault: Boolean = false,
    val episodeFlags: Map<UShort, FfiEpisodeFlags> = emptyMap(),
    val recommendations: List<FfiMediaCard> = emptyList(),
    val libraryInsights: FfiLibraryInsights? = null,
    val collectionTags: Map<UInt, List<String>> = emptyMap(),
    val pendingSyncCount: UInt = 0u,
    val wifiSync: FfiWifiSyncSnapshot? = null,
    val blobStats: FfiBlobStats = FfiBlobStats(0u, 0u, 256u * 1024u * 1024u),
    val datasetStats: FfiDatasetStats = FfiDatasetStats(0u, 0u, null),
    val proxyConfig: FfiProxyConfig = FfiProxyConfig(FfiProxyMode.NONE, ""),
    val proxyDiagnostics: List<FfiServiceProbe>? = null,
    val testingProxy: Boolean = false,
    val syncingDataset: Boolean = false,
    val authStatus: FfiAuthStatus = FfiAuthStatus(null, null),
    val lastSync: FfiAccountSyncSummary? = null,
    val netHealth: FfiNetHealth = FfiNetHealth(
        online = true,
        anilistRateLimited = false,
        anilistBlocked = false,
        activeSource = FfiCatalogSource.AUTO,
        retryAfterSecs = 0u,
        inFlight = 0u,
    ),

    val activePlayback: ActivePlayback? = null,
    val playbackMinimized: Boolean = false,
    val playbackHud: PlaybackProgressHud = PlaybackProgressHud(),

    val imageVariantPaths: Map<Pair<UInt, FfiImageVariant>, String> = emptyMap(),
    val networkGeneration: Int = 0,
    val sharedCollection: FfiSharedCollectionSnapshot? = null,
    val sharedCollectionLoading: Boolean = false,
    val sharedCollectionError: String? = null,
    val pendingOpenMediaId: UInt? = null,
    val pendingOpenSharedCollection: Boolean = false,
    val watchParty: FfiWatchPartySnapshot? = null,
    val pendingPartyDirective: FfiPartySyncDirective? = null,
    val errorMessage: String? = null,
    val infoMessage: String? = null,
)

internal data class NetworkSignature(
    val networkHandle: Long,
    val hasVpn: Boolean,
    val hasInternet: Boolean,
    val validated: Boolean,
)

internal fun shouldTriggerNetworkRecovery(
    previous: NetworkSignature?,
    current: NetworkSignature?,
): Boolean {
    if (previous == null || current == null || !current.hasInternet) return false
    return previous.networkHandle != current.networkHandle ||
        previous.hasVpn != current.hasVpn ||
        (!previous.hasInternet && current.hasInternet) ||
        (!previous.validated && current.validated)
}

internal fun hasRecoverableFailure(state: AniwatchUiState): Boolean =
    state.homeLoadFailed ||
        (state.home == null && !state.homeRefreshing) ||
        (state.home != null && state.homeFeedCards.isEmpty() && !state.homeFeedLoading) ||
        (state.searchResults == null && state.searchCards.isEmpty() && !state.searchLoading) ||
        (state.airing.isEmpty() && !state.airingLoading) ||
        !state.netHealth.online ||
        state.netHealth.anilistBlocked ||
        (state.activeDetailId != null && (
            (state.selectedDetail == null && !state.detailLoading) ||
                (state.translations.isEmpty() && !state.sourcesLoading) ||
                state.commentsError != null
            ))

// Keep viewport preloading and Compose on the same BlobStore key.
val FfiMediaCard.posterVariant: FfiImageVariant
    get() = if (coverUrl != null) FfiImageVariant.COVER else FfiImageVariant.THUMB

fun FfiMediaCard.posterTarget(): FfiImageTarget =
    FfiImageTarget(id, if (coverUrl == null) thumbUrl else null, coverUrl, null)

private fun mergeCards(previous: List<FfiMediaCard>, page: UShort, incoming: List<FfiMediaCard>): List<FfiMediaCard> {
    val base = if (page <= 1u) emptyList() else previous
    val seen = base.mapTo(HashSet(base.size + incoming.size)) { it.id }
    return buildList(base.size + incoming.size) {
        addAll(base)
        incoming.filterTo(this) { seen.add(it.id) }
    }
}

private const val SPOTLIGHT_MIN_SCORE = 60
private const val SPOTLIGHT_LIMIT = 8

private fun splitMix64(seed: ULong): ULong {
    var x = seed + 0x9E3779B97F4A7C15UL
    x = (x xor (x shr 30)) * 0xBF58476D1CE4E5B9UL
    x = (x xor (x shr 27)) * 0x94D049BB133111EBUL
    return x xor (x shr 31)
}

private fun freshSpotlightSeed(): Long {
    val mixed = splitMix64(System.currentTimeMillis().toULong() xor System.nanoTime().toULong())
    return (mixed or 1UL).toLong()
}

private fun selectSpotlightIds(
    shelves: List<FfiShelfSnapshot>,
    currentYear: Int,
    seed: Long,
    avoidIds: List<UInt>,
    limit: Int = SPOTLIGHT_LIMIT,
): List<UInt> {
    if (limit <= 0 || shelves.isEmpty()) return emptyList()
    val recentMinYear = (currentYear - 1).coerceAtLeast(0)
    val seen = HashSet<UInt>(64)
    val tiers = Array(6) { ArrayList<UInt>() }

    for (airingPass in arrayOf(true, false)) {
        for (shelf in shelves) {
            val isAiring = shelf.kind == FfiShelfKind.AIRING
            if (isAiring != airingPass) continue
            for (card in shelf.cards) {
                if (!seen.add(card.id)) continue
                val goodScore = (card.score?.toInt() ?: 0) > SPOTLIGHT_MIN_SCORE
                val isNew = (card.year?.toInt() ?: -1) >= recentMinYear
                val tier = when {
                    isAiring && goodScore && isNew -> 0
                    isAiring && goodScore -> 1
                    !isAiring && goodScore && isNew -> 2
                    !isAiring && goodScore -> 3
                    isAiring -> 4
                    else -> 5
                }
                tiers[tier].add(card.id)
            }
        }
    }

    val avoidSet = if (avoidIds.isEmpty()) emptySet() else avoidIds.toHashSet()
    val out = ArrayList<UInt>(limit)
    for (idx in tiers.indices) {
        if (out.size >= limit) break
        val tier = tiers[idx]
        if (tier.isEmpty()) continue
        if (seed != 0L) {
            var state = splitMix64(seed.toULong() xor (idx + 1).toULong())
            for (i in tier.size - 1 downTo 1) {
                state = splitMix64(state)
                val j = (state % (i + 1).toULong()).toInt()
                val tmp = tier[i]
                tier[i] = tier[j]
                tier[j] = tmp
            }
            if (avoidSet.isNotEmpty()) {
                val unseen = ArrayList<UInt>(tier.size)
                val repeated = ArrayList<UInt>()
                for (id in tier) {
                    if (id in avoidSet) repeated.add(id) else unseen.add(id)
                }
                tier.clear()
                tier.addAll(unseen)
                tier.addAll(repeated)
            }
        }
        val remaining = limit - out.size
        for (i in 0 until minOf(remaining, tier.size)) {
            out.add(tier[i])
        }
    }
    return out
}

fun reduceUiState(state: AniwatchUiState, event: FfiEvent): AniwatchUiState = when (event) {
    is FfiEvent.HomeUpdated -> {
        val genMs = event.snapshot.generatedAtMs.toLong()
        val currentYear = if (genMs > 0L) {
            Instant.ofEpochMilli(genMs).atOffset(ZoneOffset.UTC).year
        } else {
            Instant.now().atOffset(ZoneOffset.UTC).year
        }
        val allPresent = state.spotlightIds.size >= SPOTLIGHT_LIMIT &&
            state.spotlightIds.all { id -> event.snapshot.shelves.any { s -> s.cards.any { it.id == id } } }
        val keepInitialOnBgSwr = genMs > 0L &&
            !event.snapshot.fromCache &&
            allPresent &&
            state.home?.fromCache == true &&
            !state.homeRefreshing &&
            state.spotlightLastMs != null &&
            (genMs - state.spotlightLastMs) in 0L until 5_000L

        val (spotIds, nextSeed) = when {
            genMs == 0L && state.spotlightSeed == 0L -> {
                selectSpotlightIds(event.snapshot.shelves, currentYear, 0L, emptyList()) to 0L
            }
            keepInitialOnBgSwr -> {
                state.spotlightIds to state.spotlightSeed
            }
            else -> {
                val seed = if (state.spotlightLastMs != null || state.spotlightSeed != 0L) {
                    val base = if (state.spotlightSeed != 0L) state.spotlightSeed.toULong() else 1UL
                    (splitMix64(base xor genMs.toULong()) or 1UL).toLong()
                } else {
                    (splitMix64(genMs.toULong()) or 1UL).toLong()
                }
                val avoid = if (state.spotlightIds.isNotEmpty()) state.spotlightIds else emptyList()
                selectSpotlightIds(event.snapshot.shelves, currentYear, seed, avoid) to seed
            }
        }
        state.copy(
            home = event.snapshot,
            homeLoadFailed = false,
            homeRefreshing = false,
            spotlightIds = spotIds,
            spotlightSeed = nextSeed,
            spotlightLastMs = if (genMs > 0L) genMs else state.spotlightLastMs,
            netHealth = event.snapshot.netHealth,
        )
    }

    is FfiEvent.SpotlightLoaded -> state.copy(
        spotlightDetails = state.spotlightDetails + (event.detail.card.id to event.detail),
    )

    is FfiEvent.HomeFeedPageLoaded -> {
        val incoming = event.page
        state.copy(
            homeFeedCards = mergeCards(state.homeFeedCards, incoming.page, incoming.cards),
            homeFeedPage = incoming.page,
            homeFeedHasMore = incoming.hasMore,
            homeFeedLoading = false,
        )
    }

    is FfiEvent.MediaLoaded -> {
        if (state.activeDetailId == null || state.activeDetailId == event.detail.card.id) {
            state.copy(selectedDetail = event.detail, detailLoading = false)
        } else {
            state
        }
    }

    is FfiEvent.SearchLoaded -> {
        val res = event.results
        state.copy(
            searchResults = res,
            searchCards = mergeCards(state.searchCards, res.page, res.cards),
            searchLoading = false,
        )
    }

    is FfiEvent.CollectionUpdated -> state.copy(collection = event.items)

    is FfiEvent.AiringLoaded -> state.copy(airing = event.entries, airingLoading = false)

    is FfiEvent.DownloadsUpdated -> state.copy(downloads = event.items)

    is FfiEvent.WatchHistoryLoaded -> state.copy(watchHistory = event.entries)

    is FfiEvent.SharedCollectionLoaded -> state.copy(
        sharedCollection = event.snapshot,
        sharedCollectionLoading = false,
        sharedCollectionError = null,
    )

    is FfiEvent.SettingsUpdated -> state.copy(settings = event.settings)

    is FfiEvent.CacheCleared -> state.copy(
        blobStats = event.stats,
        imageVariantPaths = emptyMap(),
    )

    is FfiEvent.NetHealthChanged -> state.copy(netHealth = event.health)

    is FfiEvent.VideoSourcesLoaded -> {
        if (state.activeDetailId == null || state.activeDetailId == event.mediaId) {
            state.copy(
                sourcesLoading = false,
                translations = event.translations,
                episodes = event.episodes,
            )
        } else {
            state
        }
    }

    is FfiEvent.ThemesLoaded -> {
        if (state.activeDetailId == null || state.activeDetailId == event.mediaId) {
            state.copy(themes = event.themes)
        } else {
            state
        }
    }

    is FfiEvent.SkipTimesLoaded -> {
        val cur = state.activePlayback
        if (cur != null && cur.mediaId == event.mediaId && cur.episode == event.episode) {
            state.copy(
                activePlayback = cur.copy(
                    openingStartSec = cur.openingStartSec ?: event.skips.opening?.startSec,
                    openingEndSec = cur.openingEndSec ?: event.skips.opening?.endSec,
                    endingStartSec = cur.endingStartSec ?: event.skips.ending?.startSec,
                    endingEndSec = cur.endingEndSec ?: event.skips.ending?.endSec,
                ),
            )
        } else {
            state
        }
    }

    is FfiEvent.EpisodeFlagsLoaded -> {
        if (state.activeDetailId == null || state.activeDetailId == event.mediaId) {
            state.copy(episodeFlags = event.flags.associateBy { it.episode })
        } else {
            state
        }
    }

    is FfiEvent.RecommendationsLoaded -> state.copy(recommendations = event.cards)

    is FfiEvent.LibraryInsightsLoaded -> state.copy(libraryInsights = event.insights)

    is FfiEvent.PendingSyncCountChanged -> state.copy(pendingSyncCount = event.count)

    is FfiEvent.WifiSyncStatusChanged -> state.copy(wifiSync = event.snapshot)

    is FfiEvent.WatchPartyUpdated -> state.copy(watchParty = event.snapshot)

    is FfiEvent.WatchPartyPlaybackSync -> state.copy(pendingPartyDirective = event.directive)

    is FfiEvent.WifiSyncCompleted -> {
        val s = event.summary
        val msg = if (s.downloadsTransferred > 0u) {
            "Wi-Fi (${s.peerName}): ↓${s.collectionImported} ↑${s.collectionPushed} · серий: ${s.downloadsTransferred}"
        } else {
            "Wi-Fi (${s.peerName}): ↓${s.collectionImported} ↑${s.collectionPushed}"
        }
        state.copy(
            wifiSync = state.wifiSync?.copy(lastSummary = s),
            infoMessage = msg,
        )
    }

    is FfiEvent.CommentsLoaded -> {
        val page = event.page
        if (state.activeDetailId != null && state.activeDetailId != event.mediaId) {
            state
        } else if (page.desc != state.commentsDesc) {
            state
        } else {
            val base = if (page.page <= 1u) emptyList() else state.comments
            val seen = base.mapTo(HashSet(base.size)) { it.id }
            val merged = base + page.comments.filter { seen.add(it.id) }
            state.copy(
                comments = merged,
                commentsPage = page.page,
                commentsHasMore = page.hasMore,
                commentsLoading = false,
                commentsError = null,
            )
        }
    }

    is FfiEvent.CommentsFailed -> {
        if (state.activeDetailId != null && state.activeDetailId != event.mediaId) {
            state
        } else {
            state.copy(commentsLoading = false, commentsError = event.message)
        }
    }

    is FfiEvent.AuthStatusChanged -> state.copy(authStatus = event.status)

    is FfiEvent.AccountSynced -> state.copy(
        lastSync = event.summary,
        infoMessage = "Синхронизация: ↓${event.summary.imported} ↑${event.summary.pushed}",
    )

    is FfiEvent.DatasetSynced -> state.copy(
        datasetStats = state.datasetStats.copy(
            titlesCount = event.titlesCount,
            pairsCount = event.pairsCount,
        ),
        syncingDataset = false,
    )

    is FfiEvent.ProxyDiagnostics -> state.copy(
        proxyDiagnostics = event.probes,
        testingProxy = false,
    )

    is FfiEvent.ImageReady -> {
        val key = event.mediaId to event.variant
        if (state.imageVariantPaths[key] == event.path) {
            state
        } else {
            // Only keep recent UI paths. Rust owns the on-disk cache.
            val paths = LinkedHashMap(state.imageVariantPaths)
            paths[key] = event.path
            if (paths.size > 256) paths.remove(paths.keys.first())
            state.copy(imageVariantPaths = paths)
        }
    }

    is FfiEvent.Error -> state.copy(
        errorMessage = event.message,
        homeRefreshing = false,
        homeFeedLoading = false,
        searchLoading = false,
        detailLoading = false,
        sourcesLoading = false,
        airingLoading = false,
        testingProxy = false,
        syncingDataset = false,
    )

    else -> state
}

fun computeViewportRange(
    surfaceId: UShort,
    firstVisible: Int,
    visibleCount: Int,
    totalCount: Int,
    preloadMargin: Int = 6,
): FfiViewportRange {
    val safeTotal = totalCount.coerceAtLeast(0)
    val vStart = firstVisible.coerceIn(0, safeTotal)
    val vEnd = (vStart + visibleCount.coerceAtLeast(0)).coerceIn(vStart, safeTotal)
    val pStart = (vStart - preloadMargin).coerceAtLeast(0)
    val pEnd = (vEnd + preloadMargin).coerceIn(pStart, safeTotal)
    return FfiViewportRange(
        surfaceId = surfaceId,
        visibleStart = vStart.toUInt(),
        visibleEnd = vEnd.toUInt(),
        preloadStart = pStart.toUInt(),
        preloadEnd = pEnd.toUInt(),
    )
}

class AniwatchViewModel(application: Application) : AndroidViewModel(application) {
    private val repo = AniwatchRepository(application.applicationContext)
    private val prefs = application.applicationContext.getSharedPreferences(
        "aniwatch_prefs",
        Context.MODE_PRIVATE,
    )

    private val _uiState = MutableStateFlow(
        AniwatchUiState(
            spotlightSeed = freshSpotlightSeed(),
            autoSkipEnding = prefs.getBoolean("auto_skip_ending", false),
            autoNextOnEnding = prefs.getBoolean("auto_next_on_ending", false),
            sourcePriority = prefs.getInt("source_priority", 0),
            autoFallbackSource = prefs.getBoolean("auto_fallback_source", true),
            airingNotifications = prefs.getBoolean("airing_notifications", true),
            hideFillersDefault = prefs.getBoolean("hide_fillers_default", false),
        ),
    )
    val uiState: StateFlow<AniwatchUiState> = _uiState.asStateFlow()

    private var searchDebounceJob: Job? = null
    private var networkRecoveryJob: Job? = null
    private var activeDetailMalId: UInt? = null
    private var activeDetailTitle: String = ""
    private var pendingHistoryAutoplay: Triple<UInt, UShort, String>? = null
    private var activeHlsProxy: FfiHlsProxySession? = null
    private var lastPrefetchedNextEp: Pair<UInt, UShort>? = null
    private var lastNetworkSignature: NetworkSignature? = null
    private val connectivityManager =
        application.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private val wifiManager =
        application.applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
    private var multicastLock: WifiManager.MulticastLock? = null
    private val spotlightLoadedIds = java.util.concurrent.ConcurrentHashMap.newKeySet<UInt>()
    @Volatile
    private var stage1WarmupStarted = false
    @Volatile
    private var airingRequested = false
    private val warmingImageKeys =
        java.util.concurrent.ConcurrentHashMap.newKeySet<Pair<UInt, FfiImageVariant>>()
    private val pendingImagePaths =
        java.util.concurrent.ConcurrentHashMap<Pair<UInt, FfiImageVariant>, String>()
    private var imageFlushJob: Job? = null

    init {
        lastNetworkSignature = currentNetworkSignature()
        registerNetworkObserver()
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                val settings = repo.getSettings()
                val collection = repo.listCollection()
                val auth = repo.authStatus()
                val proxy = repo.getProxyConfig()
                val downloads = repo.listDownloads()
                val health = repo.netHealth()
                val pendingSync = runCatching { repo.getPendingSyncCount() }.getOrDefault(0u)
                val wifiSnap = runCatching { repo.getWifiSyncSnapshot() }.getOrNull()
                _uiState.update {
                    it.copy(
                        settings = settings,
                        collection = collection,
                        authStatus = auth,
                        proxyConfig = proxy,
                        downloads = downloads,
                        netHealth = health,
                        pendingSyncCount = pendingSync,
                        wifiSync = wifiSnap,
                    )
                }
                if (wifiSnap != null) {
                    updateMulticastLock(wifiSnap.running)
                }
                runCatching { repo.startWifiSync() }
                if (pendingSync > 0u) {
                    runCatching { repo.flushPendingSync() }
                }
            }
        }

        // Fallback so secondary tabs and metadata still warm up if Home is slow/offline.
        viewModelScope.launch {
            delay(2000L)
            triggerStage1Warmup()
        }

        viewModelScope.launch {
            // Register the stream before issuing commands. A warm cache
            // can otherwise publish the first snapshot before we subscribe.
            repo.events {
                viewModelScope.launch {
                    loadHome()
                    loadWatchHistory()
                }
            }.collect { ev ->
                if (ev is FfiEvent.ImageReady) {
                    enqueueImagePathUpdate(ev.mediaId, ev.variant, ev.path)
                    return@collect
                }
                _uiState.update { reduceUiState(it, ev) }
                when (ev) {
                    is FfiEvent.WifiSyncStatusChanged -> {
                        updateMulticastLock(ev.snapshot.running)
                    }
                    is FfiEvent.WifiSyncCompleted -> {
                        refreshAfterWifiSync()
                    }
                    is FfiEvent.HomeUpdated -> {
                        val state = _uiState.value
                        prefetchSpotlightBatch(state.spotlightIds)
                        if (state.homeFeedCards.isEmpty() && !state.homeFeedLoading) {
                            loadHomeFeedPage(1u)
                        }
                        triggerStage1Warmup()
                    }
                    is FfiEvent.SpotlightLoaded -> {
                        warmDetailHeaderImages(ev.detail, FfiLoadPriority.PRELOAD)
                    }
                    is FfiEvent.MediaLoaded -> {
                        warmDetailHeaderImages(ev.detail, FfiLoadPriority.VISIBLE)
                    }
                    is FfiEvent.VideoSourcesLoaded -> {
                        val pending = pendingHistoryAutoplay
                        if (pending != null && pending.first == ev.mediaId) {
                            pendingHistoryAutoplay = null
                            val state = _uiState.value
                            val pref = state.selectedTranslationPref
                            val tr = pref?.let { p ->
                                ev.translations.firstOrNull {
                                    it.kind == p.source && it.id == p.translationId
                                }
                            } ?: ev.translations.firstOrNull()
                            val ep = ev.episodes.firstOrNull { it.number == pending.second }
                                ?: ev.episodes.firstOrNull()
                            if (tr != null && ep != null) {
                                val q = when (state.settings.preferredQuality) {
                                    480.toUShort() -> FfiVideoQuality.Q480
                                    720.toUShort() -> FfiVideoQuality.Q720
                                    else -> FfiVideoQuality.Q1080
                                }
                                playEpisode(ev.mediaId, pending.third, tr, ep, q, ev.episodes)
                            }
                        } else if (ev.mediaId == _uiState.value.activeDetailId) {
                            prefetchPrimaryEpisode(ev.mediaId, ev.translations, ev.episodes)
                        }
                    }
                    else -> {}
                }
            }
        }
    }

    private fun currentNetworkSignature(): NetworkSignature? {
        val cm = connectivityManager ?: return null
        val active = cm.activeNetwork ?: return NetworkSignature(0L, hasVpn = false, hasInternet = false, validated = false)
        val caps = cm.getNetworkCapabilities(active) ?: return NetworkSignature(
            active.networkHandle,
            hasVpn = false,
            hasInternet = false,
            validated = false,
        )
        return NetworkSignature(
            networkHandle = active.networkHandle,
            hasVpn = caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN),
            hasInternet = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET),
            validated = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED),
        )
    }

    private fun registerNetworkObserver() {
        val cm = connectivityManager ?: return
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                handleNetworkUpdate()
            }

            override fun onCapabilitiesChanged(network: Network, networkCapabilities: NetworkCapabilities) {
                handleNetworkUpdate()
            }

            override fun onLost(network: Network) {
                val cur = currentNetworkSignature()
                lastNetworkSignature = cur ?: NetworkSignature(0L, hasVpn = false, hasInternet = false, validated = false)
            }
        }
        runCatching {
            cm.registerDefaultNetworkCallback(callback)
            networkCallback = callback
        }
    }

    private fun handleNetworkUpdate() {
        val prev = lastNetworkSignature
        val next = currentNetworkSignature() ?: return
        lastNetworkSignature = next
        if (_uiState.value.wifiSync?.running == true) {
            scanWifiPeers()
        }
        if (shouldTriggerNetworkRecovery(prev, next)) {
            scheduleNetworkRecovery(debounceMs = 350L)
        }
    }

    fun onAppForegrounded() {
        val prev = lastNetworkSignature
        val current = currentNetworkSignature()
        if (current != null) {
            lastNetworkSignature = current
        }
        if (_uiState.value.wifiSync?.running == true) {
            scanWifiPeers()
        }
        if (shouldTriggerNetworkRecovery(prev, current) || hasRecoverableFailure(_uiState.value)) {
            scheduleNetworkRecovery(debounceMs = 0L)
        }
    }

    private fun scheduleNetworkRecovery(debounceMs: Long) {
        networkRecoveryJob?.cancel()
        networkRecoveryJob = viewModelScope.launch(Dispatchers.IO) {
            if (debounceMs > 0L) delay(debounceMs)
            runCatching { repo.resetNetwork() }
            val health = runCatching { repo.netHealth() }.getOrNull()
            _uiState.update {
                it.copy(
                    networkGeneration = it.networkGeneration + 1,
                    netHealth = health ?: it.netHealth,
                    errorMessage = null,
                )
            }
            val st = _uiState.value
            spotlightLoadedIds.retainAll(st.spotlightDetails.keys)

            if (st.home == null || st.homeLoadFailed || st.home.shelves.isEmpty() || st.home.fromCache) {
                requestHome(refresh = true, resetNet = false)
            } else {
                st.spotlightIds.forEach { ensureSpotlightLoaded(it) }
                if (st.homeFeedCards.isEmpty() && !st.homeFeedLoading) {
                    loadHomeFeedPage(1u)
                }
            }

            if (st.searchCards.isEmpty() && !st.searchLoading) {
                dispatchSearch(page = 1u)
            }
            if (st.airing.isEmpty() && !st.airingLoading) {
                loadAiringSchedule()
            }

            val detailId = st.activeDetailId
            if (detailId != null) {
                if (st.selectedDetail == null && !st.detailLoading) {
                    openMedia(detailId, activeDetailMalId, activeDetailTitle)
                } else {
                    if (st.translations.isEmpty() && !st.sourcesLoading) {
                        retryActiveSources(resetNet = false)
                    }
                    if ((st.commentsError != null || st.comments.isEmpty()) && !st.commentsLoading) {
                        retryComments()
                    }
                }
            }
        }
    }

    override fun onCleared() {
        runCatching { activeHlsProxy?.shutdown() }
        activeHlsProxy = null
        networkCallback?.let { cb ->
            runCatching { connectivityManager?.unregisterNetworkCallback(cb) }
        }
        networkCallback = null
        updateMulticastLock(false)
        super.onCleared()
    }

    fun loadHome() = requestHome(refresh = false, resetNet = false)

    fun refreshHome() = requestHome(refresh = true, resetNet = true)

    private fun requestHome(refresh: Boolean, resetNet: Boolean = refresh) {
        if (_uiState.value.homeRefreshing) return
        _uiState.update {
            val nextSeed = if (refresh) {
                (splitMix64(it.spotlightSeed.toULong() xor System.nanoTime().toULong()) or 1UL).toLong()
            } else {
                it.spotlightSeed
            }
            it.copy(homeRefreshing = refresh, homeLoadFailed = false, spotlightSeed = nextSeed)
        }
        viewModelScope.launch(Dispatchers.IO) {
            val cur = _uiState.value
            if (refresh && resetNet && (cur.home == null || cur.homeLoadFailed || !cur.netHealth.online || cur.netHealth.anilistBlocked)) {
                runCatching { repo.resetNetwork() }
                val health = runCatching { repo.netHealth() }.getOrNull()
                _uiState.update {
                    it.copy(
                        networkGeneration = it.networkGeneration + 1,
                        netHealth = health ?: it.netHealth,
                    )
                }
            }
            runCatching { if (refresh) repo.refreshHome() else repo.loadHome() }
                .onFailure { err ->
                    _uiState.update {
                        it.copy(
                            homeRefreshing = false,
                            homeLoadFailed = true,
                            errorMessage = if (it.home == null) null else err.message,
                        )
                    }
                }
        }
    }

    private fun syntheticBannerId(url: String): UInt {
        var hash = 0x811C_9DC5u
        for (b in url.toByteArray(Charsets.UTF_8)) {
            hash = hash xor (b.toUInt() and 0xFFu)
            hash *= 0x0100_0193u
        }
        return hash or 0x8000_0000u
    }

    private fun warmDetailHeaderImages(detail: FfiMediaDetail, priority: FfiLoadPriority) {
        val bannerUrl = detail.bannerUrl
        if (!bannerUrl.isNullOrBlank()) {
            warmImageVariant(
                mediaId = syntheticBannerId(bannerUrl),
                variant = FfiImageVariant.BANNER,
                url = bannerUrl,
                priority = priority,
            )
        }
        val coverUrl = detail.card.coverUrl ?: detail.card.thumbUrl
        if (!coverUrl.isNullOrBlank()) {
            warmImageVariant(
                mediaId = detail.card.id,
                variant = detail.card.posterVariant,
                url = coverUrl,
                priority = priority,
            )
        }
    }

    private fun enqueueImagePathUpdate(mediaId: UInt, variant: FfiImageVariant, path: String) {
        val key = mediaId to variant
        if (_uiState.value.imageVariantPaths[key] == path) {
            return
        }
        pendingImagePaths[key] = path
        if (imageFlushJob?.isActive != true) {
            imageFlushJob = viewModelScope.launch {
                delay(60L)
                flushPendingImagePaths()
            }
        }
    }

    private fun flushPendingImagePaths() {
        if (pendingImagePaths.isEmpty()) return
        val batch = ArrayList<Pair<Pair<UInt, FfiImageVariant>, String>>(pendingImagePaths.size)
        val iter = pendingImagePaths.entries.iterator()
        while (iter.hasNext()) {
            val entry = iter.next()
            batch.add(entry.key to entry.value)
            iter.remove()
        }
        if (batch.isEmpty()) return
        _uiState.update { state ->
            var changed = false
            val paths = LinkedHashMap(state.imageVariantPaths)
            for ((key, path) in batch) {
                if (paths[key] == path) continue
                paths.remove(key)
                paths[key] = path
                changed = true
            }
            while (paths.size > 256) {
                paths.remove(paths.keys.first())
            }
            if (changed) state.copy(imageVariantPaths = paths) else state
        }
    }

    private fun warmImageVariant(
        mediaId: UInt,
        variant: FfiImageVariant,
        url: String,
        priority: FfiLoadPriority,
    ) {
        val key = mediaId to variant
        if (_uiState.value.imageVariantPaths.containsKey(key) || !warmingImageKeys.add(key)) {
            return
        }
        viewModelScope.launch(Dispatchers.IO) {
            try {
                val path = runCatching {
                    repo.resolveImagePath(mediaId, variant, url, priority)
                }.getOrNull()
                if (path != null) {
                    enqueueImagePathUpdate(mediaId, variant, path)
                }
            } finally {
                warmingImageKeys.remove(key)
            }
        }
    }

    private fun triggerStage1Warmup() {
        if (stage1WarmupStarted) return
        stage1WarmupStarted = true
        ensureCatalogLoaded()
        ensureAiringLoaded()
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                val stats = repo.blobStats()
                val dsStats = repo.datasetStats()
                val tags = runCatching { repo.getCollectionTags() }.getOrDefault(emptyList())
                    .associate { it.mediaId to it.tags }
                val insights = runCatching { repo.getLibraryInsights() }.getOrNull()
                _uiState.update {
                    it.copy(
                        blobStats = stats,
                        datasetStats = dsStats,
                        collectionTags = tags,
                        libraryInsights = insights,
                    )
                }
                runCatching { repo.loadPersonalRecommendations() }
            }
        }
    }

    fun ensureCatalogLoaded() {
        val state = _uiState.value
        val hasCards = state.searchResults?.cards?.isNotEmpty() == true
        if (!hasCards && state.searchQuery.isEmpty() && !state.searchLoading) {
            dispatchSearch(page = 1u)
        }
    }

    fun ensureAiringLoaded() {
        val state = _uiState.value
        if (!airingRequested && state.airing.isEmpty() && !state.airingLoading) {
            loadAiringSchedule()
        }
    }

    private fun prefetchSpotlightBatch(mediaIds: List<UInt>) {
        if (mediaIds.isEmpty()) return
        val existing = _uiState.value.spotlightDetails
        val missing = mediaIds.filter { id ->
            !existing.containsKey(id) && spotlightLoadedIds.add(id)
        }
        if (missing.isEmpty()) return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.prefetchSpotlight(missing) }
                .onFailure { spotlightLoadedIds.removeAll(missing.toSet()) }
        }
    }

    fun ensureSpotlightLoaded(mediaId: UInt) {
        if (_uiState.value.spotlightDetails.containsKey(mediaId) || !spotlightLoadedIds.add(mediaId)) {
            return
        }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.loadSpotlight(mediaId) }
                .onFailure { spotlightLoadedIds.remove(mediaId) }
        }
    }

    fun loadHomeFeedPage(page: UShort) {
        if (_uiState.value.homeFeedLoading) return
        _uiState.update { it.copy(homeFeedLoading = true) }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.loadHomeFeedPage(page) }
                .onFailure { err ->
                    _uiState.update { it.copy(homeFeedLoading = false, errorMessage = err.message) }
                }
        }
    }

    fun loadAiringSchedule() {
        airingRequested = true
        _uiState.update { it.copy(airingLoading = true) }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.loadAiringSchedule() }
                .onSuccess { entries ->
                    _uiState.update { it.copy(airing = entries, airingLoading = false) }
                }
                .onFailure { err ->
                    _uiState.update { it.copy(airingLoading = false, errorMessage = err.message) }
                }
        }
    }

    fun loadWatchHistory() {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.loadWatchHistory() }
                .onSuccess { entries -> _uiState.update { it.copy(watchHistory = entries) } }
        }
    }

    fun setSearchQuery(query: String, immediate: Boolean = false) {
        _uiState.update { it.copy(searchQuery = query) }
        searchDebounceJob?.cancel()
        if (immediate) {
            dispatchSearch(page = 1u)
        } else {
            searchDebounceJob = viewModelScope.launch {
                delay(260L)
                searchDebounceJob = null
                dispatchSearch(page = 1u)
            }
        }
    }

    fun updateCatalogFilters(
        sort: FfiCatalogSort = _uiState.value.searchSort,
        format: FfiMediaFormat? = _uiState.value.searchFormat,
        season: FfiMediaSeason? = _uiState.value.searchSeason,
        year: UShort? = _uiState.value.searchYear,
        genres: List<String> = _uiState.value.searchGenres,
        studio: String? = _uiState.value.searchStudio,
        hideCompleted: Boolean = _uiState.value.hideCompleted,
    ) {
        val onlyHideChanged = sort == _uiState.value.searchSort &&
            format == _uiState.value.searchFormat &&
            season == _uiState.value.searchSeason &&
            year == _uiState.value.searchYear &&
            genres == _uiState.value.searchGenres &&
            studio == _uiState.value.searchStudio
        _uiState.update {
            it.copy(
                searchSort = sort,
                searchFormat = format,
                searchSeason = season,
                searchYear = year,
                searchGenres = genres,
                searchStudio = studio,
                hideCompleted = hideCompleted,
            )
        }
        if (!onlyHideChanged) {
            dispatchSearch(page = 1u)
        }
    }

    fun resetCatalogFilters() {
        _uiState.update {
            it.copy(
                searchFormat = null,
                searchSeason = null,
                searchYear = null,
                searchGenres = emptyList(),
                searchStudio = null,
                hideCompleted = false,
            )
        }
        dispatchSearch(page = 1u)
    }

    fun applyQuickCatalogSort(sort: FfiCatalogSort) {
        _uiState.update {
            it.copy(
                searchQuery = "",
                searchSort = sort,
                searchFormat = null,
                searchSeason = null,
                searchYear = null,
                searchGenres = emptyList(),
                searchStudio = null,
            )
        }
        dispatchSearch(page = 1u)
    }

    fun applyQuickCatalogGenre(genre: String) {
        _uiState.update {
            it.copy(
                searchQuery = "",
                searchFormat = null,
                searchSeason = null,
                searchYear = null,
                searchGenres = listOf(genre),
                searchStudio = null,
            )
        }
        dispatchSearch(page = 1u)
    }

    fun applyQuickCatalogStudio(studio: String) {
        val trimmed = studio.trim()
        if (trimmed.isEmpty()) return
        _uiState.update {
            it.copy(
                searchQuery = "",
                searchFormat = null,
                searchSeason = null,
                searchYear = null,
                searchGenres = emptyList(),
                searchStudio = trimmed,
            )
        }
        dispatchSearch(page = 1u)
    }

    fun loadNextCatalogPage() {
        val state = _uiState.value
        if (state.searchLoading || searchDebounceJob?.isActive == true || state.searchResults?.hasMore != true) return
        val next = (state.searchResults.page.toInt() + 1).coerceAtLeast(2).toUShort()
        dispatchSearch(page = next)
    }

    private fun dispatchSearch(page: UShort) {
        if (page == 1.toUShort()) searchDebounceJob?.cancel()
        val s = _uiState.value
        _uiState.update { it.copy(searchLoading = true) }
        val filter = FfiSearchFilter(
            query = s.searchQuery.trim(),
            format = s.searchFormat,
            season = s.searchSeason,
            year = s.searchYear,
            genres = s.searchGenres,
            studio = s.searchStudio,
            sort = s.searchSort,
            page = page,
        )
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.search(filter) }
                .onFailure { err ->
                    _uiState.update { it.copy(searchLoading = false, errorMessage = err.message) }
                }
        }
    }

    fun openMedia(mediaId: UInt, malId: UInt?, title: String) {
        activeDetailMalId = malId
        activeDetailTitle = title
        val cachedSpotlight = _uiState.value.spotlightDetails[mediaId]
        _uiState.update {
            it.copy(
                activeDetailId = mediaId,
                selectedDetail = cachedSpotlight,
                detailLoading = cachedSpotlight == null,
                sourcesLoading = true,
                translations = emptyList(),
                selectedTranslationPref = null,
                episodes = emptyList(),
                themes = null,
                episodeFlags = emptyMap(),
                comments = emptyList(),
                commentsPage = 0u,
                commentsHasMore = false,
                commentsLoading = true,
                commentsError = null,
            )
        }
        viewModelScope.launch(Dispatchers.IO) {
            val pref = runCatching { repo.getMediaTranslationPref(mediaId) }.getOrNull()
            _uiState.update { it.copy(selectedTranslationPref = pref) }

            // Start video sources immediately in parallel with detail when we already have MAL ID or title.
            val canStartSourcesEarly = malId != null || title.isNotBlank()
            val earlySourcesJob = if (canStartSourcesEarly) {
                launch {
                    runCatching { repo.loadVideoSources(mediaId, malId, title) }
                        .onFailure { _uiState.update { it.copy(sourcesLoading = false) } }
                }
            } else {
                null
            }

            val detail = runCatching { repo.loadDetail(mediaId) }
                .onFailure { err ->
                    _uiState.update { it.copy(detailLoading = false, errorMessage = err.message) }
                }
                .getOrNull()

            val effectiveMal = detail?.card?.malId ?: malId
            val effectiveTitle = detail?.card?.title ?: title

            val sourcesJob = earlySourcesJob ?: launch {
                runCatching { repo.loadVideoSources(mediaId, effectiveMal, effectiveTitle) }
                    .onFailure { _uiState.update { it.copy(sourcesLoading = false) } }
            }
            launch {
                runCatching { repo.loadEpisodeFlags(mediaId, effectiveMal) }
            }
            // Wait for video sources before loading comments so comments never compete with video loading.
            sourcesJob.join()
            launch {
                val desc = _uiState.value.commentsDesc
                runCatching { repo.loadComments(mediaId, effectiveMal, 1u, desc) }
                    .onFailure { err ->
                        _uiState.update {
                            it.copy(commentsLoading = false, commentsError = err.message)
                        }
                    }
            }
        }
    }

    fun retryActiveDetail() {
        val mediaId = _uiState.value.activeDetailId ?: return
        val malId = activeDetailMalId
        val title = activeDetailTitle
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.resetNetwork() }
            val health = runCatching { repo.netHealth() }.getOrNull()
            _uiState.update {
                it.copy(
                    networkGeneration = it.networkGeneration + 1,
                    netHealth = health ?: it.netHealth,
                    errorMessage = null,
                )
            }
            openMedia(mediaId, malId, title)
        }
    }

    fun retryActiveSources(resetNet: Boolean = true) {
        val st = _uiState.value
        val mediaId = st.activeDetailId ?: return
        val detail = st.selectedDetail
        val effectiveMal = detail?.card?.malId ?: activeDetailMalId
        val effectiveTitle = detail?.card?.title ?: activeDetailTitle
        _uiState.update { it.copy(sourcesLoading = true) }
        viewModelScope.launch(Dispatchers.IO) {
            if (resetNet) {
                runCatching { repo.resetNetwork() }
                val health = runCatching { repo.netHealth() }.getOrNull()
                _uiState.update {
                    it.copy(
                        networkGeneration = it.networkGeneration + 1,
                        netHealth = health ?: it.netHealth,
                    )
                }
            }
            runCatching { repo.loadVideoSources(mediaId, effectiveMal, effectiveTitle) }
                .onFailure { _uiState.update { it.copy(sourcesLoading = false) } }
        }
    }

    fun toggleCommentsOrder() {
        val detail = _uiState.value.selectedDetail ?: return
        val nextDesc = !_uiState.value.commentsDesc
        _uiState.update {
            it.copy(
                commentsDesc = nextDesc,
                comments = emptyList(),
                commentsPage = 0u,
                commentsHasMore = false,
                commentsLoading = true,
                commentsError = null,
            )
        }
        loadCommentsPage(detail.card.id, detail.card.malId, 1u, nextDesc)
    }

    fun loadMoreComments() {
        val state = _uiState.value
        val detail = state.selectedDetail ?: return
        if (state.commentsLoading || !state.commentsHasMore) return
        val nextPage = (state.commentsPage.toInt() + 1).coerceAtLeast(1).toUShort()
        _uiState.update { it.copy(commentsLoading = true, commentsError = null) }
        loadCommentsPage(detail.card.id, detail.card.malId, nextPage, state.commentsDesc)
    }

    fun retryComments() {
        val state = _uiState.value
        val detail = state.selectedDetail ?: return
        val page = if (state.commentsPage == 0u.toUShort()) 1u.toUShort() else (state.commentsPage.toInt() + 1).toUShort()
        _uiState.update { it.copy(commentsLoading = true, commentsError = null) }
        loadCommentsPage(detail.card.id, detail.card.malId, page, state.commentsDesc)
    }

    private fun loadCommentsPage(mediaId: UInt, malId: UInt?, page: UShort, desc: Boolean) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.loadComments(mediaId, malId, page, desc) }
                .onFailure { err ->
                    _uiState.update { it.copy(commentsLoading = false, commentsError = err.message) }
                }
        }
    }

    fun reportViewport(
        surfaceId: UShort,
        firstVisible: Int,
        visibleCount: Int,
        cards: List<FfiMediaCard>,
    ) {
        if (cards.isEmpty()) return
        val range = computeViewportRange(surfaceId, firstVisible, visibleCount, cards.size)
        val vStart = range.visibleStart.toInt()
        val vEnd = range.visibleEnd.toInt()
        val pStart = range.preloadStart.toInt()
        val pEnd = range.preloadEnd.toInt()

        val visibleTargets = cards.subList(vStart, vEnd).map {
            it.posterTarget()
        }
        val preloadTargets = buildList {
            for (i in pStart until vStart) {
                add(cards[i].posterTarget())
            }
            for (i in vEnd until pEnd) {
                add(cards[i].posterTarget())
            }
        }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.updateViewport(range, visibleTargets, preloadTargets) }
        }
    }

    suspend fun resolveLocalImage(
        mediaId: UInt,
        variant: FfiImageVariant,
        url: String,
    ): String? {
        // resolveImagePath checks BlobStore on a Rust worker before fetching.
        return runCatching {
            repo.resolveImagePath(mediaId, variant, url, FfiLoadPriority.VISIBLE)
        }.getOrNull()
    }

    fun setWatchStatus(mediaId: UInt, status: FfiWatchStatus, progress: UShort) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.setWatchStatus(mediaId, status, progress) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun deleteCollection(mediaId: UInt) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.deleteCollection(mediaId) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun setMediaScore(mediaId: UInt, score: UByte?) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.setMediaScore(mediaId, score) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun markEpisodeWatched(mediaId: UInt, episode: UShort, watched: Boolean, durationSec: UInt) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.markEpisodeWatched(mediaId, episode, watched, durationSec) }
                .onSuccess {
                    _uiState.update { st ->
                        if (st.activeDetailId == mediaId) {
                            st.copy(
                                episodes = st.episodes.map { ep ->
                                    if (ep.number == episode) {
                                        val dur = maxOf(durationSec, 61u)
                                        ep.copy(
                                            watched = watched,
                                            positionSec = if (watched) dur else 0u,
                                            durationSec = if (watched) dur else ep.durationSec,
                                        )
                                    } else {
                                        ep
                                    }
                                },
                            )
                        } else {
                            st
                        }
                    }
                }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun deleteWatchHistoryItem(mediaId: UInt, episode: UShort) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.deleteWatchHistoryItem(mediaId, episode) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun clearWatchHistory() {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.clearWatchHistory() }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun resumeHistoryEpisode(entry: FfiWatchHistoryEntry, title: String) {
        pendingHistoryAutoplay = Triple(entry.mediaId, entry.episode, title)
        openMedia(entry.mediaId, null, title)
    }

    fun setAutoSkipEnding(enabled: Boolean) {
        prefs.edit().putBoolean("auto_skip_ending", enabled).apply()
        _uiState.update { it.copy(autoSkipEnding = enabled) }
        mirrorPortablePlayerPrefsToCore()
    }

    fun setAutoNextOnEnding(enabled: Boolean) {
        prefs.edit().putBoolean("auto_next_on_ending", enabled).apply()
        _uiState.update { it.copy(autoNextOnEnding = enabled) }
        mirrorPortablePlayerPrefsToCore()
    }

    fun setSourcePriority(priority: Int) {
        val norm = priority.coerceIn(0, 1)
        prefs.edit().putInt("source_priority", norm).apply()
        _uiState.update { it.copy(sourcePriority = norm) }
        mirrorPortablePlayerPrefsToCore()
    }

    fun setAutoFallbackSource(enabled: Boolean) {
        prefs.edit().putBoolean("auto_fallback_source", enabled).apply()
        _uiState.update { it.copy(autoFallbackSource = enabled) }
        mirrorPortablePlayerPrefsToCore()
    }

    fun setAiringNotifications(enabled: Boolean) {
        prefs.edit().putBoolean("airing_notifications", enabled).apply()
        _uiState.update { it.copy(airingNotifications = enabled) }
        mirrorPortablePlayerPrefsToCore()
    }

    fun setHideFillersDefault(enabled: Boolean) {
        prefs.edit().putBoolean("hide_fillers_default", enabled).apply()
        _uiState.update { it.copy(hideFillersDefault = enabled) }
        mirrorPortablePlayerPrefsToCore()
    }

    private fun updateMulticastLock(acquire: Boolean) {
        runCatching {
            if (acquire) {
                val lock = multicastLock ?: wifiManager?.createMulticastLock("aniwatch-wifi-sync")?.apply {
                    setReferenceCounted(false)
                }.also { multicastLock = it }
                if (lock != null && !lock.isHeld) {
                    lock.acquire()
                }
            } else {
                val lock = multicastLock
                if (lock != null && lock.isHeld) {
                    lock.release()
                }
            }
        }
    }

    private fun mirrorPortablePlayerPrefsToCore() {
        val st = _uiState.value
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                val existing = repo.getPortablePlayerPrefs()
                repo.savePortablePlayerPrefs(
                    existing.copy(
                        autoSkipEnding = st.autoSkipEnding,
                        autoNextOnEnding = st.autoNextOnEnding,
                        sourcePriority = st.sourcePriority.coerceIn(0, 1).toUByte(),
                        autoFallbackSource = st.autoFallbackSource,
                        airingNotifications = st.airingNotifications,
                        hideFillersDefault = st.hideFillersDefault,
                    ),
                )
            }
        }
    }

    private fun refreshAfterWifiSync() {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                val tags = repo.getCollectionTags().associate { it.mediaId to it.tags }
                val p = repo.getPortablePlayerPrefs()
                prefs.edit()
                    .putBoolean("auto_skip_ending", p.autoSkipEnding)
                    .putBoolean("auto_next_on_ending", p.autoNextOnEnding)
                    .putInt("source_priority", p.sourcePriority.toInt().coerceIn(0, 1))
                    .putBoolean("auto_fallback_source", p.autoFallbackSource)
                    .putBoolean("airing_notifications", p.airingNotifications)
                    .putBoolean("hide_fillers_default", p.hideFillersDefault)
                    .apply()
                _uiState.update {
                    it.copy(
                        collectionTags = tags,
                        autoSkipEnding = p.autoSkipEnding,
                        autoNextOnEnding = p.autoNextOnEnding,
                        sourcePriority = p.sourcePriority.toInt().coerceIn(0, 1),
                        autoFallbackSource = p.autoFallbackSource,
                        airingNotifications = p.airingNotifications,
                        hideFillersDefault = p.hideFillersDefault,
                    )
                }
            }
        }
    }

    fun updateWifiSyncConfig(config: FfiWifiSyncConfig) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.updateWifiSyncConfig(config) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun startWifiPairing() {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.startWifiPairing() }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun stopWifiPairing() {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.stopWifiPairing() }
        }
    }

    fun scanWifiPeers() {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.scanWifiPeers() }
        }
    }

    fun pairWifiPeer(addr: String, pin: String) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.pairWifiPeer(addr.trim(), pin.trim()) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun unpairWifiPeer(deviceId: String) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.unpairWifiPeer(deviceId) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun syncWifiPeer(deviceId: String, includeDownloads: Boolean) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.syncWifiPeer(deviceId, includeDownloads) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun syncAllWifiPeers(includeDownloads: Boolean) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.syncAllWifiPeers(includeDownloads) }
        }
    }

    fun batchSetWatchStatus(mediaIds: List<UInt>, status: FfiWatchStatus) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.batchSetWatchStatus(mediaIds, status) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun batchDeleteCollection(mediaIds: List<UInt>) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.batchDeleteCollection(mediaIds) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun setMediaTags(mediaId: UInt, tags: List<String>) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                repo.setMediaTags(mediaId, tags)
                repo.getCollectionTags().associate { it.mediaId to it.tags }
            }.onSuccess { map ->
                _uiState.update { it.copy(collectionTags = map) }
            }.onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun refreshInsights() {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.getLibraryInsights() }
                .onSuccess { ins -> _uiState.update { it.copy(libraryInsights = ins) } }
        }
    }

    fun flushPendingSync() {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.flushPendingSync() }
                .onSuccess { rem -> _uiState.update { it.copy(pendingSyncCount = rem) } }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun selectTranslation(mediaId: UInt, source: FfiVideoSourceKind, translationId: String) {
        _uiState.update {
            it.copy(selectedTranslationPref = FfiTranslationPref(source, translationId))
        }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.selectTranslation(mediaId, source, translationId) }
        }
    }

    private fun prefetchPrimaryEpisode(
        mediaId: UInt,
        translations: List<FfiTranslationOption>,
        episodes: List<FfiEpisodeRow>,
    ) {
        if (translations.isEmpty() || episodes.isEmpty()) return
        val state = _uiState.value
        val pref = state.selectedTranslationPref
        val tr = pref?.let { p ->
            translations.firstOrNull { it.kind == p.source && it.id == p.translationId }
        } ?: translations.firstOrNull() ?: return
        val targetEp = episodes.firstOrNull { it.positionSec > 0u && !it.watched }
            ?: episodes.firstOrNull { !it.watched }
            ?: episodes.firstOrNull()
            ?: return
        val quality = when (state.settings.preferredQuality) {
            480.toUShort() -> FfiVideoQuality.Q480
            720.toUShort() -> FfiVideoQuality.Q720
            else -> FfiVideoQuality.Q1080
        }
        val resumeSec = if (targetEp.watched) 0u else targetEp.positionSec
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                repo.prefetchStream(mediaId, tr.kind, tr.id, targetEp.number, quality, resumeSec)
            }
        }
    }

    fun prefetchNextEpisode() {
        val pb = _uiState.value.activePlayback ?: return
        val tr = pb.translation ?: return
        if (pb.episodes.isEmpty()) return
        val curIdx = pb.episodes.indexOfFirst { it.number == pb.episode }
        val nextEp = if (curIdx >= 0 && curIdx + 1 < pb.episodes.size) pb.episodes[curIdx + 1] else return
        val key = pb.mediaId to nextEp.number
        if (lastPrefetchedNextEp == key) return
        lastPrefetchedNextEp = key
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                repo.prefetchStream(pb.mediaId, tr.kind, tr.id, nextEp.number, pb.quality, 0u)
            }
        }
    }

    fun playEpisode(
        mediaId: UInt,
        title: String,
        translation: FfiTranslationOption,
        episode: FfiEpisodeRow,
        quality: FfiVideoQuality,
        episodes: List<FfiEpisodeRow> = _uiState.value.episodes,
    ) {
        lastPrefetchedNextEp = null
        viewModelScope.launch(Dispatchers.IO) {
            val completed = runCatching { repo.getCompletedDownload(mediaId, episode.number) }.getOrNull()
            if (completed != null) {
                runCatching { activeHlsProxy?.shutdown() }
                activeHlsProxy = null
                val stream = FfiResolvedStream(
                    url = completed.filePath,
                    quality = completed.quality,
                    source = completed.source,
                    referer = null,
                )
                val activeDetail = _uiState.value.selectedDetail?.takeIf { it.card.id == mediaId }
                _uiState.update {
                    it.copy(
                        activePlayback = ActivePlayback(
                            mediaId = mediaId,
                            episode = episode.number,
                            title = "$title — Серия ${episode.number}",
                            stream = stream,
                            proxyUrl = null,
                            isOffline = true,
                            localFilePath = completed.filePath,
                            translation = translation,
                            quality = quality,
                            episodes = episodes,
                            openingStartSec = completed.openingStartSec ?: episode.openingStartSec,
                            openingEndSec = completed.openingEndSec ?: episode.openingEndSec,
                            initialPositionSec = if (episode.watched) 0u else episode.positionSec,
                            related = activeDetail?.related.orEmpty(),
                        ),
                        playbackMinimized = false,
                    )
                }
                val malId = activeDetail?.card?.malId
                runCatching { repo.loadSkipTimes(mediaId, malId, episode.number) }
                return@launch
            }

            runCatching {
                val stream = repo.resolveStream(
                    mediaId = mediaId,
                    source = translation.kind,
                    translationId = translation.id,
                    episode = episode.number,
                    quality = quality,
                )
                val initialPosSec = if (episode.watched) 0u else episode.positionSec
                val proxy = runCatching {
                    repo.startHlsProxySession(stream.url, stream.referer, initialPosSec)
                }.getOrNull()
                runCatching { activeHlsProxy?.shutdown() }
                activeHlsProxy = proxy
                val activeDetail = _uiState.value.selectedDetail?.takeIf { it.card.id == mediaId }
                _uiState.update {
                    it.copy(
                        activePlayback = ActivePlayback(
                            mediaId = mediaId,
                            episode = episode.number,
                            title = "$title — Серия ${episode.number}",
                            stream = stream,
                            proxyUrl = proxy?.localUrl(),
                            isOffline = false,
                            translation = translation,
                            quality = quality,
                            episodes = episodes,
                            openingStartSec = episode.openingStartSec,
                            openingEndSec = episode.openingEndSec,
                            initialPositionSec = initialPosSec,
                            related = activeDetail?.related.orEmpty(),
                        ),
                        playbackMinimized = false,
                    )
                }
            }.onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
            val malId = _uiState.value.selectedDetail?.takeIf { it.card.id == mediaId }?.card?.malId
            runCatching { repo.loadSkipTimes(mediaId, malId, episode.number) }
        }
    }

    fun playOfflineDownload(dl: FfiDownloadedEpisode) {
        runCatching { activeHlsProxy?.shutdown() }
        activeHlsProxy = null
        lastPrefetchedNextEp = null
        val baseTitle = if (_uiState.value.settings.preferRussianTitles && !dl.russianTitle.isNullOrBlank()) {
            dl.russianTitle ?: dl.mediaTitle
        } else {
            dl.mediaTitle
        }
        _uiState.update {
            it.copy(
                activePlayback = ActivePlayback(
                    mediaId = dl.mediaId,
                    episode = dl.episode,
                    title = "$baseTitle — Серия ${dl.episode}",
                    stream = FfiResolvedStream(
                        url = dl.filePath,
                        quality = dl.quality,
                        source = dl.source,
                        referer = null,
                    ),
                    isOffline = true,
                    localFilePath = dl.filePath,
                    quality = dl.quality,
                    openingStartSec = dl.openingStartSec,
                    openingEndSec = dl.openingEndSec,
                ),
                playbackMinimized = false,
            )
        }
    }

    fun switchPlaybackEpisode(episode: FfiEpisodeRow) {
        val cur = _uiState.value.activePlayback ?: return
        val tr = cur.translation ?: return
        val baseTitle = cur.title.substringBefore(" — Серия ")
        playEpisode(
            mediaId = cur.mediaId,
            title = baseTitle,
            translation = tr,
            episode = episode,
            quality = cur.quality,
            episodes = cur.episodes,
        )
    }

    fun playThemeUrl(mediaId: UInt, title: String, url: String) {
        runCatching { activeHlsProxy?.shutdown() }
        activeHlsProxy = null
        lastPrefetchedNextEp = null
        _uiState.update {
            it.copy(
                activePlayback = ActivePlayback(
                    mediaId = mediaId,
                    episode = 1u,
                    title = title,
                    stream = FfiResolvedStream(
                        url = url,
                        quality = FfiVideoQuality.Q1080,
                        source = FfiVideoSourceKind.ANILIBERTY,
                        referer = null,
                    ),
                ),
                playbackMinimized = false,
            )
        }
    }

    fun minimizePlayback() {
        _uiState.update { it.copy(playbackMinimized = true) }
        loadWatchHistory()
    }

    fun expandPlayback() {
        _uiState.update { it.copy(playbackMinimized = false) }
    }

    fun updatePlaybackHud(isPlaying: Boolean, positionSec: Long, durationSec: Long) {
        _uiState.update {
            it.copy(playbackHud = PlaybackProgressHud(isPlaying, positionSec, durationSec))
        }
    }

    fun saveWatchPosition(mediaId: UInt, episode: UShort, positionSec: UInt, durationSec: UInt) {
        val watched = durationSec > 60u &&
            positionSec.toULong() * 100uL >= durationSec.toULong() * 85uL
        _uiState.update { state ->
            val updatedEpisodes = if (state.activeDetailId == mediaId) {
                state.episodes.map { row ->
                    if (row.number == episode) {
                        row.copy(
                            positionSec = positionSec,
                            durationSec = durationSec,
                            watched = row.watched || watched,
                        )
                    } else {
                        row
                    }
                }
            } else {
                state.episodes
            }
            val updatedPlayback = state.activePlayback?.let { pb ->
                if (pb.mediaId == mediaId) {
                    pb.copy(
                        episodes = pb.episodes.map { row ->
                            if (row.number == episode) {
                                row.copy(
                                    positionSec = positionSec,
                                    durationSec = durationSec,
                                    watched = row.watched || watched,
                                )
                            } else {
                                row
                            }
                        },
                    )
                } else {
                    pb
                }
            }
            state.copy(episodes = updatedEpisodes, activePlayback = updatedPlayback)
        }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.saveWatchPosition(mediaId, episode, positionSec, durationSec) }
        }
    }

    fun closePlayback() {
        runCatching { activeHlsProxy?.shutdown() }
        activeHlsProxy = null
        lastPrefetchedNextEp = null
        _uiState.update {
            it.copy(
                activePlayback = null,
                playbackMinimized = false,
                playbackHud = PlaybackProgressHud(),
            )
        }
        loadWatchHistory()
    }

    fun downloadEpisode(
        detail: FfiMediaDetail,
        translation: FfiTranslationOption,
        episode: FfiEpisodeRow,
        quality: FfiVideoQuality,
    ) {
        val req = buildDownloadRequest(detail, translation, episode, quality)
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.enqueueDownload(req) }
                .onSuccess {
                    _uiState.update {
                        it.copy(
                            downloads = runCatching { repo.listDownloads() }.getOrDefault(it.downloads),
                            infoMessage = "Серия ${episode.number} добавлена в загрузки",
                        )
                    }
                }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun downloadSeason(
        detail: FfiMediaDetail,
        translation: FfiTranslationOption,
        episodes: List<FfiEpisodeRow>,
        quality: FfiVideoQuality,
    ) {
        val reqs = episodes.map { buildDownloadRequest(detail, translation, it, quality) }
        if (reqs.isEmpty()) return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.enqueueSeasonDownloads(reqs) }
                .onSuccess {
                    _uiState.update {
                        it.copy(
                            downloads = runCatching { repo.listDownloads() }.getOrDefault(it.downloads),
                            infoMessage = "В загрузки добавлено серий: ${reqs.size}",
                        )
                    }
                }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    private fun buildDownloadRequest(
        detail: FfiMediaDetail,
        translation: FfiTranslationOption,
        ep: FfiEpisodeRow,
        quality: FfiVideoQuality,
    ) = FfiDownloadEpisodeRequest(
        mediaId = detail.card.id,
        malId = detail.card.malId,
        episode = ep.number,
        source = translation.kind,
        translationId = translation.id,
        translationTitle = translation.title,
        quality = quality,
        mediaTitle = detail.card.title,
        russianTitle = detail.russianTitle,
        episodeTitle = ep.title,
        thumbUrl = detail.card.thumbUrl,
        durationSec = ep.durationSec,
        openingStartSec = ep.openingStartSec,
        openingEndSec = ep.openingEndSec,
    )

    fun cancelDownload(mediaId: UInt, episode: UShort) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.cancelDownload(mediaId, episode) }
        }
    }

    fun deleteDownload(mediaId: UInt, episode: UShort) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.deleteDownload(mediaId, episode) }
        }
    }

    fun retryDownload(mediaId: UInt, episode: UShort) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.retryDownload(mediaId, episode) }
        }
    }

    fun updateSettings(settings: FfiAppSettings) {
        val old = _uiState.value.settings
        val reloadCatalog = settings.censorshipEnabled != old.censorshipEnabled ||
            settings.catalogSource != old.catalogSource
        _uiState.update { it.copy(settings = settings) }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                repo.updateSettings(settings)
                if (reloadCatalog) {
                    repo.refreshHome()
                    repo.loadAiringSchedule()
                    dispatchSearch(page = 1u)
                }
            }.onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun clearCache() {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.clearCache() }
                .onSuccess { stats ->
                    pendingImagePaths.clear()
                    _uiState.update {
                        it.copy(
                            blobStats = stats,
                            imageVariantPaths = emptyMap(),
                            infoMessage = "Кэш очищен",
                        )
                    }
                }
        }
    }

    fun syncDataset() {
        _uiState.update { it.copy(syncingDataset = true) }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                repo.syncDataset()
                repo.datasetStats()
            }.onSuccess { stats ->
                _uiState.update {
                    it.copy(
                        datasetStats = stats,
                        syncingDataset = false,
                        infoMessage = "База русских названий обновлена",
                    )
                }
            }.onFailure { err ->
                _uiState.update { it.copy(syncingDataset = false, errorMessage = err.message) }
            }
        }
    }

    fun updateProxy(mode: FfiProxyMode, url: String) {
        val cleanUrl = url.trim()
        _uiState.update { it.copy(proxyConfig = FfiProxyConfig(mode, cleanUrl)) }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                repo.updateProxy(mode, cleanUrl)
                _uiState.update {
                    it.copy(
                        netHealth = repo.netHealth(),
                        infoMessage = "Настройки прокси применены",
                    )
                }
            }.onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun testProxy() {
        _uiState.update { it.copy(testingProxy = true, proxyDiagnostics = null) }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.testProxy() }
                .onFailure { err ->
                    _uiState.update { it.copy(testingProxy = false, errorMessage = err.message) }
                }
        }
    }

    fun resetAnilistCircuitBreaker() {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.resetAnilistCircuitBreaker() }
            _uiState.update { it.copy(netHealth = repo.netHealth()) }
        }
    }

    fun connectAniList(token: String) {
        val trimmed = token.trim()
        if (trimmed.isEmpty()) return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                repo.connectAccount(FfiConnectAccountRequest.AniListToken(trimmed))
            }.onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun connectShikimori(input: String) {
        val trimmed = input.trim()
        if (trimmed.isEmpty()) return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                val req = if (trimmed.startsWith("token:")) {
                    FfiConnectAccountRequest.ShikimoriToken(
                        token = trimmed.removePrefix("token:").trim(),
                        refreshToken = null,
                        expiresAtMs = null,
                    )
                } else {
                    FfiConnectAccountRequest.ShikimoriNickname(trimmed)
                }
                repo.connectAccount(req)
            }.onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun syncAccount(provider: FfiOAuthProvider) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.syncAccount(provider) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun disconnectAccount(provider: FfiOAuthProvider) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.disconnectAccount(provider) }
        }
    }

    fun clearError() {
        _uiState.update { it.copy(errorMessage = null) }
    }

    fun clearInfo() {
        _uiState.update { it.copy(infoMessage = null) }
    }

    fun buildAnimeMagicLink(mediaId: UInt, malId: UInt?, onReady: (String) -> Unit) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.buildAnimeMagicLink(mediaId, malId) }
                .onSuccess { link -> viewModelScope.launch(Dispatchers.Main) { onReady(link) } }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun buildCollectionMagicLink(
        title: String,
        statusFilter: FfiWatchStatus?,
        onReady: (String) -> Unit,
    ) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.buildCollectionMagicLink(title, statusFilter) }
                .onSuccess { link -> viewModelScope.launch(Dispatchers.Main) { onReady(link) } }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun openMagicLink(rawUrl: String) {
        val url = rawUrl.trim()
        if (url.isEmpty()) return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.parseMagicLink(url) }
                .onSuccess { parsed ->
                    when (parsed) {
                        is FfiMagicLink.Anime -> {
                            openMedia(parsed.mediaId, parsed.malId, "")
                            _uiState.update { it.copy(pendingOpenMediaId = parsed.mediaId) }
                        }
                        is FfiMagicLink.Collection -> {
                            _uiState.update {
                                it.copy(
                                    sharedCollection = null,
                                    sharedCollectionLoading = true,
                                    sharedCollectionError = null,
                                    pendingOpenSharedCollection = true,
                                )
                            }
                            runCatching { repo.resolveSharedCollection(url) }
                                .onSuccess { snap ->
                                    _uiState.update {
                                        it.copy(
                                            sharedCollection = snap,
                                            sharedCollectionLoading = false,
                                            sharedCollectionError = null,
                                        )
                                    }
                                }
                                .onFailure { err ->
                                    _uiState.update {
                                        it.copy(
                                            sharedCollectionLoading = false,
                                            sharedCollectionError = err.message ?: "Ошибка загрузки",
                                        )
                                    }
                                }
                        }
                        is FfiMagicLink.WatchParty -> {
                            val nick = _uiState.value.authStatus.anilist?.username
                                ?: _uiState.value.authStatus.shikimori?.username
                                ?: "Гость"
                            joinWatchParty(parsed.invite, nick)
                            val mid = parsed.invite.mediaId
                            if (mid != null) {
                                openMedia(mid, parsed.invite.malId, "")
                                _uiState.update { it.copy(pendingOpenMediaId = mid) }
                            }
                        }
                    }
                }
                .onFailure { err ->
                    _uiState.update {
                        it.copy(errorMessage = "Некорректная ссылка: ${err.message.orEmpty()}")
                    }
                }
        }
    }

    fun importSharedCollection(overwriteExisting: Boolean = false) {
        val entries = _uiState.value.sharedCollection?.items?.map { it.entry } ?: return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.importSharedCollection(entries, overwriteExisting) }
                .onSuccess { added ->
                    val msg = if (added > 0u) {
                        "Добавлено тайтлов в коллекцию: $added"
                    } else {
                        "Все тайтлы уже есть в вашей коллекции"
                    }
                    _uiState.update { it.copy(infoMessage = msg) }
                }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun consumePendingDeepLinkNavigation() {
        _uiState.update {
            it.copy(pendingOpenMediaId = null, pendingOpenSharedCollection = false)
        }
    }

    fun createWatchParty(
        nickname: String,
        controlMode: FfiPartyControlMode = FfiPartyControlMode.EVERYONE,
        media: FfiPartyMediaTarget? = null,
        posMs: ULong = 0uL,
        playing: Boolean = false,
        speedX100: UShort = 100u,
    ) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                repo.createWatchParty(nickname, controlMode, media, posMs, playing, speedX100)
            }.onSuccess { snap ->
                _uiState.update { it.copy(watchParty = snap, infoMessage = "Лобби создано") }
            }.onFailure { err ->
                _uiState.update { it.copy(errorMessage = err.message ?: "Ошибка создания лобби") }
            }
        }
    }

    fun joinWatchParty(invite: FfiWatchPartyInvite, nickname: String) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.joinWatchParty(invite, nickname) }
                .onSuccess { snap ->
                    _uiState.update { it.copy(watchParty = snap, infoMessage = "Подключено к лобби") }
                }
                .onFailure { err ->
                    _uiState.update { it.copy(errorMessage = err.message ?: "Ошибка входа в лобби") }
                }
        }
    }

    fun leaveWatchParty() {
        viewModelScope.launch(Dispatchers.IO) {
            repo.leaveWatchParty()
            _uiState.update { it.copy(watchParty = null, pendingPartyDirective = null) }
        }
    }

    fun setWatchPartyControlMode(mode: FfiPartyControlMode) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.setWatchPartyControlMode(mode) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun sendWatchPartyChat(text: String) {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.sendWatchPartyChat(trimmed) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun onLocalPartyAction(action: FfiPartyPlaybackAction) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { repo.watchPartyAction(action) }
                .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
        }
    }

    fun onLocalPartyBuffering(buffering: Boolean) {
        viewModelScope.launch(Dispatchers.IO) {
            repo.watchPartyBuffering(buffering)
        }
    }

    fun consumePartyDirective() {
        _uiState.update { it.copy(pendingPartyDirective = null) }
    }
}

fun List<FfiDownloadedEpisode>.activeCount(): Int =
    count { it.status == FfiDownloadStatus.QUEUED || it.status == FfiDownloadStatus.DOWNLOADING }
