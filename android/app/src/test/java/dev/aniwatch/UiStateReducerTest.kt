package dev.aniwatch

import android.content.pm.ActivityInfo
import dev.aniwatch.core.AniwatchUiState
import dev.aniwatch.core.NetworkSignature
import dev.aniwatch.core.computeViewportRange
import dev.aniwatch.core.hasRecoverableFailure
import dev.aniwatch.core.reduceUiState
import dev.aniwatch.core.posterTarget
import dev.aniwatch.core.posterVariant
import dev.aniwatch.core.shouldTriggerNetworkRecovery
import dev.aniwatch.ui.components.syntheticMediaId
import dev.aniwatch.ui.player.AndroidUpscaleModes
import dev.aniwatch.ui.player.ED_AUTO_NEXT_DELAY_MS
import dev.aniwatch.ui.player.computeOpeningSegmentRange
import dev.aniwatch.ui.player.computeSeekTargetMs
import dev.aniwatch.ui.player.computeUpscaleOutputSize
import dev.aniwatch.ui.player.consumeVolumeDragSteps
import dev.aniwatch.ui.player.nextAndroidUpscaleMode
import dev.aniwatch.ui.player.normalizeAndroidUpscaleMode
import dev.aniwatch.ui.player.resolvePlayerRequestedOrientation
import dev.aniwatch.ui.player.shouldShowPlayerControls
import dev.aniwatch.ui.player.stepEdAutoNext
import dev.aniwatch.ui.player.upscaleModeLabel
import dev.aniwatch.ui.screens.resolveInitialEpisodeScrollIndex
import dev.aniwatch.ui.screens.resolveWatchButtonState
import dev.aniwatch.ui.screens.stripHtmlTags
import dev.aniwatch.ui.util.formatClock
import dev.aniwatch.ui.util.formatCountdown
import dev.aniwatch.ui.util.metaLine
import dev.aniwatch.ui.util.pickTitle
import dev.aniwatch.ui.util.posterColumns
import dev.aniwatch.ui.util.progressLabel
import dev.aniwatch.ui.util.scoreText
import dev.aniwatch.ui.util.weekdayIndex
import java.time.ZoneOffset
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.aniwatch_ffi.FfiBlobStats
import uniffi.aniwatch_ffi.FfiCatalogSource
import uniffi.aniwatch_ffi.FfiComment
import uniffi.aniwatch_ffi.FfiCommentsPage
import uniffi.aniwatch_ffi.FfiDownloadStatus
import uniffi.aniwatch_ffi.FfiDownloadedEpisode
import uniffi.aniwatch_ffi.FfiEpisodeRow
import uniffi.aniwatch_ffi.FfiEvent
import uniffi.aniwatch_ffi.FfiHomeFeedPage
import uniffi.aniwatch_ffi.FfiImageVariant
import uniffi.aniwatch_ffi.FfiMediaCard
import uniffi.aniwatch_ffi.FfiMediaFormat
import uniffi.aniwatch_ffi.FfiNetHealth
import uniffi.aniwatch_ffi.FfiPlayerUpscaleMode
import uniffi.aniwatch_ffi.FfiServiceProbe
import uniffi.aniwatch_ffi.FfiShelfKind
import uniffi.aniwatch_ffi.FfiShelfSnapshot
import uniffi.aniwatch_ffi.FfiTranslationOption
import uniffi.aniwatch_ffi.FfiVideoQuality
import uniffi.aniwatch_ffi.FfiVideoSourceKind
import uniffi.aniwatch_ffi.FfiWifiSyncConfig
import uniffi.aniwatch_ffi.FfiWifiSyncSnapshot
import uniffi.aniwatch_ffi.FfiWifiSyncSummary

class UiStateReducerTest {
    @Test
    fun computeViewportRangeClampsWithinBounds() {
        val range = computeViewportRange(
            surfaceId = 1u,
            firstVisible = 2,
            visibleCount = 6,
            totalCount = 10,
            preloadMargin = 4,
        )
        assertEquals(2u, range.visibleStart)
        assertEquals(8u, range.visibleEnd)
        assertEquals(0u, range.preloadStart)
        assertEquals(10u, range.preloadEnd)
    }

