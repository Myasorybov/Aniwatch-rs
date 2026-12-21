package dev.aniwatch.core

import android.content.Context
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import uniffi.aniwatch_ffi.AniwatchClient
import uniffi.aniwatch_ffi.FfiAccountProfile
import uniffi.aniwatch_ffi.FfiAccountSyncSummary
import uniffi.aniwatch_ffi.FfiAiringEntry
import uniffi.aniwatch_ffi.FfiAiringNotification
import uniffi.aniwatch_ffi.FfiAnimeThemesList
import uniffi.aniwatch_ffi.FfiAppSettings
import uniffi.aniwatch_ffi.FfiAuthStatus
import uniffi.aniwatch_ffi.FfiBlobStats
import uniffi.aniwatch_ffi.FfiCollectionItem
import uniffi.aniwatch_ffi.FfiCommentsPage
import uniffi.aniwatch_ffi.FfiConnectAccountRequest
import uniffi.aniwatch_ffi.FfiDatasetStats
import uniffi.aniwatch_ffi.FfiDownloadEpisodeRequest
import uniffi.aniwatch_ffi.FfiDownloadedEpisode
import uniffi.aniwatch_ffi.FfiEpisodeFlags
import uniffi.aniwatch_ffi.FfiEpisodeSkipTimes
import uniffi.aniwatch_ffi.FfiEvent
import uniffi.aniwatch_ffi.FfiHlsProxySession
import uniffi.aniwatch_ffi.FfiHomeFeedPage
import uniffi.aniwatch_ffi.FfiHomeSnapshot
import uniffi.aniwatch_ffi.FfiImageTarget
import uniffi.aniwatch_ffi.FfiImageVariant
import uniffi.aniwatch_ffi.FfiLibraryInsights
import uniffi.aniwatch_ffi.FfiLoadPriority
import uniffi.aniwatch_ffi.FfiMagicLink
import uniffi.aniwatch_ffi.FfiMediaCard
import uniffi.aniwatch_ffi.FfiMediaDetail
import uniffi.aniwatch_ffi.FfiMediaTags
import uniffi.aniwatch_ffi.FfiNetHealth
import uniffi.aniwatch_ffi.FfiOAuthProvider
import uniffi.aniwatch_ffi.FfiProxyConfig
import uniffi.aniwatch_ffi.FfiProxyMode
import uniffi.aniwatch_ffi.FfiResolvedStream
import uniffi.aniwatch_ffi.FfiSearchFilter
import uniffi.aniwatch_ffi.FfiSearchResults
import uniffi.aniwatch_ffi.FfiSharedCollectionEntry
import uniffi.aniwatch_ffi.FfiSharedCollectionSnapshot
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
import uniffi.aniwatch_ffi.FfiWatchPartyInvite
import uniffi.aniwatch_ffi.FfiWatchPartySnapshot
import uniffi.aniwatch_ffi.FfiWifiPairingSession
import uniffi.aniwatch_ffi.FfiWifiSyncConfig
import uniffi.aniwatch_ffi.FfiWifiSyncSnapshot
import uniffi.aniwatch_ffi.FfiWifiSyncSummary

/**
 * Thin bridge to Rust `AniwatchClient` via UniFFI. Zero domain logic, SQLite, or HTTP in Kotlin.
 */
class AniwatchRepository(context: Context) {
    // First access runs on the IO dispatcher. Opening SQLite and loading
    // the native library must not delay composition of the first frame.
    private val client by lazy {
        val dataDir = File(context.filesDir, "aniwatch").apply { mkdirs() }
        AniwatchClient(
            dbPath = File(dataDir, "aniwatch.db").absolutePath,
            blobDir = File(dataDir, "blobs").apply { mkdirs() }.absolutePath,
        )
    }

    fun events(onSubscribed: () -> Unit): Flow<FfiEvent> = flow {
        val stream = client.subscribe()
        onSubscribed()
        while (true) {
            val ev = stream.nextEvent() ?: break
            emit(ev)
        }
    }.flowOn(Dispatchers.IO)

    fun getSettings(): FfiAppSettings = client.getSettings()
    fun listCollection(): List<FfiCollectionItem> = client.listCollection()
    fun authStatus(): FfiAuthStatus = client.authStatus()
    fun blobStats(): FfiBlobStats = client.blobStats()
    fun datasetStats(): FfiDatasetStats = client.datasetStats()
    fun netHealth(): FfiNetHealth = client.netHealth()
    fun getProxyConfig(): FfiProxyConfig = client.getProxyConfig()
    fun listDownloads(): List<FfiDownloadedEpisode> = client.listDownloads()

    fun getCompletedDownload(mediaId: UInt, episode: UShort): FfiDownloadedEpisode? =
        client.getCompletedDownload(mediaId, episode)

    fun getMediaTranslationPref(mediaId: UInt): FfiTranslationPref? =
        client.getMediaTranslationPref(mediaId)

