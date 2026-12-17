package dev.aniwatch

import android.app.PictureInPictureParams
import android.os.Bundle
import android.util.Rational
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import dev.aniwatch.core.AniwatchViewModel
import dev.aniwatch.core.activeCount
import dev.aniwatch.ui.components.AniBottomBar
import dev.aniwatch.ui.components.AppTab
import dev.aniwatch.ui.components.NowPlayingBar
import dev.aniwatch.ui.components.isImeOpen
import dev.aniwatch.ui.player.Media3PlayerSlot
import dev.aniwatch.ui.player.PlayerUiController
import dev.aniwatch.ui.screens.CalendarScreen
import dev.aniwatch.ui.screens.CatalogScreen
import dev.aniwatch.ui.screens.DetailScreen
import dev.aniwatch.ui.screens.HomeScreen
import dev.aniwatch.ui.screens.LibraryScreen
import dev.aniwatch.ui.screens.SettingsScreen
import dev.aniwatch.ui.theme.AniwatchTheme
import dev.aniwatch.ui.theme.LocalPalette
import dev.aniwatch.ui.theme.SystemBarScrims
import dev.aniwatch.ui.theme.SystemBarsController
import uniffi.aniwatch_ffi.FfiVideoQuality
import uniffi.aniwatch_ffi.FfiWatchStatus

private const val ROUTE_DETAIL = "detail"