    @Test
    fun reduceUiStateUpdatesNetHealthAndImagePath() {
        val initial = AniwatchUiState()
        val health = FfiNetHealth(
            online = true,
            anilistRateLimited = false,
            anilistBlocked = true,
            activeSource = FfiCatalogSource.SHIKIMORI,
            retryAfterSecs = 120u,
            inFlight = 2u,
        )
        val afterHealth = reduceUiState(initial, FfiEvent.NetHealthChanged(health))
        assertEquals(FfiCatalogSource.SHIKIMORI, afterHealth.netHealth.activeSource)

        val afterImage = reduceUiState(
            afterHealth,
            FfiEvent.ImageReady(42u, FfiImageVariant.THUMB, "/data/local/42.bin"),
        )
        val same = reduceUiState(afterImage, FfiEvent.ImageReady(42u, FfiImageVariant.THUMB, "/data/local/42.bin"))
        assertTrue(same === afterImage)
        val banner = reduceUiState(same, FfiEvent.ImageReady(42u, FfiImageVariant.BANNER, "/banner"))
        assertEquals(2, banner.imageVariantPaths.size)
        assertEquals(
            "/data/local/42.bin",
            afterImage.imageVariantPaths[42u to FfiImageVariant.THUMB],
        )

        val afterClear = reduceUiState(afterImage, FfiEvent.CacheCleared(FfiBlobStats(0u, 0u, 100u)))
        assertTrue(afterClear.imageVariantPaths.isEmpty())
    }

    @Test
    fun reduceUiStateAppendsHomeFeedCommentsDownloadsAndDiagnostics() {
        val card1 = FfiMediaCard(
            id = 1u,
            malId = 1u,
            title = "Cowboy Bebop",
            russianTitle = "Ковбой Бибоп",
            thumbUrl = null,
            coverUrl = null,
            episodes = 26u,
            year = 1998u,
            score = 87u,
            format = FfiMediaFormat.TV,
            watchStatus = null,
            genres = listOf("Action"),
        )
        val card2 = card1.copy(id = 2u, title = "Trigun")
        val poster = card1.copy(thumbUrl = "thumb", coverUrl = "cover")
        assertEquals(FfiImageVariant.COVER, poster.posterVariant)
        assertEquals("cover", poster.posterTarget().coverUrl)
        assertEquals(null, poster.posterTarget().thumbUrl)
        val thumbOnly = poster.copy(coverUrl = null)
        assertEquals(FfiImageVariant.THUMB, thumbOnly.posterVariant)
        assertEquals("thumb", thumbOnly.posterTarget().thumbUrl)

        var st = AniwatchUiState(activeDetailId = 1u)
        st = reduceUiState(st, FfiEvent.HomeFeedPageLoaded(FfiHomeFeedPage(1u, true, listOf(card1))))
        st = reduceUiState(st, FfiEvent.HomeFeedPageLoaded(FfiHomeFeedPage(2u, false, listOf(card1, card2))))
        assertEquals(listOf(1u, 2u), st.homeFeedCards.map { it.id })
        assertFalse(st.homeFeedHasMore)

        val comment = FfiComment(
            id = 99u,
            author = "Tester",
            avatarUrl = null,
            body = "Great show",
            createdAtSec = 1000L,
            isOfftopic = false,
            isSummary = true,
            hasSpoiler = false,
        )
        st = reduceUiState(
            st,
            FfiEvent.CommentsLoaded(
                mediaId = 1u,
                page = FfiCommentsPage(1u, 1u, 10u, 1u, true, false, listOf(comment)),
            ),
        )
        assertEquals(1, st.comments.size)

        val dl = FfiDownloadedEpisode(
            mediaId = 1u,
            episode = 1u,
            source = FfiVideoSourceKind.ANILIBERTY,
            translationId = "alib",
            translationTitle = "AniLiberty",
            quality = FfiVideoQuality.Q1080,
            mediaTitle = "Cowboy Bebop",
            russianTitle = null,
            episodeTitle = "Asteroid Blues",
            thumbUrl = null,
            filePath = "/tmp/ep1.mp4",
            status = FfiDownloadStatus.COMPLETED,
            progressPct = 100u,
            downloadedBytes = 1024u,
            totalBytes = 1024u,
            durationSec = 1440u,
            openingStartSec = null,
            openingEndSec = null,
            errorMsg = null,
            createdAtMs = 1u,
            updatedAtMs = 2u,
        )
        st = reduceUiState(st, FfiEvent.DownloadsUpdated(listOf(dl)))
        assertEquals(1, st.downloads.size)

        st = reduceUiState(
            st,
            FfiEvent.ProxyDiagnostics(listOf(FfiServiceProbe("AniList", true, 42u, "OK"))),
        )
        assertEquals(1, st.proxyDiagnostics?.size)
        assertFalse(st.testingProxy)
    }