    fun updateViewport(
        range: FfiViewportRange,
        visible: List<FfiImageTarget>,
        preload: List<FfiImageTarget>,
    ) = client.updateViewport(range, visible, preload)

    fun updateSettings(settings: FfiAppSettings) = client.updateSettings(settings)
    fun updateProxy(mode: FfiProxyMode, url: String) = client.updateProxy(mode, url)
    fun resetAnilistCircuitBreaker() = client.resetAnilistCircuitBreaker()
    fun resetNetwork() = client.resetNetwork()
    fun clearCache(): FfiBlobStats = client.clearCache()

    fun setWatchStatus(mediaId: UInt, status: FfiWatchStatus, progress: UShort) =
        client.setWatchStatus(mediaId, status, progress)

    fun deleteCollection(mediaId: UInt): Boolean = client.deleteCollection(mediaId)

    fun setMediaScore(mediaId: UInt, score: UByte?) = client.setMediaScore(mediaId, score)

    fun markEpisodeWatched(mediaId: UInt, episode: UShort, watched: Boolean, durationSec: UInt) =
        client.markEpisodeWatched(mediaId, episode, watched, durationSec)

    fun deleteWatchHistoryItem(mediaId: UInt, episode: UShort) =
        client.deleteWatchHistoryItem(mediaId, episode)

    fun clearWatchHistory() = client.clearWatchHistory()

    fun batchSetWatchStatus(mediaIds: List<UInt>, status: FfiWatchStatus): UInt =
        client.batchSetWatchStatus(mediaIds, status)

    fun batchDeleteCollection(mediaIds: List<UInt>): UInt =
        client.batchDeleteCollection(mediaIds)

    fun getCollectionTags(): List<FfiMediaTags> = client.getCollectionTags()

    fun setMediaTags(mediaId: UInt, tags: List<String>) = client.setMediaTags(mediaId, tags)

    fun getLibraryInsights(): FfiLibraryInsights = client.getLibraryInsights()

    fun getPendingSyncCount(): UInt = client.getPendingSyncCount()

    suspend fun flushPendingSync(): UInt = client.flushPendingSync()

    suspend fun loadEpisodeFlags(mediaId: UInt, malId: UInt?): List<FfiEpisodeFlags> =
        client.loadEpisodeFlags(mediaId, malId)

    suspend fun loadPersonalRecommendations(): List<FfiMediaCard> =
        client.loadPersonalRecommendations()

    suspend fun checkAiringNotifications(): List<FfiAiringNotification> =
        client.checkAiringNotifications()

    fun selectTranslation(mediaId: UInt, source: FfiVideoSourceKind, translationId: String) =
        client.selectTranslation(mediaId, source, translationId)

    fun saveWatchPosition(mediaId: UInt, episode: UShort, positionSec: UInt, durationSec: UInt) =
        client.saveWatchPosition(mediaId, episode, positionSec, durationSec)

    fun enqueueDownload(req: FfiDownloadEpisodeRequest) = client.enqueueDownload(req)
    fun enqueueSeasonDownloads(requests: List<FfiDownloadEpisodeRequest>) =
        client.enqueueSeasonDownloads(requests)
    fun cancelDownload(mediaId: UInt, episode: UShort) = client.cancelDownload(mediaId, episode)
    fun deleteDownload(mediaId: UInt, episode: UShort) = client.deleteDownload(mediaId, episode)
    fun retryDownload(mediaId: UInt, episode: UShort) = client.retryDownload(mediaId, episode)

    fun disconnectAccount(provider: FfiOAuthProvider) = client.disconnectAccount(provider)

    suspend fun loadHome(): FfiHomeSnapshot = client.loadHome()
    suspend fun refreshHome(): FfiHomeSnapshot = client.refreshHome()
    suspend fun loadHomeFeedPage(page: UShort): FfiHomeFeedPage = client.loadHomeFeedPage(page)
    suspend fun loadSpotlight(mediaId: UInt): FfiMediaDetail = client.loadSpotlight(mediaId)
    suspend fun prefetchSpotlight(mediaIds: List<UInt>) = client.prefetchSpotlight(mediaIds)
    suspend fun loadAiringSchedule(): List<FfiAiringEntry> = client.loadAiringSchedule()
    suspend fun search(filter: FfiSearchFilter): FfiSearchResults = client.search(filter)
    suspend fun loadDetail(mediaId: UInt): FfiMediaDetail = client.loadDetail(mediaId)
    suspend fun loadWatchHistory(): List<FfiWatchHistoryEntry> = client.loadWatchHistory()

    suspend fun loadComments(
        mediaId: UInt,
        malId: UInt?,
        page: UShort,
        desc: Boolean,
    ): FfiCommentsPage = client.loadComments(mediaId, malId, page, desc)

    suspend fun resolveImagePath(
        mediaId: UInt,
        variant: FfiImageVariant,
        url: String,
        priority: FfiLoadPriority,
    ): String = client.resolveImagePath(mediaId, variant, url, priority)