class MainActivity : ComponentActivity() {
    private val viewModel: AniwatchViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        setContent {
            val state by viewModel.uiState.collectAsState()
            val navController = rememberNavController()
            val snackbarHostState = remember { SnackbarHostState() }
            val systemBars = remember { SystemBarsController() }
            val playerController = remember { PlayerUiController() }
            var requestCatalogSearchFocus by remember { mutableStateOf(false) }

            LaunchedEffect(state.errorMessage) {
                val msg = state.errorMessage
                if (!msg.isNullOrBlank()) {
                    snackbarHostState.showSnackbar(msg)
                    viewModel.clearError()
                }
            }
            LaunchedEffect(state.infoMessage) {
                val msg = state.infoMessage
                if (!msg.isNullOrBlank()) {
                    snackbarHostState.showSnackbar(msg)
                    viewModel.clearInfo()
                }
            }

            AniwatchTheme(skin = state.settings.themeSkin, systemBars = systemBars) {
                val pal = LocalPalette.current
                val backStack by navController.currentBackStackEntryAsState()
                val currentRoute = backStack?.destination?.route
                val onMainTab = currentRoute != ROUTE_DETAIL
                val imeOpen = isImeOpen()
                val playback = state.activePlayback
                val showFullPlayer = playback != null && !state.playbackMinimized

                fun navigateTab(tab: AppTab) {
                    navController.navigate(tab.route) {
                        popUpTo(AppTab.Home.route) { saveState = true }
                        launchSingleTop = true
                        restoreState = true
                    }
                }

                fun openDetail(mediaId: UInt, malId: UInt?, title: String) {
                    viewModel.openMedia(mediaId, malId, title)
                    if (currentRoute != ROUTE_DETAIL) {
                        navController.navigate(ROUTE_DETAIL)
                    }
                }

                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .background(pal.canvas),
                ) {
                    Column(modifier = Modifier.fillMaxSize()) {
                        Box(modifier = Modifier.weight(1f)) {
                            NavHost(
                                navController = navController,
                                startDestination = AppTab.Home.route,
                                modifier = Modifier.fillMaxSize(),
                            ) {
                                composable(AppTab.Home.route) {
                                    HomeScreen(
                                        state = state,
                                        onRefresh = viewModel::refreshHome,
                                        onEnsureSpotlight = viewModel::ensureSpotlightLoaded,
                                        onLoadFeedMore = viewModel::loadHomeFeedPage,
                                        onReportViewport = viewModel::reportViewport,
                                        resolveImage = viewModel::resolveLocalImage,
                                        onOpenMedia = ::openDetail,
                                        onQuickSortCatalog = { sort ->
                                            viewModel.applyQuickCatalogSort(sort)
                                            navigateTab(AppTab.Catalog)
                                        },
                                        onQuickSearch = {
                                            requestCatalogSearchFocus = true
                                            navigateTab(AppTab.Catalog)
                                        },
                                    )
                                }
                                composable(AppTab.Catalog.route) {
                                    CatalogScreen(
                                        state = state,
                                        requestSearchFocus = requestCatalogSearchFocus,
                                        onSearchFocusConsumed = { requestCatalogSearchFocus = false },
                                        onQueryChange = viewModel::setSearchQuery,
                                        onUpdateFilters = viewModel::updateCatalogFilters,
                                        onResetFilters = viewModel::resetCatalogFilters,
                                        onLoadNextPage = viewModel::loadNextCatalogPage,
                                        onReportViewport = viewModel::reportViewport,
                                        resolveImage = viewModel::resolveLocalImage,
                                        onOpenMedia = { card -> openDetail(card.id, card.malId, card.title) },
                                    )
                                }
                                composable(AppTab.Library.route) {
                                    LibraryScreen(
                                        state = state,
                                        resolveImage = viewModel::resolveLocalImage,
                                        onIncrementProgress = { item ->
                                            val nextEp = (item.progress.toInt() + 1).toUShort()
                                            val nextStatus = if (item.episodes != null && nextEp >= item.episodes!!) {
                                                FfiWatchStatus.COMPLETED
                                            } else {
                                                item.status
                                            }
                                            viewModel.setWatchStatus(item.mediaId, nextStatus, nextEp)
                                        },
                                        onDeleteCollection = viewModel::deleteCollection,
                                        onOpenMedia = ::openDetail,
                                        onPlayOffline = viewModel::playOfflineDownload,
                                        onCancelDownload = viewModel::cancelDownload,
                                        onRetryDownload = viewModel::retryDownload,
                                        onDeleteDownload = viewModel::deleteDownload,
                                    )
                                }
                                composable(AppTab.Calendar.route) {
                                    CalendarScreen(
                                        state = state,
                                        resolveImage = viewModel::resolveLocalImage,
                                        onRefresh = viewModel::loadAiringSchedule,
                                        onOpenMedia = { id, title -> openDetail(id, null, title) },
                                    )
                                }
                                composable(AppTab.Settings.route) {
                                    SettingsScreen(
                                        state = state,
                                        onUpdateSettings = viewModel::updateSettings,
                                        onClearCache = viewModel::clearCache,
                                        onSyncDataset = viewModel::syncDataset,
                                        onUpdateProxy = viewModel::updateProxy,
                                        onTestProxy = viewModel::testProxy,
                                        onResetBreaker = viewModel::resetAnilistCircuitBreaker,
                                        onConnectAniList = viewModel::connectAniList,
                                        onConnectShikimori = viewModel::connectShikimori,
                                        onSyncAccount = viewModel::syncAccount,
                                        onDisconnectAccount = viewModel::disconnectAccount,
                                    )
                                }
                                composable(ROUTE_DETAIL) {
                                    DetailScreen(
                                        state = state,
                                        resolveImage = viewModel::resolveLocalImage,
                                        onBack = { navController.popBackStack() },
                                        onOpenRelated = ::openDetail,
                                        onOpenGenre = { genre ->
                                            viewModel.applyQuickCatalogGenre(genre)
                                            navController.popBackStack(AppTab.Home.route, false)
                                            navigateTab(AppTab.Catalog)
                                        },
                                        onOpenStudio = { studio ->
                                            viewModel.setSearchQuery(studio, immediate = true)
                                            navController.popBackStack(AppTab.Home.route, false)
                                            navigateTab(AppTab.Catalog)
                                        },
                                        onSetStatus = viewModel::setWatchStatus,
                                        onDeleteCollection = viewModel::deleteCollection,
                                        onSelectTranslation = viewModel::selectTranslation,
                                        onChangePreferredQuality = { q ->
                                            val qNum: UShort = when (q) {
                                                FfiVideoQuality.Q480 -> 480u
                                                FfiVideoQuality.Q720 -> 720u
                                                FfiVideoQuality.Q1080 -> 1080u
                                            }
                                            if (state.settings.preferredQuality != qNum) {
                                                viewModel.updateSettings(state.settings.copy(preferredQuality = qNum))
                                            }
                                        },
                                        onPlayEpisode = viewModel::playEpisode,
                                        onDownloadEpisode = viewModel::downloadEpisode,
                                        onDownloadSeason = viewModel::downloadSeason,
                                        onCancelDownload = viewModel::cancelDownload,
                                        onDeleteDownload = viewModel::deleteDownload,
                                        onPlayTheme = viewModel::playThemeUrl,
                                        onToggleCommentsOrder = viewModel::toggleCommentsOrder,
                                        onLoadMoreComments = viewModel::loadMoreComments,
                                        onRetryComments = viewModel::retryComments,
                                    )
                                }
                            }
                        }

                        if (playback != null && state.playbackMinimized && !imeOpen) {
                            NowPlayingBar(
                                title = playback.title,
                                isPlaying = state.playbackHud.isPlaying,
                                positionSec = state.playbackHud.positionSec,
                                durationSec = state.playbackHud.durationSec,
                                onTogglePause = { playerController.togglePlayPause() },
                                onExpand = viewModel::expandPlayback,
                                onClose = viewModel::closePlayback,
                            )
                        }

                        if (onMainTab) {
                            AniBottomBar(
                                currentRoute = currentRoute,
                                activeDownloads = state.downloads.activeCount(),
                                onSelect = ::navigateTab,
                            )
                        }
                    }

                    if (playback != null) {
                        Media3PlayerSlot(
                            playback = playback,
                            minimized = state.playbackMinimized,
                            autoSkipOpening = state.settings.autoSkipOpening,
                            autoNextEpisode = state.settings.autoNextEpisode,
                            upscaleMode = state.settings.playerUpscale,
                            controller = playerController,
                            onChangeUpscaleMode = { mode ->
                                if (state.settings.playerUpscale != mode) {
                                    viewModel.updateSettings(state.settings.copy(playerUpscale = mode))
                                }
                            },
                            onUpdateHud = viewModel::updatePlaybackHud,
                            onSavePosition = viewModel::saveWatchPosition,
                            onSwitchEpisode = viewModel::switchPlaybackEpisode,
                            onMinimize = viewModel::minimizePlayback,
                            onClose = viewModel::closePlayback,
                        )
                    }

                    SnackbarHost(
                        hostState = snackbarHostState,
                        modifier = Modifier
                            .align(Alignment.BottomCenter)
                            .imePadding()
                            .windowInsetsPadding(WindowInsets.navigationBars)
                            .padding(bottom = if (onMainTab && !imeOpen) 72.dp else 12.dp),
                    )

                    if (!showFullPlayer) {
                        SystemBarScrims(
                            palette = pal,
                            controller = systemBars,
                            bottomColor = if (onMainTab && !imeOpen) pal.surfaceCard.copy(alpha = 0.96f) else pal.canvas,
                        )
                    }
                }
            }
        }
    }

    override fun onUserLeaveHint() {
        super.onUserLeaveHint()
        val st = viewModel.uiState.value
        if (st.activePlayback != null && !st.playbackMinimized) {
            enterPictureInPictureMode(
                PictureInPictureParams.Builder()
                    .setAspectRatio(Rational(16, 9))
                    .build(),
            )
        }
    }
}