    @Test
    fun formatHelpersMatchDesktopConventions() {
        assertEquals(3, weekdayIndex(0L, ZoneOffset.UTC)) // 1970-01-01 was Thursday (index 3)
        assertEquals("Вышло", formatCountdown(100, 200))
        assertEquals("Через 15 мин", formatCountdown(1000, 100))
        assertEquals("Через 2 дн.", formatCountdown(200_000, 0))
        assertEquals("1:15", formatClock(75))
        assertEquals("1:01:01", formatClock(3661))
        assertEquals("1998 · 26 эп. · ТВ", metaLine(1998u, 26u, FfiMediaFormat.TV))
        assertEquals("Ковбой Бибоп", pickTitle(true, "Cowboy Bebop", "Ковбой Бибоп"))
        assertEquals("Cowboy Bebop", pickTitle(false, "Cowboy Bebop", "Ковбой Бибоп"))
        assertTrue((syntheticMediaId("https://example.com/a.jpg") and 0x8000_0000u) != 0u)
    }

    @Test
    fun posterLayoutAndLabelsMatchDesktop() {
        assertEquals(listOf(2, 2, 3, 5, 7, 8), listOf(288, 480, 504, 880, 1312, 1600).map { posterColumns(it.toFloat()) })
        assertEquals("8.7", scoreText(87u))
        assertEquals("10.0", scoreText(100u))
        assertEquals("Просмотрено 0 из 12", progressLabel(0u, 12u))
        assertEquals("Просмотрено серий — 3", progressLabel(3u, null))
        assertEquals("Просмотрено серий — 3", progressLabel(3u, 0u))
    }

    @Test
    fun pathsAreBoundedDuringLongScroll() {
        var state = AniwatchUiState()
        for (id in 1u..300u) {
            state = reduceUiState(state, FfiEvent.ImageReady(id, FfiImageVariant.THUMB, "/$id"))
        }
        assertEquals(256, state.imageVariantPaths.size)
        assertEquals("/300", state.imageVariantPaths[300u to FfiImageVariant.THUMB])
    }

    @Test
    fun spotlightPrefersNewAiringAboveSixAndRotatesOnRefresh() {
        fun mk(id: UInt, year: UShort, score: UByte) = FfiMediaCard(
            id = id,
            malId = null,
            title = "Title $id",
            russianTitle = null,
            thumbUrl = null,
            coverUrl = null,
            episodes = 12u,
            year = year,
            score = score,
            format = FfiMediaFormat.TV,
            watchStatus = null,
            genres = emptyList(),
        )

        val trending = FfiShelfSnapshot(
            kind = FfiShelfKind.TRENDING,
            title = "Trending",
            cards = listOf(mk(1u, 2012u, 92u), mk(2u, 2016u, 90u)),
            hasMore = false,
        )
        val airingCards = (100u..115u).map { mk(it, 2026u, 75u) } + listOf(
            mk(98u, 1999u, 88u),
            mk(99u, 2026u, 58u),
        )
        val airing = FfiShelfSnapshot(
            kind = FfiShelfKind.AIRING,
            title = "Airing",
            cards = airingCards,
            hasMore = false,
        )
        val health = FfiNetHealth(
            online = true,
            anilistRateLimited = false,
            anilistBlocked = false,
            activeSource = FfiCatalogSource.AUTO,
            retryAfterSecs = 0u,
            inFlight = 0u,
        )
        fun snap(ms: ULong, fromCache: Boolean) = uniffi.aniwatch_ffi.FfiHomeSnapshot(
            shelves = listOf(trending, airing),
            airing = emptyList(),
            netHealth = health,
            fromCache = fromCache,
            generatedAtMs = ms,
        )

        var st = AniwatchUiState(spotlightSeed = 0x1234L)
        st = reduceUiState(st, FfiEvent.HomeUpdated(snap(1_797_379_200_000uL, true)))
        assertEquals(8, st.spotlightIds.size)
        assertTrue(st.spotlightIds.all { it in 100u..115u })

        val firstBatch = st.spotlightIds
        st = reduceUiState(st.copy(homeRefreshing = true), FfiEvent.HomeUpdated(snap(1_797_379_210_000uL, false)))
        assertEquals(8, st.spotlightIds.size)
        assertTrue(st.spotlightIds.all { it in 100u..115u && it !in firstBatch })
    }

