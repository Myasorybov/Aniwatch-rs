@file:kotlin.OptIn(ExperimentalMaterial3Api::class)

package dev.aniwatch.ui.player

import android.app.Activity
import android.content.Context
import android.content.pm.ActivityInfo
import android.media.AudioManager
import android.net.Uri
import android.os.SystemClock
import androidx.annotation.OptIn
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.Audiotrack
import androidx.compose.material.icons.filled.BrightnessHigh
import androidx.compose.material.icons.filled.FastForward
import androidx.compose.material.icons.filled.FastRewind
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Layers
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PictureInPictureAlt
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.ScreenRotation
import androidx.compose.material.icons.filled.SkipNext
import androidx.compose.material.icons.filled.SkipPrevious
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import kotlin.math.abs
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DefaultDataSource
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.hls.HlsMediaSource
import androidx.media3.session.MediaSession
import androidx.media3.ui.PlayerView
import dev.aniwatch.core.ActivePlayback
import dev.aniwatch.ui.components.AniChip
import dev.aniwatch.ui.components.IconAction
import dev.aniwatch.ui.components.PrimaryButton
import dev.aniwatch.ui.components.SecondaryButton
import dev.aniwatch.ui.components.TagPill
import dev.aniwatch.ui.theme.AniType
import dev.aniwatch.ui.theme.ImmersiveBarsEffect
import dev.aniwatch.ui.theme.LocalPalette
import dev.aniwatch.ui.theme.Radius
import dev.aniwatch.ui.theme.Space
import dev.aniwatch.ui.util.formatClock
import dev.aniwatch.ui.util.pickTitle
import dev.aniwatch.ui.util.relationLabel
import java.io.File
import kotlinx.coroutines.delay
import uniffi.aniwatch_ffi.FfiEpisodeRow
import uniffi.aniwatch_ffi.FfiPlayerUpscaleMode

private val SpeedOptions = listOf(1.0f to "1×", 1.25f to "1.25×", 1.5f to "1.5×", 2.0f to "2×", 0.75f to "0.75×")

@Stable
class PlayerUiController {
    internal var player: ExoPlayer? = null

    fun togglePlayPause() {
        val p = player ?: return
        if (p.isPlaying) p.pause() else p.play()
    }
}

internal fun shouldShowPlayerControls(hudVisible: Boolean, inPictureInPicture: Boolean): Boolean =
    hudVisible && !inPictureInPicture

internal fun resolvePlayerRequestedOrientation(
    minimized: Boolean,
    inPictureInPicture: Boolean,
    forcePortrait: Boolean,
): Int = when {
    minimized || inPictureInPicture -> ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
    forcePortrait -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
    else -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
}

internal const val ED_AUTO_NEXT_DELAY_MS = 5_000L

internal fun stepEdAutoNext(
    remainingMs: Long?,
    elapsedMs: Long,
    enabled: Boolean,
    inEnding: Boolean,
    isPlaying: Boolean,
    hasNext: Boolean,
    cancelled: Boolean,
): Pair<Long?, Boolean> {
    if (!enabled || !hasNext || cancelled || !inEnding) {
        return null to false
    }
    if (!isPlaying) {
        return remainingMs to false
    }
    val base = remainingMs ?: return ED_AUTO_NEXT_DELAY_MS to false
    val next = base - elapsedMs.coerceAtLeast(0L)
    return if (next <= 0L) null to true else next to false
}

internal fun computeOpeningSegmentRange(
    openingStartSec: UInt?,
    openingEndSec: UInt?,
    durationMs: Long,
): Pair<Float, Float>? {
    val endSec = openingEndSec?.toLong() ?: return null
    if (durationMs <= 0L || endSec <= 0L) return null
    val startSec = (openingStartSec?.toLong() ?: 0L).coerceAtLeast(0L)
    if (endSec <= startSec) return null
    val startFrac = (startSec * 1000f / durationMs.toFloat()).coerceIn(0f, 1f)
    val endFrac = (endSec * 1000f / durationMs.toFloat()).coerceIn(startFrac, 1f)
    return if (endFrac > startFrac) startFrac to endFrac else null
}

internal fun computeSeekTargetMs(
    currentPosMs: Long,
    deltaMs: Long,
    durationMs: Long,
): Long {
    val raw = (currentPosMs + deltaMs).coerceAtLeast(0L)
    if (durationMs <= 0L) return raw
    val maxSeek = (durationMs - 1_000L).coerceAtLeast(0L)
    return raw.coerceAtMost(maxSeek)
}

internal fun consumeVolumeDragSteps(
    accumulatedPx: Float,
    stepPx: Float,
): Pair<Int, Float> {
    if (stepPx <= 0f) return 0 to 0f
    val stepsDown = (accumulatedPx / stepPx).toInt()
    if (stepsDown == 0) return 0 to accumulatedPx
    val remaining = accumulatedPx - stepsDown * stepPx
    // Upward drag produces negative dragAmount -> positive volume step (+1 = raise).
    return -stepsDown to remaining
}