    suspend fun loadVideoSources(mediaId: UInt, malId: UInt?, title: String) =
        client.loadVideoSources(mediaId, malId, title)

    suspend fun resolveStream(
        mediaId: UInt,
        source: FfiVideoSourceKind,
        translationId: String,
        episode: UShort,
        quality: FfiVideoQuality,
    ): FfiResolvedStream = client.resolveStream(mediaId, source, translationId, episode, quality)

    suspend fun prefetchStream(
        mediaId: UInt,
        source: FfiVideoSourceKind,
        translationId: String,
        episode: UShort,
        quality: FfiVideoQuality,
        resumeSec: UInt,
    ) = client.prefetchStream(mediaId, source, translationId, episode, quality, resumeSec)

    fun startHlsProxySession(
        url: String,
        referer: String?,
        resumeSec: UInt,
    ): FfiHlsProxySession? = client.startHlsProxySession(url, referer, resumeSec)

    suspend fun loadThemes(mediaId: UInt, malId: UInt): FfiAnimeThemesList =
        client.loadThemes(mediaId, malId)

    suspend fun loadSkipTimes(mediaId: UInt, malId: UInt?, episode: UShort): FfiEpisodeSkipTimes =
        client.loadSkipTimes(mediaId, malId, episode)

    suspend fun syncDataset() = client.syncDataset()
    suspend fun testProxy() = client.testProxy()

    suspend fun connectAccount(req: FfiConnectAccountRequest): FfiAccountProfile =
        client.connectAccount(req)

    suspend fun syncAccount(provider: FfiOAuthProvider): FfiAccountSyncSummary =
        client.syncAccount(provider)

    fun buildAnimeMagicLink(mediaId: UInt, malId: UInt?): String =
        client.buildAnimeMagicLink(mediaId, malId)

    fun buildCollectionMagicLink(title: String, statusFilter: FfiWatchStatus?): String =
        client.buildCollectionMagicLink(title, statusFilter)

    fun parseMagicLink(url: String): FfiMagicLink = client.parseMagicLink(url)

    suspend fun resolveSharedCollection(url: String): FfiSharedCollectionSnapshot =
        client.resolveSharedCollection(url)

    fun importSharedCollection(
        entries: List<FfiSharedCollectionEntry>,
        overwriteExisting: Boolean,
    ): UInt = client.importSharedCollection(entries, overwriteExisting)

    fun getWifiSyncSnapshot(): FfiWifiSyncSnapshot = client.getWifiSyncSnapshot()
    fun startWifiSync() = client.startWifiSync()
    fun updateWifiSyncConfig(config: FfiWifiSyncConfig) = client.updateWifiSyncConfig(config)
    fun startWifiPairing(): FfiWifiPairingSession = client.startWifiPairing()
    fun stopWifiPairing() = client.stopWifiPairing()
    fun scanWifiPeers() = client.scanWifiPeers()
    fun unpairWifiPeer(deviceId: String): Boolean = client.unpairWifiPeer(deviceId)
    suspend fun pairWifiPeer(addr: String, pin: String): FfiWifiSyncSummary =
        client.pairWifiPeer(addr, pin)
    suspend fun syncWifiPeer(deviceId: String, includeDownloads: Boolean): FfiWifiSyncSummary =
        client.syncWifiPeer(deviceId, includeDownloads)
    suspend fun syncAllWifiPeers(includeDownloads: Boolean): UInt =
        client.syncAllWifiPeers(includeDownloads)
    fun getPortablePlayerPrefs(): FfiPortablePlayerPrefs = client.getPortablePlayerPrefs()
    fun savePortablePlayerPrefs(prefs: FfiPortablePlayerPrefs) =
        client.savePortablePlayerPrefs(prefs)

    fun getWatchPartySnapshot(): FfiWatchPartySnapshot = client.getWatchPartySnapshot()

    suspend fun createWatchParty(
        nickname: String,
        controlMode: FfiPartyControlMode,
        media: FfiPartyMediaTarget?,
        posMs: ULong,
        playing: Boolean,
        speedX100: UShort,
    ): FfiWatchPartySnapshot =
        client.createWatchParty(nickname, controlMode, media, posMs, playing, speedX100)

    suspend fun joinWatchParty(
        invite: FfiWatchPartyInvite,
        nickname: String,
    ): FfiWatchPartySnapshot = client.joinWatchParty(invite, nickname)

    fun leaveWatchParty() = client.leaveWatchParty()

    fun setWatchPartyControlMode(mode: FfiPartyControlMode) =
        client.setWatchPartyControlMode(mode)

    fun sendWatchPartyChat(text: String) = client.sendWatchPartyChat(text)

    fun watchPartyAction(action: FfiPartyPlaybackAction) = client.watchPartyAction(action)

    fun watchPartyBuffering(buffering: Boolean) = client.watchPartyBuffering(buffering)
}