    @Test
    fun androidUpscaleSizingAndModeNormalizationWorkCorrectly() {
        assertEquals(1708 to 960, computeUpscaleOutputSize(854, 480, 1920, 1080))
        assertEquals(1920 to 1080, computeUpscaleOutputSize(1280, 720, 1920, 1080))
        assertEquals(2560 to 1440, computeUpscaleOutputSize(1280, 720, 2560, 1440))
        assertEquals(2560 to 1440, computeUpscaleOutputSize(1920, 1080, 2560, 1440))
        assertEquals(3840 to 2160, computeUpscaleOutputSize(3840, 2160, 2560, 1440))

        assertEquals(FfiPlayerUpscaleMode.HIGH_QUALITY, normalizeAndroidUpscaleMode(FfiPlayerUpscaleMode.RTX_VSR))
        assertFalse(FfiPlayerUpscaleMode.RTX_VSR in AndroidUpscaleModes)
        assertEquals(FfiPlayerUpscaleMode.HIGH_QUALITY, nextAndroidUpscaleMode(FfiPlayerUpscaleMode.OFF))
        assertEquals(FfiPlayerUpscaleMode.OFF, nextAndroidUpscaleMode(FfiPlayerUpscaleMode.ANIME4K_DENOISE))
        assertEquals("Anime4K HQ", upscaleModeLabel(FfiPlayerUpscaleMode.ANIME4K_QUALITY))

        val initial = AniwatchUiState()
        val updated = reduceUiState(
            initial,
            FfiEvent.SettingsUpdated(initial.settings.copy(playerUpscale = FfiPlayerUpscaleMode.ANIME4K_FAST)),
        )
        assertEquals(FfiPlayerUpscaleMode.ANIME4K_FAST, updated.settings.playerUpscale)
    }

    @Test
    fun watchButtonStateCoversLoadingReadyAndEmptyStates() {
        val ep1 = FfiEpisodeRow(1u, "Ep 1", 1440u, 0u, false, null, null, true, true, true)
        val ep3 = FfiEpisodeRow(3u, "Ep 3", 1440u, 320u, false, null, null, true, true, true)
        val tr = FfiTranslationOption("alib", "AniLiberty", FfiVideoSourceKind.ANILIBERTY, 12u)

        val loadingState = resolveWatchButtonState(
            sourcesLoading = true,
            hasTranslations = false,
            continueTarget = null,
            selectedTranslation = null,
        )
        assertEquals("Смотреть", loadingState.label)
        assertFalse(loadingState.enabled)
        assertTrue(loadingState.loading)

        val selectingTranslationState = resolveWatchButtonState(
            sourcesLoading = false,
            hasTranslations = true,
            continueTarget = ep1 to false,
            selectedTranslation = null,
        )
        assertEquals("Смотреть", selectingTranslationState.label)
        assertFalse(selectingTranslationState.enabled)
        assertTrue(selectingTranslationState.loading)

        val readyUnwatched = resolveWatchButtonState(
            sourcesLoading = false,
            hasTranslations = true,
            continueTarget = ep1 to false,
            selectedTranslation = tr,
        )
        assertEquals("Смотреть", readyUnwatched.label)
        assertTrue(readyUnwatched.enabled)
        assertFalse(readyUnwatched.loading)

        val readyContinue = resolveWatchButtonState(
            sourcesLoading = false,
            hasTranslations = true,
            continueTarget = ep3 to true,
            selectedTranslation = tr,
        )
        assertEquals("Продолжить просмотр", readyContinue.label)
        assertTrue(readyContinue.enabled)
        assertFalse(readyContinue.loading)

        val emptySources = resolveWatchButtonState(
            sourcesLoading = false,
            hasTranslations = false,
            continueTarget = null,
            selectedTranslation = null,
        )
        assertEquals("Источники не найдены", emptySources.label)
        assertFalse(emptySources.enabled)
        assertFalse(emptySources.loading)
    }

    @Test
    fun playerControlsHiddenInPictureInPictureMode() {
        assertFalse(shouldShowPlayerControls(hudVisible = true, inPictureInPicture = true))
        assertTrue(shouldShowPlayerControls(hudVisible = true, inPictureInPicture = false))
        assertFalse(shouldShowPlayerControls(hudVisible = false, inPictureInPicture = false))
    }