@OptIn(UnstableApi::class)
@Composable
fun Media3PlayerSlot(
    playback: ActivePlayback,
    minimized: Boolean,
    inPictureInPicture: Boolean,
    autoSkipOpening: Boolean,
    autoNextEpisode: Boolean,
    upscaleMode: FfiPlayerUpscaleMode,
    controller: PlayerUiController,
    onChangeUpscaleMode: (FfiPlayerUpscaleMode) -> Unit,
    onUpdateHud: (Boolean, Long, Long) -> Unit,
    onSavePosition: (UInt, UShort, UInt, UInt) -> Unit,
    onSwitchEpisode: (FfiEpisodeRow) -> Unit,
    onEnterPictureInPicture: () -> Unit,
    onMinimize: () -> Unit,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
    autoSkipEnding: Boolean = false,
    autoNextOnEnding: Boolean = false,
    preferRussianTitles: Boolean = true,
    onOpenRelated: (UInt, UInt?, String) -> Unit = { _, _, _ -> },
    onPrefetchNextEpisode: () -> Unit = {},
) {
    if (!minimized && !inPictureInPicture) {
        ImmersiveBarsEffect()
    }

    val pal = LocalPalette.current
    val context = LocalContext.current
    val activity = context as? Activity
    val audioManager = remember {
        context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    }

    val normalizedUpscale = normalizeAndroidUpscaleMode(upscaleMode)
    val modeHolder = remember { UpscaleModeHolder(normalizedUpscale) }
    SideEffect {
        modeHolder.set(normalizedUpscale)
    }

    val (maxUpscaleW, maxUpscaleH) = remember(context) {
        val dm = context.resources.displayMetrics
        val longSide = maxOf(dm.widthPixels, dm.heightPixels).coerceIn(1920, MAX_MOBILE_UPSCALE_W)
        val shortSide = minOf(dm.widthPixels, dm.heightPixels).coerceIn(1080, MAX_MOBILE_UPSCALE_H)
        longSide to shortSide
    }

    val streamKey = playback.localFilePath ?: playback.proxyUrl ?: playback.stream.url
    var effectsPipelineActive by remember {
        mutableStateOf(normalizedUpscale != FfiPlayerUpscaleMode.OFF)
    }
    var resumePosOnRebuildMs by remember {
        mutableLongStateOf(playback.initialPositionSec.toLong() * 1000L)
    }
    var resumeSpeedOnRebuild by remember { mutableFloatStateOf(1.0f) }

    val player = remember(effectsPipelineActive) {
        val loadControl = DefaultLoadControl.Builder()
            .setBufferDurationsMs(
                /* minBufferMs = */ 15_000,
                /* maxBufferMs = */ 60_000,
                /* bufferForPlaybackMs = */ 1_000,
                /* bufferForPlaybackAfterRebufferMs = */ 1_500,
            )
            .setPrioritizeTimeOverSizeThresholds(true)
            .build()

        val audioAttrs = AudioAttributes.Builder()
            .setUsage(C.USAGE_MEDIA)
            .setContentType(C.AUDIO_CONTENT_TYPE_MOVIE)
            .build()

        ExoPlayer.Builder(context)
            .setAudioAttributes(audioAttrs, true)
            .setHandleAudioBecomingNoisy(true)
            .setLoadControl(loadControl)
            .build()
            .apply {
                if (effectsPipelineActive) {
                    setVideoEffects(buildVideoUpscaleEffects(modeHolder, maxUpscaleW, maxUpscaleH))
                }
            }
    }

    var lastLoadedStreamKey by remember(player) { mutableStateOf<String?>(null) }
    LaunchedEffect(player, streamKey) {
        val isEpisodeSwitch = lastLoadedStreamKey != null && lastLoadedStreamKey != streamKey
        lastLoadedStreamKey = streamKey
        val startMs = if (isEpisodeSwitch) {
            playback.initialPositionSec.toLong() * 1000L
        } else {
            resumePosOnRebuildMs.takeIf { it > 0L } ?: (playback.initialPositionSec.toLong() * 1000L)
        }
        resumePosOnRebuildMs = 0L
        val httpFactory = DefaultHttpDataSource.Factory().apply {
            setUserAgent(
                "Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Mobile Safari/537.36",
            )
            setAllowCrossProtocolRedirects(true)
            setConnectTimeoutMs(8_000)
            setReadTimeoutMs(15_000)
            if (playback.proxyUrl == null) {
                playback.stream.referer?.let { ref ->
                    setDefaultRequestProperties(mapOf("Referer" to ref))
                }
            }
        }
        val dsFactory = DefaultDataSource.Factory(context, httpFactory)
        val uri = playback.localFilePath?.let { Uri.fromFile(File(it)) }
            ?: Uri.parse(playback.proxyUrl ?: playback.stream.url)
        val item = MediaItem.fromUri(uri)
        val isHls = playback.localFilePath == null &&
            (playback.proxyUrl != null ||
                playback.stream.url.substringBefore('?').substringBefore('#')
                    .lowercase().endsWith(".m3u8"))
        if (isHls) {
            val hlsSource = HlsMediaSource.Factory(dsFactory)
                .setAllowChunklessPreparation(true)
                .createMediaSource(item)
            player.setMediaSource(hlsSource)
        } else {
            player.setMediaItem(item)
        }
        if (startMs > 5_000L) {
            player.seekTo(startMs)
        }
        if (resumeSpeedOnRebuild != 1.0f) {
            player.setPlaybackSpeed(resumeSpeedOnRebuild)
        }
        player.prepare()
        player.playWhenReady = true
    }

    var isPlaying by remember(player) { mutableStateOf(true) }
    var isBuffering by remember(player) { mutableStateOf(true) }
    var posMs by remember(player) { mutableLongStateOf(0L) }
    var durMs by remember(player) { mutableLongStateOf(0L) }
    var speed by remember(player) { mutableFloatStateOf(resumeSpeedOnRebuild) }
    var hudVisible by remember(streamKey) { mutableStateOf(false) }
    var hudTick by remember { mutableStateOf(0) }
    var autoSkippedThisEp by remember(streamKey) { mutableStateOf(false) }
    var autoSkippedEndingThisEp by remember(streamKey) { mutableStateOf(false) }
    var edAutoNextRemainingMs by remember(streamKey) { mutableStateOf<Long?>(null) }
    var edAutoNextCancelled by remember(streamKey) { mutableStateOf(false) }
    var nextEpisodePrefetched by remember(streamKey) { mutableStateOf(false) }

    var showTrackSheet by remember { mutableStateOf(false) }
    var showEpisodesSheet by remember { mutableStateOf(false) }
    var showUpscaleSheet by remember { mutableStateOf(false) }
    var seekFlashText by remember { mutableStateOf<String?>(null) }
    var gestureHudText by remember { mutableStateOf<Pair<Boolean, String>?>(null) } // true=brightness, false=volume
    var forcePortrait by remember { mutableStateOf(false) }

    DisposableEffect(activity) {
        onDispose {
            activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        }
    }

    LaunchedEffect(activity, minimized, inPictureInPicture, forcePortrait) {
        val target = resolvePlayerRequestedOrientation(minimized, inPictureInPicture, forcePortrait)
        if (activity != null && activity.requestedOrientation != target) {
            activity.requestedOrientation = target
        }
    }

    // The full-screen player sits above NavHost. Leave its route intact.
    BackHandler(
        enabled = !minimized && !inPictureInPicture && !showTrackSheet && !showEpisodesSheet && !showUpscaleSheet,
        onBack = onClose,
    )

    val currentEpIdx = remember(playback.episodes, playback.episode) {
        playback.episodes.indexOfFirst { it.number == playback.episode }
    }
    val prevEpisode = if (currentEpIdx > 0) playback.episodes[currentEpIdx - 1] else null
    val nextEpisode = if (currentEpIdx >= 0 && currentEpIdx + 1 < playback.episodes.size) {
        playback.episodes[currentEpIdx + 1]
    } else {
        null
    }

    val latestPlayback by rememberUpdatedState(playback)
    val latestAutoNextEpisode by rememberUpdatedState(autoNextEpisode)
    val latestNextEpisode by rememberUpdatedState(nextEpisode)
    val latestOnSavePosition by rememberUpdatedState(onSavePosition)
    val latestOnSwitchEpisode by rememberUpdatedState(onSwitchEpisode)

    DisposableEffect(streamKey) {
        val outgoingMediaId = playback.mediaId
        val outgoingEpisode = playback.episode
        onDispose {
            val posSec = (player.currentPosition / 1000L).coerceAtLeast(0L).toUInt()
            val durSec = (player.duration / 1000L).coerceAtLeast(0L).toUInt()
            if (durSec > 0u) {
                latestOnSavePosition(outgoingMediaId, outgoingEpisode, posSec, durSec)
            }
        }
    }

    DisposableEffect(player) {
        controller.player = player
        val session = MediaSession.Builder(context, player).build()
        val listener = object : Player.Listener {
            override fun onPlaybackStateChanged(playbackState: Int) {
                isBuffering = playbackState == Player.STATE_BUFFERING
                val nextEp = latestNextEpisode
                if (playbackState == Player.STATE_ENDED && latestAutoNextEpisode && nextEp != null) {
                    val durSec = (player.duration / 1000L).coerceAtLeast(0L).toUInt()
                    if (durSec > 0u) {
                        latestOnSavePosition(latestPlayback.mediaId, latestPlayback.episode, durSec, durSec)
                    }
                    latestOnSwitchEpisode(nextEp)
                }
            }
        }
        player.addListener(listener)
        onDispose {
            if (controller.player === player) controller.player = null
            player.removeListener(listener)
            val posSec = (player.currentPosition / 1000L).coerceAtLeast(0L).toUInt()
            val durSec = (player.duration / 1000L).coerceAtLeast(0L).toUInt()
            if (durSec > 0u) {
                latestOnSavePosition(latestPlayback.mediaId, latestPlayback.episode, posSec, durSec)
            }
            session.release()
            player.release()
        }
    }

    // Sync live mode changes (including when changed in Settings while mini-player is active)
    LaunchedEffect(normalizedUpscale) {
        modeHolder.set(normalizedUpscale)
        if (!effectsPipelineActive && normalizedUpscale != FfiPlayerUpscaleMode.OFF) {
            resumePosOnRebuildMs = player.currentPosition.coerceAtLeast(0L)
            resumeSpeedOnRebuild = speed
            effectsPipelineActive = true
        }
    }

    // 250ms UI poll + 3s throttled FFI save + auto-skip OP/ED + 5s ED auto-next countdown + late next-ep prefetch
    LaunchedEffect(player, streamKey, autoSkipOpening, autoSkipEnding, autoNextOnEnding, autoNextEpisode, edAutoNextCancelled, playback.openingStartSec, playback.openingEndSec, playback.endingStartSec, playback.endingEndSec, nextEpisode) {
        var lastSaveMs = SystemClock.elapsedRealtime()
        var lastEdTickMs: Long? = null
        while (true) {
            val nowMs = SystemClock.elapsedRealtime()
            val elapsedMs = lastEdTickMs?.let { (nowMs - it).coerceAtLeast(0L) } ?: 0L
            lastEdTickMs = nowMs

            val curPos = player.currentPosition.coerceAtLeast(0L)
            val curDur = player.duration.coerceAtLeast(0L)
            val playingNow = player.isPlaying
            isPlaying = playingNow
            posMs = curPos
            durMs = curDur
            onUpdateHud(playingNow, curPos / 1000L, curDur / 1000L)

            val posSec = curPos / 1000L
            val opStart = playback.openingStartSec?.toLong() ?: 0L
            val opEnd = playback.openingEndSec?.toLong()
            if (autoSkipOpening && !autoSkippedThisEp && opEnd != null && posSec in opStart until opEnd) {
                autoSkippedThisEp = true
                player.seekTo(opEnd * 1000L)
            }
            val edStart = playback.endingStartSec?.toLong()
            val edEnd = playback.endingEndSec?.toLong()
            if (!nextEpisodePrefetched && nextEpisode != null && curDur > 0L) {
                val nearEnd = (curDur - curPos <= 90_000L) ||
                    (curPos * 100L >= curDur * 80L) ||
                    (edStart != null && posSec + 30L >= edStart)
                if (nearEnd) {
                    nextEpisodePrefetched = true
                    onPrefetchNextEpisode()
                }
            }
            val inEndingNow = edStart != null && edEnd != null && edEnd > edStart && posSec in edStart until edEnd
            val (nextRemaining, triggerEdNext) = stepEdAutoNext(
                remainingMs = edAutoNextRemainingMs,
                elapsedMs = elapsedMs,
                enabled = autoNextOnEnding,
                inEnding = inEndingNow,
                isPlaying = playingNow,
                hasNext = nextEpisode != null,
                cancelled = edAutoNextCancelled,
            )
            edAutoNextRemainingMs = nextRemaining
            if (triggerEdNext && nextEpisode != null) {
                val durSec = (curDur / 1000L).coerceAtLeast(0L).toUInt()
                if (durSec > 0u) {
                    onSavePosition(playback.mediaId, playback.episode, durSec, durSec)
                }
                onSwitchEpisode(nextEpisode)
                return@LaunchedEffect
            }
            if (autoSkipEnding && !autoSkippedEndingThisEp && !(autoNextOnEnding && nextEpisode != null) && inEndingNow && edEnd != null) {
                autoSkippedEndingThisEp = true
                val nearEnd = curDur > 0L && (edEnd * 1000L + 20_000L >= curDur) && nextEpisode != null
                if (nearEnd && autoNextEpisode && nextEpisode != null) {
                    val durSec = (curDur / 1000L).coerceAtLeast(0L).toUInt()
                    if (durSec > 0u) {
                        onSavePosition(playback.mediaId, playback.episode, durSec, durSec)
                    }
                    onSwitchEpisode(nextEpisode)
                } else {
                    player.seekTo(edEnd * 1000L)
                }
            }

            if (nowMs - lastSaveMs >= 3_000L && playingNow && curDur > 0L) {
                lastSaveMs = nowMs
                onSavePosition(
                    playback.mediaId,
                    playback.episode,
                    (curPos / 1000L).toUInt(),
                    (curDur / 1000L).toUInt(),
                )
            }
            delay(250L)
        }
    }

    // Hide all custom controls and overlays immediately when entering PiP.
    LaunchedEffect(inPictureInPicture) {
        if (inPictureInPicture) {
            hudVisible = false
            showTrackSheet = false
            showEpisodesSheet = false
            showUpscaleSheet = false
            seekFlashText = null
            gestureHudText = null
        }
    }

    // Auto-hide HUD after 3.2s
    LaunchedEffect(hudVisible, hudTick, isPlaying, showTrackSheet, showEpisodesSheet, showUpscaleSheet) {
        if (hudVisible && isPlaying && !showTrackSheet && !showEpisodesSheet && !showUpscaleSheet) {
            delay(3_200L)
            hudVisible = false
        }
    }

    // Auto-clear flash overlays
    LaunchedEffect(seekFlashText) {
        if (seekFlashText != null) {
            delay(750L)
            seekFlashText = null
        }
    }
    LaunchedEffect(gestureHudText) {
        if (gestureHudText != null) {
            delay(900L)
            gestureHudText = null
        }
    }

    if (minimized) {
        Box(modifier = Modifier.size(0.dp)) {
            AndroidView(
                factory = { ctx ->
                    PlayerView(ctx).apply {
                        this.player = player
                        useController = false
                        isClickable = false
                        isFocusable = false
                        isFocusableInTouchMode = false
                    }
                },
                update = { view -> view.player = player },
            )
        }
        return
    }

    var draggingSeek by remember { mutableStateOf(false) }
    var dragFraction by remember { mutableFloatStateOf(0f) }

    val inOpening = remember(posMs, playback.openingStartSec, playback.openingEndSec) {
        val opEnd = playback.openingEndSec?.toLong() ?: return@remember false
        val opStart = playback.openingStartSec?.toLong() ?: 0L
        (posMs / 1000L) in opStart until opEnd
    }
    val inEnding = remember(posMs, playback.endingStartSec, playback.endingEndSec) {
        val edEnd = playback.endingEndSec?.toLong() ?: return@remember false
        val edStart = playback.endingStartSec?.toLong() ?: return@remember false
        edEnd > edStart && (posMs / 1000L) in edStart until edEnd
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(Color.Black)
            .pointerInput(Unit) {
                awaitPointerEventScope {
                    while (true) {
                        awaitPointerEvent(PointerEventPass.Main).changes.forEach { it.consume() }
                    }
                }
            },
    ) {
        AndroidView(
            factory = { ctx ->
                PlayerView(ctx).apply {
                    this.player = player
                    useController = false
                    isClickable = false
                    isFocusable = false
                    isFocusableInTouchMode = false
                }
            },
            update = { view -> view.player = player },
            modifier = Modifier.fillMaxSize(),
        )

        // Dedicated Compose gesture layer sitting above AndroidView so touches never leak via PointerInteropFilter.
        Box(
            modifier = Modifier
                .fillMaxSize()
                .pointerInput(player, inPictureInPicture) {
                    if (inPictureInPicture) {
                        awaitPointerEventScope {
                            while (true) {
                                awaitPointerEvent(PointerEventPass.Main).changes.forEach { it.consume() }
                            }
                        }
                    } else {
                        detectTapGestures(
                            onTap = {
                                hudVisible = !hudVisible
                                if (hudVisible) hudTick++
                            },
                            onDoubleTap = { offset ->
                                val forward = offset.x >= size.width / 2f
                                val deltaMs = if (forward) 10_000L else -10_000L
                                val targetMs = computeSeekTargetMs(
                                    currentPosMs = player.currentPosition,
                                    deltaMs = deltaMs,
                                    durationMs = player.duration,
                                )
                                player.seekTo(targetMs)
                                seekFlashText = if (forward) "+10 сек" else "-10 сек"
                            },
                        )
                    }
                }
                .then(
                    if (inPictureInPicture) {
                        Modifier
                    } else {
                        Modifier.pointerInput(player, activity) {
                            val stepPx = 36.dp.toPx()
                            var volumeDragAccumPx = 0f
                            detectVerticalDragGestures(
                                onDragStart = { volumeDragAccumPx = 0f },
                                onDragEnd = { volumeDragAccumPx = 0f },
                                onDragCancel = { volumeDragAccumPx = 0f },
                            ) { change, dragAmount ->
                                change.consume()
                                val isLeft = change.position.x < size.width / 2f
                                if (isLeft && activity != null) {
                                    val lp = activity.window.attributes
                                    val cur = if (lp.screenBrightness < 0f) 0.5f else lp.screenBrightness
                                    val next = (cur - dragAmount / 600f).coerceIn(0.05f, 1.0f)
                                    lp.screenBrightness = next
                                    activity.window.attributes = lp
                                    gestureHudText = true to "${(next * 100).toInt()}%"
                                } else if (!isLeft) {
                                    volumeDragAccumPx += dragAmount
                                    val (steps, remaining) = consumeVolumeDragSteps(volumeDragAccumPx, stepPx)
                                    volumeDragAccumPx = remaining
                                    if (steps != 0) {
                                        val dir = if (steps > 0) AudioManager.ADJUST_RAISE else AudioManager.ADJUST_LOWER
                                        repeat(abs(steps)) {
                                            audioManager.adjustStreamVolume(AudioManager.STREAM_MUSIC, dir, 0)
                                        }
                                        val cur = audioManager.getStreamVolume(AudioManager.STREAM_MUSIC)
                                        val max = audioManager.getStreamMaxVolume(AudioManager.STREAM_MUSIC).coerceAtLeast(1)
                                        gestureHudText = false to "${(cur * 100 / max)}%"
                                    }
                                }
                            }
                        }
                    },
                ),
        )

        if (!inPictureInPicture) {
            // Buffering indicator
        if (isBuffering && seekFlashText == null) {
            Box(
                modifier = Modifier
                    .align(Alignment.Center)
                    .clip(CircleShape)
                    .background(Color.Black.copy(alpha = 0.60f))
                    .padding(14.dp),
            ) {
                CircularProgressIndicator(
                    color = Color.White,
                    strokeWidth = 3.dp,
                    modifier = Modifier.size(30.dp),
                )
            }
        }

        // Gesture / seek flash feedback
        seekFlashText?.let { txt ->
            Box(
                modifier = Modifier
                    .align(Alignment.Center)
                    .clip(RoundedCornerShape(50))
                    .background(Color.Black.copy(alpha = 0.72f))
                    .padding(horizontal = 18.dp, vertical = 10.dp),
            ) {
                Text(txt, style = AniType.bodyStrong, color = Color.White)
            }
        }
        gestureHudText?.let { (isBrightness, value) ->
            Row(
                modifier = Modifier
                    .align(Alignment.TopCenter)
                    .padding(top = 80.dp)
                    .clip(RoundedCornerShape(50))
                    .background(Color.Black.copy(alpha = 0.72f))
                    .padding(horizontal = 16.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = if (isBrightness) Icons.Default.BrightnessHigh else Icons.AutoMirrored.Filled.VolumeUp,
                    contentDescription = null,
                    tint = Color.White,
                    modifier = Modifier.size(18.dp),
                )
                Text(value, style = AniType.captionStrong, color = Color.White)
            }
        }

        // Skip opening / ending floating pill
        if (inOpening && playback.openingEndSec != null) {
            Box(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.displayCutout))
                    .padding(end = Space.MD.dp, bottom = if (hudVisible) 130.dp else 28.dp),
            ) {
                PrimaryButton(
                    label = "Пропустить OP → ${formatClock(playback.openingEndSec.toLong())}",
                    icon = Icons.Default.FastForward,
                    onClick = {
                        player.seekTo(playback.openingEndSec.toLong() * 1000L)
                        hudTick++
                    },
                )
            }
        } else {
            val activeEdRemMs = edAutoNextRemainingMs
            if (activeEdRemMs != null && nextEpisode != null && !edAutoNextCancelled) {
                val secsLeft = ((activeEdRemMs + 999L) / 1000L).coerceAtLeast(1L)
                val btnLabel = if (isPlaying) {
                    "Серия ${nextEpisode.number} ($secsLeft с)"
                } else {
                    "Серия ${nextEpisode.number} (пауза · $secsLeft с)"
                }
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.displayCutout))
                        .padding(end = Space.MD.dp, bottom = if (hudVisible) 130.dp else 28.dp),
                ) {
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        PrimaryButton(
                            label = btnLabel,
                            icon = Icons.Default.FastForward,
                            onClick = {
                                val durSec = (player.duration / 1000L).coerceAtLeast(0L).toUInt()
                                if (durSec > 0u) {
                                    onSavePosition(playback.mediaId, playback.episode, durSec, durSec)
                                }
                                edAutoNextRemainingMs = null
                                onSwitchEpisode(nextEpisode)
                            },
                        )
                        SecondaryButton(
                            label = "Отмена",
                            onClick = {
                                edAutoNextCancelled = true
                                edAutoNextRemainingMs = null
                                hudTick++
                            },
                        )
                    }
                }
            } else if (inEnding && playback.endingEndSec != null) {
                val edEndSec = playback.endingEndSec.toLong()
                val nearEnd = durMs > 0L && (edEndSec * 1000L + 20_000L >= durMs) && nextEpisode != null
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.displayCutout))
                        .padding(end = Space.MD.dp, bottom = if (hudVisible) 130.dp else 28.dp),
                ) {
                    PrimaryButton(
                        label = if (nearEnd && nextEpisode != null) {
                            "Серия ${nextEpisode.number} →"
                        } else {
                            "Пропустить ED → ${formatClock(edEndSec)}"
                        },
                        icon = Icons.Default.FastForward,
                        onClick = {
                            if (nearEnd && nextEpisode != null) {
                                onSwitchEpisode(nextEpisode)
                            } else {
                                player.seekTo(edEndSec * 1000L)
                            }
                            hudTick++
                        },
                    )
                }
            }
        }

        // Controls HUD overlay
        val controlsVisible = shouldShowPlayerControls(hudVisible, inPictureInPicture)
        fun hudClick(action: () -> Unit): () -> Unit = {
            if (controlsVisible) action()
        }
        AnimatedVisibility(
            visible = controlsVisible,
            enter = fadeIn(),
            exit = fadeOut(),
            modifier = Modifier.fillMaxSize(),
        ) {
            Box(Modifier.fillMaxSize()) {
                // Top scrim & bar
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .align(Alignment.TopCenter)
                        .background(
                            Brush.verticalGradient(listOf(Color.Black.copy(alpha = 0.78f), Color.Transparent)),
                        )
                        .pointerInput(controlsVisible) {
                            if (controlsVisible) {
                                detectTapGestures { hudTick++ }
                            }
                        }
                        .windowInsetsPadding(WindowInsets.statusBars.union(WindowInsets.displayCutout))
                        .padding(horizontal = Space.SM.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    IconAction(
                        icon = Icons.AutoMirrored.Filled.ArrowBack,
                        contentDescription = "Закрыть плеер",
                        onClick = hudClick(onClose),
                        tint = Color.White,
                    )
                    IconAction(
                        icon = Icons.Default.KeyboardArrowDown,
                        contentDescription = "Свернуть в мини-плеер",
                        onClick = hudClick(onMinimize),
                        tint = Color.White,
                    )
                    Column(Modifier.weight(1f)) {
                        Text(
                            playback.title,
                            style = AniType.bodyStrong,
                            color = Color.White,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        if (playback.isOffline) {
                            TagPill("Офлайн", color = pal.green)
                        }
                        val opEnd = playback.openingEndSec
                        val opStart = playback.openingStartSec
                        if (opStart != null && opEnd != null && opEnd > opStart) {
                            Text(
                                text = "OP ${formatClock(opStart.toLong())}–${formatClock(opEnd.toLong())}",
                                style = AniType.finePrint,
                                color = pal.gold,
                                modifier = Modifier
                                    .clickable(onClick = hudClick {
                                        player.seekTo(opEnd.toLong() * 1000L)
                                        hudTick++
                                    }),
                            )
                        }
                    }
                    // Upscale pill
                    val upscaleActive = normalizedUpscale != FfiPlayerUpscaleMode.OFF
                    Text(
                        text = upscaleModeShortLabel(normalizedUpscale),
                        style = AniType.captionStrong,
                        color = if (upscaleActive) pal.onAccent else Color.White,
                        modifier = Modifier
                            .clip(RoundedCornerShape(50))
                            .background(if (upscaleActive) pal.accent else Color.White.copy(alpha = 0.16f))
                            .clickable(onClick = hudClick {
                                showUpscaleSheet = true
                                hudTick++
                            })
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                    // Speed pill
                    val curSpeedLabel = SpeedOptions.firstOrNull { it.first == speed }?.second ?: "${speed}×"
                    Text(
                        text = curSpeedLabel,
                        style = AniType.captionStrong,
                        color = Color.White,
                        modifier = Modifier
                            .clip(RoundedCornerShape(50))
                            .background(Color.White.copy(alpha = 0.16f))
                            .clickable(onClick = hudClick {
                                val nextIdx = (SpeedOptions.indexOfFirst { it.first == speed } + 1) % SpeedOptions.size
                                val nextSpd = SpeedOptions[nextIdx].first
                                speed = nextSpd
                                player.setPlaybackSpeed(nextSpd)
                                hudTick++
                            })
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                    IconAction(
                        icon = Icons.Default.Audiotrack,
                        contentDescription = "Дорожки",
                        onClick = hudClick { showTrackSheet = true },
                        tint = Color.White,
                    )
                    if (playback.episodes.size > 1) {
                        IconAction(
                            icon = Icons.Default.Layers,
                            contentDescription = "Серии",
                            onClick = hudClick { showEpisodesSheet = true },
                            tint = Color.White,
                        )
                    }
                    IconAction(
                        icon = Icons.Default.PictureInPictureAlt,
                        contentDescription = "Картинка в картинке",
                        onClick = hudClick {
                            hudVisible = false
                            showTrackSheet = false
                            showEpisodesSheet = false
                            showUpscaleSheet = false
                            onEnterPictureInPicture()
                        },
                        tint = Color.White,
                    )
                }

                // Bottom scrubber + transport bar
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .align(Alignment.BottomCenter)
                        .background(
                            Brush.verticalGradient(listOf(Color.Transparent, Color.Black.copy(alpha = 0.84f))),
                        )
                        .pointerInput(controlsVisible) {
                            if (controlsVisible) {
                                detectTapGestures { hudTick++ }
                            }
                        }
                        .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.displayCutout))
                        .padding(horizontal = Space.MD.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    val liveFrac = if (durMs > 0) (posMs.toFloat() / durMs.toFloat()).coerceIn(0f, 1f) else 0f
                    val sliderVal = if (draggingSeek) dragFraction else liveFrac
                    val shownSec = if (draggingSeek && durMs > 0) {
                        ((dragFraction * durMs).toLong() / 1000L)
                    } else {
                        posMs / 1000L
                    }

                    val opRange = remember(playback.openingStartSec, playback.openingEndSec, durMs) {
                        computeOpeningSegmentRange(playback.openingStartSec, playback.openingEndSec, durMs)
                    }
                    val edRange = remember(playback.endingStartSec, playback.endingEndSec, durMs) {
                        computeOpeningSegmentRange(playback.endingStartSec, playback.endingEndSec, durMs)
                    }
                    Box(
                        modifier = Modifier.fillMaxWidth(),
                        contentAlignment = Alignment.Center,
                    ) {
                        Slider(
                            value = sliderVal,
                            enabled = controlsVisible,
                            onValueChange = { f ->
                                draggingSeek = true
                                dragFraction = f
                                hudTick++
                            },
                            onValueChangeFinished = {
                                if (durMs > 0) {
                                    player.seekTo((dragFraction * durMs).toLong())
                                }
                                draggingSeek = false
                                hudTick++
                            },
                            colors = SliderDefaults.colors(
                                thumbColor = Color.White,
                                activeTrackColor = pal.accent,
                                inactiveTrackColor = Color.White.copy(alpha = 0.25f),
                            ),
                            modifier = Modifier.fillMaxWidth(),
                        )
                        if (opRange != null || edRange != null) {
                            Canvas(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 10.dp)
                                    .height(4.dp),
                            ) {
                                if (opRange != null) {
                                    val left = size.width * opRange.first
                                    val width = (size.width * (opRange.second - opRange.first)).coerceAtLeast(3.dp.toPx())
                                    drawRoundRect(
                                        color = pal.gold.copy(alpha = 0.85f),
                                        topLeft = Offset(left, 0f),
                                        size = Size(width, size.height),
                                        cornerRadius = CornerRadius(size.height / 2f, size.height / 2f),
                                    )
                                }
                                if (edRange != null) {
                                    val left = size.width * edRange.first
                                    val width = (size.width * (edRange.second - edRange.first)).coerceAtLeast(3.dp.toPx())
                                    drawRoundRect(
                                        color = pal.green.copy(alpha = 0.78f),
                                        topLeft = Offset(left, 0f),
                                        size = Size(width, size.height),
                                        cornerRadius = CornerRadius(size.height / 2f, size.height / 2f),
                                    )
                                }
                            }
                        }
                    }

                    BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
                        val rotateButton: @Composable () -> Unit = {
                            IconAction(
                                icon = Icons.Default.ScreenRotation,
                                contentDescription = if (forcePortrait) "Повернуть горизонтально" else "Повернуть вертикально",
                                onClick = hudClick {
                                    forcePortrait = !forcePortrait
                                    hudTick++
                                },
                                tint = Color.White,
                            )
                        }
                        val transportControls: @Composable () -> Unit = {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                if (prevEpisode != null) {
                                    IconAction(
                                        icon = Icons.Default.SkipPrevious,
                                        contentDescription = "Предыдущая серия",
                                        onClick = hudClick { onSwitchEpisode(prevEpisode) },
                                        tint = Color.White,
                                    )
                                }
                                IconAction(
                                    icon = Icons.Default.FastRewind,
                                    contentDescription = "-10 сек",
                                    onClick = hudClick {
                                        val targetMs = computeSeekTargetMs(
                                            currentPosMs = player.currentPosition,
                                            deltaMs = -10_000L,
                                            durationMs = player.duration,
                                        )
                                        player.seekTo(targetMs)
                                        hudTick++
                                    },
                                    tint = Color.White,
                                )
                                IconAction(
                                    icon = if (isPlaying) Icons.Default.Pause else Icons.Default.PlayArrow,
                                    contentDescription = if (isPlaying) "Пауза" else "Играть",
                                    onClick = hudClick {
                                        if (player.isPlaying) player.pause() else player.play()
                                        hudTick++
                                    },
                                    tint = Color.Black,
                                    background = Color.White,
                                    modifier = Modifier.size(48.dp),
                                )
                                IconAction(
                                    icon = Icons.Default.FastForward,
                                    contentDescription = "+10 сек",
                                    onClick = hudClick {
                                        val targetMs = computeSeekTargetMs(
                                            currentPosMs = player.currentPosition,
                                            deltaMs = 10_000L,
                                            durationMs = player.duration,
                                        )
                                        player.seekTo(targetMs)
                                        hudTick++
                                    },
                                    tint = Color.White,
                                )
                                if (nextEpisode != null) {
                                    IconAction(
                                        icon = Icons.Default.SkipNext,
                                        contentDescription = "Следующая серия",
                                        onClick = hudClick { onSwitchEpisode(nextEpisode) },
                                        tint = Color.White,
                                    )
                                }
                            }
                        }

                        if (maxWidth >= 520.dp) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = "${formatClock(shownSec)} / ${formatClock(durMs / 1000L)}",
                                    style = AniType.caption,
                                    color = Color.White.copy(alpha = 0.9f),
                                )
                                transportControls()
                                rotateButton()
                            }
                        } else {
                            Column(
                                modifier = Modifier.fillMaxWidth(),
                                verticalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(
                                        text = "${formatClock(shownSec)} / ${formatClock(durMs / 1000L)}",
                                        style = AniType.caption,
                                        color = Color.White.copy(alpha = 0.9f),
                                    )
                                    rotateButton()
                                }
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.Center,
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    transportControls()
                                }
                            }
                        }
                    }
                }
            }
        }
        }
    }

    if (!inPictureInPicture && showTrackSheet) {
        val groups = player.currentTracks.groups
            .filter { it.type == C.TRACK_TYPE_AUDIO || it.type == C.TRACK_TYPE_TEXT }
        val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
        ModalBottomSheet(
            onDismissRequest = { showTrackSheet = false },
            sheetState = sheetState,
            containerColor = pal.surfaceCard,
            contentColor = pal.ink,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = Space.MD.dp)
                    .padding(bottom = Space.LG.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text("Аудио и субтитры", style = AniType.displayMd, color = pal.ink)
                if (groups.isEmpty()) {
                    Text("Дополнительные дорожки не найдены", style = AniType.body, color = pal.inkMuted)
                } else {
                    groups.forEachIndexed { idx, group ->
                        val kind = if (group.type == C.TRACK_TYPE_AUDIO) "Аудио" else "Субтитры"
                        val fmt = group.getTrackFormat(0)
                        val lang = fmt.label ?: fmt.language ?: "#${idx + 1}"
                        SecondaryButton(
                            label = "$kind: $lang",
                            onClick = {
                                player.trackSelectionParameters = player.trackSelectionParameters
                                    .buildUpon()
                                    .setOverrideForType(TrackSelectionOverride(group.mediaTrackGroup, 0))
                                    .build()
                                showTrackSheet = false
                            },
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
            }
        }
    }

    if (!inPictureInPicture && showUpscaleSheet) {
        val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
        ModalBottomSheet(
            onDismissRequest = { showUpscaleSheet = false },
            sheetState = sheetState,
            containerColor = pal.surfaceCard,
            contentColor = pal.ink,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = Space.MD.dp)
                    .padding(bottom = Space.LG.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text("Апскейлинг видео (GPU)", style = AniType.displayMd, color = pal.ink)
                AndroidUpscaleModes.forEach { mode ->
                    val selected = normalizedUpscale == mode
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 48.dp)
                            .clip(RoundedCornerShape(Radius.MD.dp))
                            .background(if (selected) pal.accent.copy(alpha = 0.16f) else pal.surfacePearl)
                            .clickable {
                                showUpscaleSheet = false
                                onChangeUpscaleMode(mode)
                                seekFlashText = "Апскейл: ${upscaleModeLabel(mode)}"
                                hudTick++
                            }
                            .padding(horizontal = 14.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        Text(
                            text = if (selected) "${upscaleModeLabel(mode)} ✓" else upscaleModeLabel(mode),
                            style = AniType.bodyStrong,
                            color = if (selected) pal.accent else pal.ink,
                        )
                        Text(
                            text = upscaleModeDescription(mode),
                            style = AniType.caption,
                            color = pal.inkMuted,
                        )
                    }
                }
            }
        }
    }

    if (!inPictureInPicture && showEpisodesSheet) {
        val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
        ModalBottomSheet(
            onDismissRequest = { showEpisodesSheet = false },
            sheetState = sheetState,
            containerColor = pal.surfaceCard,
            contentColor = pal.ink,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 460.dp)
                    .padding(horizontal = Space.MD.dp)
                    .padding(bottom = Space.LG.dp),
                verticalArrangement = Arrangement.spacedBy(Space.SM.dp),
            ) {
                Text("Серии", style = AniType.displayMd, color = pal.ink)
                LazyColumn(
                    contentPadding = PaddingValues(vertical = 4.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    items(playback.episodes, key = { it.number.toInt() }) { ep ->
                        val cur = ep.number == playback.episode
                        AniChip(
                            label = buildString {
                                append("Серия ${ep.number}")
                                if (ep.watched) append(" ✓")
                            },
                            selected = cur,
                            onClick = {
                                showEpisodesSheet = false
                                if (!cur) onSwitchEpisode(ep)
                            },
                            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                        )
                    }
                    if (playback.related.isNotEmpty()) {
                        item(key = "player_related_hdr") {
                            Spacer(Modifier.height(Space.SM.dp))
                            Text(
                                "Связанные тайтлы",
                                style = AniType.captionStrong,
                                color = pal.inkMuted,
                            )
                        }
                        items(playback.related.take(6), key = { "prel_${it.id}" }) { rel ->
                            val relTitle = pickTitle(preferRussianTitles, rel.title, rel.russianTitle)
                            AniChip(
                                label = "${relationLabel(rel.relationType)}: $relTitle",
                                selected = false,
                                onClick = {
                                    showEpisodesSheet = false
                                    onOpenRelated(rel.id, rel.malId, relTitle)
                                },
                                modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}