    @Test
    fun playerOrientationFollowsFullscreenToggleMinimizeAndPip() {
        assertEquals(
            ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE,
            resolvePlayerRequestedOrientation(minimized = false, inPictureInPicture = false, forcePortrait = false),
        )
        assertEquals(
            ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT,
            resolvePlayerRequestedOrientation(minimized = false, inPictureInPicture = false, forcePortrait = true),
        )
        assertEquals(
            ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED,
            resolvePlayerRequestedOrientation(minimized = true, inPictureInPicture = false, forcePortrait = false),
        )
        assertEquals(
            ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED,
            resolvePlayerRequestedOrientation(minimized = false, inPictureInPicture = true, forcePortrait = false),
        )
    }

    @Test
    fun networkRecoveryTriggersOnVpnOrNetworkChangeAndDetectsRecoverableFailures() {
        val noVpn = NetworkSignature(networkHandle = 10L, hasVpn = false, hasInternet = true, validated = true)
        val withVpn = NetworkSignature(networkHandle = 20L, hasVpn = true, hasInternet = true, validated = true)
        val offline = NetworkSignature(networkHandle = 0L, hasVpn = false, hasInternet = false, validated = false)

        assertFalse(shouldTriggerNetworkRecovery(null, noVpn))
        assertFalse(shouldTriggerNetworkRecovery(withVpn, offline))
        assertFalse(shouldTriggerNetworkRecovery(noVpn, noVpn))
        assertTrue(shouldTriggerNetworkRecovery(withVpn, noVpn))
        assertTrue(shouldTriggerNetworkRecovery(noVpn, withVpn))
        assertTrue(shouldTriggerNetworkRecovery(offline, noVpn))

        assertTrue(hasRecoverableFailure(AniwatchUiState(homeLoadFailed = true)))
        assertTrue(
            hasRecoverableFailure(
                AniwatchUiState(
                    activeDetailId = 1u,
                    detailLoading = false,
                    selectedDetail = null,
                ),
            ),
        )
        assertTrue(
            hasRecoverableFailure(
                AniwatchUiState(
                    netHealth = FfiNetHealth(
                        online = true,
                        anilistRateLimited = false,
                        anilistBlocked = true,
                        activeSource = FfiCatalogSource.SHIKIMORI,
                        retryAfterSecs = 0u,
                        inFlight = 0u,
                    ),
                ),
            ),
        )
    }

    @Test
    fun openingSegmentRangeEpisodeScrollAndHtmlDecodingWork() {
        val opRange = computeOpeningSegmentRange(90u, 180u, 1_440_000L)
        assertEquals(90_000f / 1_440_000f, opRange!!.first, 0.0001f)
        assertEquals(180_000f / 1_440_000f, opRange.second, 0.0001f)
        assertEquals(null, computeOpeningSegmentRange(100u, 100u, 1_000_000L))
        assertEquals(null, computeOpeningSegmentRange(0u, 90u, 0L))

        val eps = (1..10).map { n ->
            FfiEpisodeRow(n.toUShort(), "Ep $n", 1440u, 0u, n < 6, null, null, true, true, true)
        }
        assertEquals(4, resolveInitialEpisodeScrollIndex(eps, 6u, queryBlank = true))
        assertEquals(0, resolveInitialEpisodeScrollIndex(eps, 6u, queryBlank = false))
        assertEquals(0, resolveInitialEpisodeScrollIndex(eps, 1u, queryBlank = true))

        assertEquals(
            "Line 1 & \"2\"\n\nIt's ok",
            stripHtmlTags("<p>Line 1 &amp; &quot;2&quot;</p><br/><br><br>It&#039;s ok"),
        )
    }

    @Test
    fun edAutoNextCountdownRespectsPauseCancelAndExit() {
        assertEquals(
            null to false,
            stepEdAutoNext(null, 0L, enabled = false, inEnding = true, isPlaying = true, hasNext = true, cancelled = false),
        )
        assertEquals(
            null to false,
            stepEdAutoNext(null, 0L, enabled = true, inEnding = true, isPlaying = true, hasNext = false, cancelled = false),
        )
        assertEquals(
            ED_AUTO_NEXT_DELAY_MS to false,
            stepEdAutoNext(null, 500L, enabled = true, inEnding = true, isPlaying = true, hasNext = true, cancelled = false),
        )
        assertEquals(
            2_900L to false,
            stepEdAutoNext(5_000L, 2_100L, enabled = true, inEnding = true, isPlaying = true, hasNext = true, cancelled = false),
        )
        assertEquals(
            2_900L to false,
            stepEdAutoNext(2_900L, 1_000L, enabled = true, inEnding = true, isPlaying = false, hasNext = true, cancelled = false),
        )
        assertEquals(
            null to true,
            stepEdAutoNext(2_900L, 2_900L, enabled = true, inEnding = true, isPlaying = true, hasNext = true, cancelled = false),
        )
        assertEquals(
            null to false,
            stepEdAutoNext(2_900L, 500L, enabled = true, inEnding = false, isPlaying = true, hasNext = true, cancelled = false),
        )
        assertEquals(
            null to false,
            stepEdAutoNext(2_900L, 500L, enabled = true, inEnding = true, isPlaying = true, hasNext = true, cancelled = true),
        )
    }

    @Test
    fun seekTargetClampsWithinSafeDurationBounds() {
        assertEquals(0L, computeSeekTargetMs(currentPosMs = 4_000L, deltaMs = -10_000L, durationMs = 120_000L))
        assertEquals(20_000L, computeSeekTargetMs(currentPosMs = 30_000L, deltaMs = -10_000L, durationMs = 120_000L))
        assertEquals(40_000L, computeSeekTargetMs(currentPosMs = 30_000L, deltaMs = 10_000L, durationMs = 120_000L))
        assertEquals(119_000L, computeSeekTargetMs(currentPosMs = 115_000L, deltaMs = 10_000L, durationMs = 120_000L))
        assertEquals(0L, computeSeekTargetMs(currentPosMs = 500L, deltaMs = 10_000L, durationMs = 800L))
        assertEquals(15_000L, computeSeekTargetMs(currentPosMs = 5_000L, deltaMs = 10_000L, durationMs = 0L))
        assertEquals(0L, computeSeekTargetMs(currentPosMs = 3_000L, deltaMs = -10_000L, durationMs = -1L))
    }

    @Test
    fun volumeDragAccumulatesStepsAndPreservesRemainder() {
        assertEquals(0 to 0f, consumeVolumeDragSteps(accumulatedPx = 100f, stepPx = 0f))
        assertEquals(0 to -20f, consumeVolumeDragSteps(accumulatedPx = -20f, stepPx = 36f))
        assertEquals(1 to -4f, consumeVolumeDragSteps(accumulatedPx = -40f, stepPx = 36f))
        assertEquals(2 to -3f, consumeVolumeDragSteps(accumulatedPx = -75f, stepPx = 36f))
        assertEquals(0 to 18f, consumeVolumeDragSteps(accumulatedPx = 18f, stepPx = 36f))
        assertEquals(-1 to 4f, consumeVolumeDragSteps(accumulatedPx = 40f, stepPx = 36f))
        assertEquals(-2 to 8f, consumeVolumeDragSteps(accumulatedPx = 80f, stepPx = 36f))
    }

    @Test
    fun reduceUiStateHandlesWifiSyncStatusAndCompletion() {
        val snap = FfiWifiSyncSnapshot(
            config = FfiWifiSyncConfig(
                enabled = true,
                deviceName = "Pixel",
                autoSync = true,
                syncDownloads = false,
            ),
            running = true,
            deviceId = "abc",
            localIp = "192.168.1.5",
            listenPort = 47832u,
            pairing = null,
            discoveredPeers = emptyList(),
            pairedPeers = emptyList(),
            syncing = false,
            transfer = null,
            lastSummary = null,
            lastError = null,
        )
        val afterStatus = reduceUiState(AniwatchUiState(), FfiEvent.WifiSyncStatusChanged(snap))
        assertEquals(true, afterStatus.wifiSync?.running)
        assertEquals("Pixel", afterStatus.wifiSync?.config?.deviceName)

        val summary = FfiWifiSyncSummary(
            peerDeviceId = "def",
            peerName = "Desktop",
            collectionImported = 4u,
            collectionPushed = 7u,
            historyImported = 2u,
            tagsMerged = 1u,
            translationsMerged = 3u,
            settingsUpdated = true,
            downloadsTransferred = 1u,
            syncedAtMs = 123456u,
        )
        val afterDone = reduceUiState(afterStatus, FfiEvent.WifiSyncCompleted(summary))
        assertEquals("Desktop", afterDone.wifiSync?.lastSummary?.peerName)
        assertTrue(afterDone.infoMessage?.contains("Desktop") == true)
    }
}
