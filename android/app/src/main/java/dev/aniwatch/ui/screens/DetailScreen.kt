package dev.aniwatch.ui.screens

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.DeleteOutline
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Share
import androidx.compose.material.icons.filled.Remove
import androidx.compose.material.icons.filled.SwapVert
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aniwatch.core.AniwatchUiState
import dev.aniwatch.ui.components.AniChip
import dev.aniwatch.ui.components.AniSearchField
import dev.aniwatch.ui.components.AppCard
import dev.aniwatch.ui.components.EmptyState
import dev.aniwatch.ui.components.HairlineDivider
import dev.aniwatch.ui.components.IconAction
import dev.aniwatch.ui.components.LoadingBox
import dev.aniwatch.ui.components.LocalBlobImage
import dev.aniwatch.ui.components.PrimaryButton
import dev.aniwatch.ui.components.SecondaryButton
import dev.aniwatch.ui.components.SegmentedControl
import dev.aniwatch.ui.components.TagPill
import dev.aniwatch.ui.components.syntheticMediaId
import dev.aniwatch.ui.theme.AniType
import dev.aniwatch.ui.theme.HeroStatusBarEffect
import dev.aniwatch.ui.theme.LocalPalette
import dev.aniwatch.ui.theme.Radius
import dev.aniwatch.ui.theme.Space
import dev.aniwatch.ui.util.formatRelativeTime
import dev.aniwatch.ui.util.genreLabelRu
import dev.aniwatch.ui.util.pickTitle
import dev.aniwatch.ui.util.relationLabel
import dev.aniwatch.ui.util.scoreText
import dev.aniwatch.ui.util.seasonLabel
import dev.aniwatch.ui.util.watchStatusLabel
import uniffi.aniwatch_ffi.FfiComment
import uniffi.aniwatch_ffi.FfiDownloadStatus
import uniffi.aniwatch_ffi.FfiEpisodeRow
import uniffi.aniwatch_ffi.FfiImageVariant
import uniffi.aniwatch_ffi.FfiMediaDetail
import uniffi.aniwatch_ffi.FfiTranslationOption
import uniffi.aniwatch_ffi.FfiVideoQuality
import uniffi.aniwatch_ffi.FfiVideoSourceKind
import uniffi.aniwatch_ffi.FfiWatchStatus

private const val EPISODE_BLOCK_SIZE = 50
private val AllWatchStatuses = listOf(
    FfiWatchStatus.WATCHING,
    FfiWatchStatus.PLANNING,
    FfiWatchStatus.COMPLETED,
    FfiWatchStatus.REPEATING,
    FfiWatchStatus.PAUSED,
    FfiWatchStatus.DROPPED,
)
private val QualityOptions = listOf(
    FfiVideoQuality.Q1080 to "1080p",
    FfiVideoQuality.Q720 to "720p",
    FfiVideoQuality.Q480 to "480p",
)

@OptIn(ExperimentalLayoutApi::class, ExperimentalMaterial3Api::class)
@Composable
fun DetailScreen(
    state: AniwatchUiState,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onBack: () -> Unit,
    onOpenRelated: (UInt, UInt?, String) -> Unit,
    onOpenGenre: (String) -> Unit,
    onOpenStudio: (String) -> Unit,
    onSetStatus: (UInt, FfiWatchStatus, UShort) -> Unit,
    onDeleteCollection: (UInt) -> Unit,
    onSetScore: (UInt, UByte?) -> Unit = { _, _ -> },
    onToggleEpisodeWatched: (UInt, UShort, Boolean, UInt) -> Unit = { _, _, _, _ -> },
    onSelectTranslation: (UInt, FfiVideoSourceKind, String) -> Unit,
    onChangePreferredQuality: (FfiVideoQuality) -> Unit,
    onPlayEpisode: (UInt, String, FfiTranslationOption, FfiEpisodeRow, FfiVideoQuality, List<FfiEpisodeRow>) -> Unit,
    onDownloadEpisode: (FfiMediaDetail, FfiTranslationOption, FfiEpisodeRow, FfiVideoQuality) -> Unit,
    onDownloadSeason: (FfiMediaDetail, FfiTranslationOption, List<FfiEpisodeRow>, FfiVideoQuality) -> Unit,
    onCancelDownload: (UInt, UShort) -> Unit,
    onDeleteDownload: (UInt, UShort) -> Unit,
    onPlayTheme: (UInt, String, String) -> Unit,
    onToggleCommentsOrder: () -> Unit,
    onLoadMoreComments: () -> Unit,
    onRetryComments: () -> Unit,
    onRetryDetail: () -> Unit,
    onRetrySources: () -> Unit,
    onShare: (UInt, UInt?, String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    val detail = state.selectedDetail

    if (detail == null) {
        HeroStatusBarEffect(active = false)
        Box(
            modifier = modifier
                .fillMaxSize()
                .background(pal.canvas)
                .windowInsetsPadding(WindowInsets.statusBars)
                .padding(Space.MD.dp),
        ) {
            IconAction(
                icon = Icons.AutoMirrored.Filled.ArrowBack,
                contentDescription = "Назад",
                onClick = onBack,
                background = pal.surfacePearl,
            )
            if (state.detailLoading) {
                LoadingBox(
                    label = "Загрузка тайтла…",
                    modifier = Modifier.align(Alignment.Center),
                )
            } else {
                Column(
                    modifier = Modifier
                        .align(Alignment.Center)
                        .fillMaxWidth(),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(Space.SM.dp),
                ) {
                    EmptyState(
                        title = "Не удалось загрузить тайтл",
                        subtitle = "Проверьте подключение или отключите VPN и попробуйте снова.",
                    )
                    PrimaryButton(
                        label = "Повторить",
                        icon = Icons.Default.Refresh,
                        onClick = onRetryDetail,
                    )
                }
            }
        }
        return
    }

    val mediaId = detail.card.id
    val title = pickTitle(state.settings.preferRussianTitles, detail.card.title, detail.russianTitle)
    val subtitle = if (state.settings.preferRussianTitles && !detail.russianTitle.isNullOrBlank()) {
        detail.card.title
    } else {
        detail.nativeTitle
    }
    val cleanedDescription = remember(detail.synopsis) { stripHtmlTags(detail.synopsis) }
    var descriptionExpanded by remember(mediaId) { mutableStateOf(false) }

    val collectionItem = remember(state.collection, mediaId) {
        state.collection.firstOrNull { it.mediaId == mediaId }
    }
    val continueTarget = remember(state.episodes, collectionItem?.progress) {
        resolveContinueTarget(state.episodes, collectionItem?.progress ?: 0u)
    }
    val listState = rememberLazyListState()
    val heroAtTop by remember {
        derivedStateOf { listState.firstVisibleItemIndex == 0 }
    }
    HeroStatusBarEffect(active = heroAtTop)

    var statusSheetOpen by remember { mutableStateOf(false) }
    var translationSheetOpen by remember { mutableStateOf(false) }
    var qualityMenuOpen by remember(mediaId) { mutableStateOf(false) }

    // Video sources & episodes state
    var selectedSource by remember(mediaId) { mutableStateOf(FfiVideoSourceKind.ANILIBERTY) }
    var selectedTranslation by remember(mediaId) { mutableStateOf<FfiTranslationOption?>(null) }
    LaunchedEffect(state.translations, state.selectedTranslationPref) {
        val pref = state.selectedTranslationPref
        val matched = if (pref != null) {
            state.translations.firstOrNull { it.kind == pref.source && it.id == pref.translationId }
        } else {
            null
        }
        val currentValid = selectedTranslation?.let { cur ->
            state.translations.any { it.kind == cur.kind && it.id == cur.id }
        } == true
        val chosen = matched ?: (if (currentValid) selectedTranslation else state.translations.firstOrNull())
        if (chosen != null) {
            selectedSource = chosen.kind
            selectedTranslation = chosen
        }
    }

    var selectedQuality by remember(state.settings.preferredQuality) {
        mutableStateOf(
            when (state.settings.preferredQuality.toInt()) {
                480 -> FfiVideoQuality.Q480
                720 -> FfiVideoQuality.Q720
                else -> FfiVideoQuality.Q1080
            },
        )
    }

    var epQuery by remember(mediaId) { mutableStateOf("") }
    var epReverse by remember(mediaId) { mutableStateOf(false) }
    var hideFillers by remember(mediaId, state.hideFillersDefault) { mutableStateOf(state.hideFillersDefault) }
    var epBlock by remember(mediaId) { mutableIntStateOf(0) }
    var userPickedBlock by remember(mediaId) { mutableStateOf(false) }

    val downloadsByEp = remember(state.downloads, mediaId) {
        state.downloads.filter { it.mediaId == mediaId }.associateBy { it.episode }
    }

    val orderedEpisodes = remember(state.episodes, epReverse) {
        if (epReverse) state.episodes.asReversed() else state.episodes
    }
    val hasFillerFlags = state.episodeFlags.isNotEmpty()
    val filteredEpisodes = remember(orderedEpisodes, epQuery, hideFillers, state.episodeFlags) {
        val q = epQuery.trim().lowercase()
        orderedEpisodes.filter { ep ->
            if (hideFillers && hasFillerFlags) {
                val f = state.episodeFlags[ep.number]
                if (f != null && (f.filler || f.recap)) return@filter false
            }
            if (q.isEmpty()) true else ep.number.toString().contains(q) || ep.title.lowercase().contains(q)
        }
    }
    val blocksCount = remember(filteredEpisodes, epQuery) {
        if (epQuery.isBlank() && filteredEpisodes.size > EPISODE_BLOCK_SIZE) {
            (filteredEpisodes.size + EPISODE_BLOCK_SIZE - 1) / EPISODE_BLOCK_SIZE
        } else {
            1
        }
    }
    val targetEpNum = continueTarget?.first?.number
    LaunchedEffect(mediaId, selectedTranslation?.kind, selectedTranslation?.id, filteredEpisodes.size, targetEpNum) {
        if (!userPickedBlock && epQuery.isBlank() && blocksCount > 1 && targetEpNum != null) {
            val targetIdx = filteredEpisodes.indexOfFirst { it.number == targetEpNum }
            if (targetIdx >= 0) {
                epBlock = targetIdx / EPISODE_BLOCK_SIZE
            }
        }
    }
    val safeBlock = epBlock.coerceIn(0, (blocksCount - 1).coerceAtLeast(0))
    val visibleEpisodes = remember(filteredEpisodes, safeBlock, blocksCount) {
        if (blocksCount <= 1) {
            filteredEpisodes
        } else {
            val from = safeBlock * EPISODE_BLOCK_SIZE
            val to = (from + EPISODE_BLOCK_SIZE).coerceAtMost(filteredEpisodes.size)
            filteredEpisodes.subList(from, to)
        }
    }

    // Comments UI toggles
    var expandedComments by remember(mediaId) { mutableStateOf(setOf<ULong>()) }
    var revealedSpoilers by remember(mediaId) { mutableStateOf(setOf<ULong>()) }
    val nowSec = remember(state.comments.size) { System.currentTimeMillis() / 1000L }

    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current

    LazyColumn(
        state = listState,
        modifier = modifier
            .fillMaxSize()
            .background(pal.canvas)
            .imePadding(),
        contentPadding = PaddingValues(bottom = 110.dp),
        verticalArrangement = Arrangement.spacedBy(Space.MD.dp),
    ) {
        // 1. Hero Banner + Poster + Primary CTAs
        item(key = "detail_hero") {
            DetailHeroSection(
                detail = detail,
                title = title,
                subtitle = subtitle,
                collectionStatus = collectionItem?.status,
                collectionProgress = collectionItem?.progress ?: 0u,
                collectionScore = collectionItem?.score,
                episodes = state.episodes,
                sourcesLoading = state.sourcesLoading,
                hasTranslations = state.translations.isNotEmpty(),
                selectedTranslation = selectedTranslation,
                imageVariantPaths = state.imageVariantPaths,
                resolveImage = resolveImage,
                onBack = onBack,
                onPlayNext = {
                    val tr = selectedTranslation ?: return@DetailHeroSection
                    val targetEp = resolveContinueTarget(
                        state.episodes,
                        collectionItem?.progress ?: 0u,
                    )?.first ?: return@DetailHeroSection
                    onPlayEpisode(mediaId, title, tr, targetEp, selectedQuality, state.episodes)
                },
                onOpenCollectionSheet = { statusSheetOpen = true },
                onStepProgress = { nextProg ->
                    val status = collectionItem?.status ?: FfiWatchStatus.WATCHING
                    onSetStatus(mediaId, status, nextProg)
                },
                onShare = { onShare(mediaId, detail.card.malId, title) },
            )
        }

        // 2. Overview Card (Genres, Studios, Tags, Synopsis)
        item(key = "detail_overview") {
            DetailOverviewCard(
                detail = detail,
                cleanedDescription = cleanedDescription,
                expanded = descriptionExpanded,
                onToggleExpand = { descriptionExpanded = !descriptionExpanded },
                onOpenGenre = onOpenGenre,
                onOpenStudio = onOpenStudio,
            )
        }

        // 2.5 Quick Related Titles Strip (visible above long episode lists)
        if (detail.related.isNotEmpty()) {
            item(key = "detail_related_quick") {
                val quickOrdered = remember(detail.related) {
                    detail.related.sortedBy { rel ->
                        when (rel.relationType) {
                            "PREQUEL" -> 0
                            "PARENT" -> 1
                            "SEQUEL" -> 2
                            "SIDE_STORY" -> 3
                            "ALTERNATIVE" -> 4
                            "SPIN_OFF" -> 5
                            "COMPILATION" -> 6
                            "SUMMARY" -> 7
                            "ADAPTATION", "SOURCE" -> 8
                            else -> 9
                        }
                    }.take(12)
                }
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        "Связанные тайтлы",
                        style = AniType.captionStrong,
                        color = pal.inkMuted,
                        modifier = Modifier.padding(horizontal = Space.MD.dp),
                    )
                    LazyRow(
                        contentPadding = PaddingValues(horizontal = Space.MD.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        items(quickOrdered, key = { "qrel_${it.id}" }) { rel ->
                            val relTitle = pickTitle(state.settings.preferRussianTitles, rel.title, rel.russianTitle)
                            val shortTitle = if (relTitle.length > 26) relTitle.take(25) + "…" else relTitle
                            AniChip(
                                label = "${relationLabel(rel.relationType)}: $shortTitle",
                                selected = false,
                                onClick = { onOpenRelated(rel.id, rel.malId, relTitle) },
                            )
                        }
                    }
                }
            }
        }

        // 3. Episodes & Video Sources Header
        item(key = "detail_episodes_controls") {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = Space.MD.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text("Серии", style = AniType.displayMd, color = pal.ink)
                        if (state.episodes.isNotEmpty()) {
                            Text(
                                "${visibleEpisodes.size}/${state.episodes.size}",
                                style = AniType.caption,
                                color = pal.inkMuted,
                            )
                        }
                    }
                    if (state.episodes.isNotEmpty() && selectedTranslation != null) {
                        SecondaryButton(
                            label = "Скачать сезон",
                            icon = Icons.Default.Download,
                            onClick = {
                                selectedTranslation?.let { tr ->
                                    onDownloadSeason(detail, tr, state.episodes, selectedQuality)
                                }
                            },
                        )
                    }
                }

                if (state.sourcesLoading && state.translations.isEmpty()) {
                    LoadingBox(label = "Поиск источников и озвучек…")
                } else if (state.translations.isEmpty()) {
                    EmptyState(
                        title = "Источники видео не найдены",
                        subtitle = "Попробуйте позже или настройте прокси в Настройках.",
                        padding = PaddingValues(0.dp),
                    )
                    SecondaryButton(
                        label = "Повторить поиск",
                        icon = Icons.Default.Refresh,
                        onClick = onRetrySources,
                    )
                } else {
                    val hasAlib = state.translations.any { it.kind == FfiVideoSourceKind.ANILIBERTY }
                    val hasKodik = state.translations.any { it.kind == FfiVideoSourceKind.KODIK }
                    if (hasAlib && hasKodik) {
                        SegmentedControl(
                            options = listOf("AniLiberty", "Kodik"),
                            selectedIndex = if (selectedSource == FfiVideoSourceKind.ANILIBERTY) 0 else 1,
                            compact = true,
                            onSelect = { idx ->
                                val nextKind = if (idx == 0) FfiVideoSourceKind.ANILIBERTY else FfiVideoSourceKind.KODIK
                                selectedSource = nextKind
                                state.translations.firstOrNull { it.kind == nextKind }?.let { tr ->
                                    selectedTranslation = tr
                                    onSelectTranslation(mediaId, tr.kind, tr.id)
                                }
                            },
                        )
                    }

                    val sourceTranslations = state.translations.filter { it.kind == selectedSource }
                    val activeTr = selectedTranslation?.takeIf { it.kind == selectedSource }
                        ?: sourceTranslations.firstOrNull()
                    val activeQualityLabel = QualityOptions.firstOrNull { it.first == selectedQuality }?.second ?: "1080p"
                    val selectorShape = RoundedCornerShape(Radius.MD.dp)

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        if (activeTr != null) {
                            Row(
                                modifier = Modifier
                                    .weight(1f)
                                    .heightIn(min = 42.dp)
                                    .clip(selectorShape)
                                    .background(pal.surfacePearl)
                                    .border(BorderStroke(1.dp, pal.hairline), selectorShape)
                                    .let { mod ->
                                        if (sourceTranslations.size > 1) {
                                            mod.clickable { translationSheetOpen = true }
                                        } else {
                                            mod
                                        }
                                    }
                                    .padding(horizontal = 12.dp, vertical = 6.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Text(
                                    text = "${activeTr.title} (${activeTr.episodesCount})",
                                    style = AniType.captionStrong,
                                    color = pal.ink,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f),
                                )
                                if (sourceTranslations.size > 1) {
                                    Icon(
                                        imageVector = Icons.Default.ExpandMore,
                                        contentDescription = "Выбрать озвучку",
                                        tint = pal.inkMuted,
                                        modifier = Modifier.size(18.dp),
                                    )
                                }
                            }
                        }

                        Box {
                            Row(
                                modifier = Modifier
                                    .heightIn(min = 42.dp)
                                    .clip(selectorShape)
                                    .background(pal.surfacePearl)
                                    .border(BorderStroke(1.dp, pal.hairline), selectorShape)
                                    .clickable { qualityMenuOpen = true }
                                    .padding(horizontal = 12.dp, vertical = 6.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Text(
                                    text = activeQualityLabel,
                                    style = AniType.captionStrong,
                                    color = pal.ink,
                                    maxLines = 1,
                                )
                                Icon(
                                    imageVector = Icons.Default.ExpandMore,
                                    contentDescription = "Выбрать качество",
                                    tint = pal.inkMuted,
                                    modifier = Modifier.size(18.dp),
                                )
                            }
                            DropdownMenu(
                                expanded = qualityMenuOpen,
                                onDismissRequest = { qualityMenuOpen = false },
                                containerColor = pal.surfaceCard,
                            ) {
                                QualityOptions.forEach { (q, label) ->
                                    val selected = q == selectedQuality
                                    DropdownMenuItem(
                                        text = {
                                            Text(
                                                text = label,
                                                style = AniType.bodyStrong,
                                                color = if (selected) pal.accent else pal.ink,
                                            )
                                        },
                                        trailingIcon = if (selected) {
                                            { Icon(Icons.Default.Check, null, tint = pal.accent, modifier = Modifier.size(18.dp)) }
                                        } else {
                                            null
                                        },
                                        onClick = {
                                            selectedQuality = q
                                            onChangePreferredQuality(q)
                                            qualityMenuOpen = false
                                        },
                                    )
                                }
                            }
                        }
                    }

                    if (state.episodes.isNotEmpty()) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            AniSearchField(
                                value = epQuery,
                                onValueChange = {
                                    epQuery = it
                                    epBlock = 0
                                },
                                hint = "№ серии…",
                                onSearch = {
                                    focusManager.clearFocus()
                                    keyboard?.hide()
                                },
                                modifier = Modifier.weight(1f),
                            )
                            AniChip(
                                label = if (epReverse) "Новые" else "Старые",
                                selected = epReverse,
                                leading = Icons.Default.SwapVert,
                                onClick = {
                                    epReverse = !epReverse
                                    epBlock = 0
                                },
                            )
                            if (hasFillerFlags) {
                                AniChip(
                                    label = "Канон",
                                    selected = hideFillers,
                                    onClick = {
                                        hideFillers = !hideFillers
                                        epBlock = 0
                                    },
                                )
                            }
                        }

                        if (blocksCount > 1) {
                            LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                items(blocksCount, key = { "ep_blk_$it" }) { b ->
                                    val s = b * EPISODE_BLOCK_SIZE
                                    val e = ((b + 1) * EPISODE_BLOCK_SIZE).coerceAtMost(filteredEpisodes.size) - 1
                                    val label = "${filteredEpisodes[s].number}–${filteredEpisodes[e].number}"
                                    AniChip(
                                        label = label,
                                        selected = safeBlock == b,
                                        onClick = {
                                            userPickedBlock = true
                                            epBlock = b
                                        },
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }

        // 4. Separately scrollable Episodes List Card
        val tr = selectedTranslation
        if (state.episodes.isNotEmpty() && tr != null) {
            if (visibleEpisodes.isEmpty()) {
                item(key = "detail_ep_empty") {
                    EmptyState(title = "Серии по запросу не найдены")
                }
            } else {
                item(key = "detail_episodes_list") {
                    val epListState = rememberLazyListState()
                    LaunchedEffect(mediaId, tr.kind, tr.id, epReverse, safeBlock, epQuery, targetEpNum) {
                        val scrollIdx = resolveInitialEpisodeScrollIndex(
                            visibleEpisodes = visibleEpisodes,
                            targetEpisodeNumber = targetEpNum,
                            queryBlank = epQuery.isBlank(),
                        )
                        epListState.scrollToItem(scrollIdx)
                    }
                    AppCard(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = Space.MD.dp),
                    ) {
                        LazyColumn(
                            state = epListState,
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(max = 360.dp),
                        ) {
                            itemsIndexed(
                                items = visibleEpisodes,
                                key = { _, ep -> "ep_row_${ep.number}" },
                            ) { index, ep ->
                                EpisodeListRow(
                                    ep = ep,
                                    downloadStatus = downloadsByEp[ep.number]?.status,
                                    downloadProgressPct = downloadsByEp[ep.number]?.progressPct,
                                    flagLabel = state.episodeFlags[ep.number]?.let { f ->
                                        when {
                                            f.filler && f.recap -> "ФИЛЛЕР · РЕКАП"
                                            f.filler -> "ФИЛЛЕР"
                                            f.recap -> "РЕКАП"
                                            else -> null
                                        }
                                    },
                                    onPlay = { onPlayEpisode(mediaId, title, tr, ep, selectedQuality, state.episodes) },
                                    onToggleWatched = { onToggleEpisodeWatched(mediaId, ep.number, !ep.watched, ep.durationSec) },
                                    onDownload = { onDownloadEpisode(detail, tr, ep, selectedQuality) },
                                    onCancelDownload = { onCancelDownload(mediaId, ep.number) },
                                    onDeleteDownload = { onDeleteDownload(mediaId, ep.number) },
                                )
                                if (index < visibleEpisodes.lastIndex) {
                                    HairlineDivider(inset = 44.dp)
                                }
                            }
                        }
                    }
                }
            }
        }

        // 5. Characters Rail
        if (detail.characters.isNotEmpty()) {
            item(key = "detail_characters") {
                Column(verticalArrangement = Arrangement.spacedBy(Space.SM.dp)) {
                    Text(
                        "Персонажи",
                        style = AniType.displayMd,
                        color = pal.ink,
                        modifier = Modifier.padding(horizontal = Space.MD.dp),
                    )
                    LazyRow(
                        contentPadding = PaddingValues(horizontal = Space.MD.dp),
                        horizontalArrangement = Arrangement.spacedBy(Space.SM.dp),
                    ) {
                        items(
                            items = detail.characters.take(16),
                            key = { "${it.name}:${it.role}" },
                        ) { ch ->
                            val synthId = ch.imageUrl?.let(::syntheticMediaId) ?: 1u
                            Column(
                                modifier = Modifier.width(108.dp),
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                LocalBlobImage(
                                    mediaId = synthId,
                                    variant = FfiImageVariant.THUMB,
                                    url = ch.imageUrl,
                                    cachedPath = state.imageVariantPaths[synthId to FfiImageVariant.THUMB],
                                    resolveImage = resolveImage,
                                    contentDescription = ch.name,
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .height(142.dp)
                                        .clip(RoundedCornerShape(Radius.CARD_ART.dp))
                                        .border(
                                            BorderStroke(1.dp, pal.hairline),
                                            RoundedCornerShape(Radius.CARD_ART.dp),
                                        ),
                                )
                                Text(ch.name, style = AniType.captionStrong, color = pal.ink, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                Text(
                                    text = ch.actor?.takeIf { it.isNotBlank() } ?: ch.role,
                                    style = AniType.finePrint,
                                    color = pal.inkMuted,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                }
            }
        }

        // 6. Related / Franchise Watch Order Rail
        if (detail.related.isNotEmpty()) {
            item(key = "detail_related") {
                val orderedRelated = remember(detail.related) {
                    detail.related.sortedBy { rel ->
                        when (rel.relationType) {
                            "PREQUEL" -> 0
                            "PARENT" -> 1
                            "SEQUEL" -> 2
                            "SIDE_STORY" -> 3
                            "ALTERNATIVE" -> 4
                            "SPIN_OFF" -> 5
                            "COMPILATION" -> 6
                            "SUMMARY" -> 7
                            "ADAPTATION", "SOURCE" -> 8
                            else -> 9
                        }
                    }
                }
                val hasWatchChain = orderedRelated.any { it.relationType == "PREQUEL" || it.relationType == "SEQUEL" }
                val adaptations = orderedRelated.filter { it.relationType == "ADAPTATION" || it.relationType == "SOURCE" }
                Column(verticalArrangement = Arrangement.spacedBy(Space.SM.dp)) {
                    Text(
                        if (hasWatchChain) "Порядок просмотра и франшиза" else "Связанные тайтлы",
                        style = AniType.displayMd,
                        color = pal.ink,
                        modifier = Modifier.padding(horizontal = Space.MD.dp),
                    )
                    if (adaptations.isNotEmpty()) {
                        val srcLine = adaptations.take(3).joinToString(", ") {
                            pickTitle(state.settings.preferRussianTitles, it.title, it.russianTitle)
                        }
                        Text(
                            "Первоисточник / манга: $srcLine",
                            style = AniType.caption,
                            color = pal.inkMuted,
                            modifier = Modifier.padding(horizontal = Space.MD.dp),
                        )
                    }
                    LazyRow(
                        contentPadding = PaddingValues(horizontal = Space.MD.dp),
                        horizontalArrangement = Arrangement.spacedBy(Space.SM.dp),
                    ) {
                        items(orderedRelated, key = { it.id.toLong() }) { rel ->
                            val relTitle = pickTitle(state.settings.preferRussianTitles, rel.title, rel.russianTitle)
                            val relVariant = if (rel.coverUrl != null) FfiImageVariant.COVER else FfiImageVariant.THUMB
                            val relUrl = rel.coverUrl ?: rel.thumbUrl
                            Column(
                                modifier = Modifier
                                    .width(126.dp)
                                    .clip(RoundedCornerShape(topStart = Radius.CARD_ART.dp, topEnd = Radius.CARD_ART.dp))
                                    .clickable { onOpenRelated(rel.id, rel.malId, relTitle) }
                                    .padding(2.dp),
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                LocalBlobImage(
                                    mediaId = rel.id,
                                    variant = relVariant,
                                    url = relUrl,
                                    cachedPath = state.imageVariantPaths[rel.id to relVariant],
                                    resolveImage = resolveImage,
                                    contentDescription = relTitle,
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .height(174.dp)
                                        .clip(RoundedCornerShape(Radius.CARD_ART.dp))
                                        .border(
                                            BorderStroke(1.dp, pal.hairline),
                                            RoundedCornerShape(Radius.CARD_ART.dp),
                                        ),
                                )
                                Text(relTitle, style = AniType.captionStrong, color = pal.ink, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                Text(relationLabel(rel.relationType), style = AniType.finePrint, color = pal.inkMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                    }
                }
            }
        }

        // 7. AnimeThemes (Openings & Endings)
        state.themes?.let { themes ->
            val allThemes = (themes.openings + themes.endings).take(8)
            if (allThemes.isNotEmpty()) {
                item(key = "detail_themes_hdr") {
                    Text(
                        "Опенинги и эндинги",
                        style = AniType.displayMd,
                        color = pal.ink,
                        modifier = Modifier.padding(horizontal = Space.MD.dp),
                    )
                }
                items(
                    items = allThemes,
                    key = { "${it.kind.name}:${it.seq}:${it.slug}" },
                ) { themeItem ->
                    val playUrl = themeItem.videoUrl ?: themeItem.audioUrl
                    AppCard(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = Space.MD.dp),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 52.dp)
                                .padding(horizontal = 12.dp, vertical = 8.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(Modifier.weight(1f)) {
                                Text(
                                    "${themeItem.slug} · ${themeItem.title}",
                                    style = AniType.bodyStrong,
                                    color = pal.ink,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                if (themeItem.artist.isNotBlank()) {
                                    Text(themeItem.artist, style = AniType.caption, color = pal.inkMuted, maxLines = 1)
                                }
                            }
                            if (playUrl != null) {
                                IconAction(
                                    icon = Icons.Default.PlayArrow,
                                    contentDescription = "Слушать тему",
                                    onClick = { onPlayTheme(mediaId, "$title · ${themeItem.title}", playUrl) },
                                    tint = pal.accent,
                                )
                            }
                        }
                    }
                }
            }
        }

        // 8. Shikimori Comments
        item(key = "detail_comments_hdr") {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = Space.MD.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text("Комментарии", style = AniType.displayMd, color = pal.ink)
                    if (state.comments.isNotEmpty()) {
                        val cnt = "${state.comments.size}${if (state.commentsHasMore) "+" else ""}"
                        Text(cnt, style = AniType.caption, color = pal.inkMuted)
                    }
                }
                AniChip(
                    label = if (state.commentsDesc) "Новые" else "Старые",
                    selected = !state.commentsDesc,
                    leading = Icons.Default.SwapVert,
                    onClick = onToggleCommentsOrder,
                )
            }
        }

        if (state.commentsLoading && state.comments.isEmpty()) {
            item(key = "detail_comments_loading") { LoadingBox(label = "Загрузка комментариев…") }
        } else if (state.commentsError != null && state.comments.isEmpty()) {
            item(key = "detail_comments_error") {
                AppCard(Modifier.fillMaxWidth().padding(horizontal = Space.MD.dp)) {
                    Column(Modifier.padding(Space.MD.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("Не удалось загрузить комментарии", style = AniType.bodyStrong, color = pal.ink)
                        Text(state.commentsError, style = AniType.caption, color = pal.inkMuted)
                        SecondaryButton(label = "Повторить", onClick = onRetryComments)
                    }
                }
            }
        } else if (state.comments.isEmpty()) {
            item(key = "detail_comments_empty") {
                EmptyState(
                    title = "Комментариев пока нет",
                    subtitle = "На Shikimori пока нет обсуждений для этого тайтла.",
                )
            }
        } else {
            items(items = state.comments, key = { "comment_${it.id}" }) { comment ->
                CommentCard(
                    comment = comment,
                    nowSec = nowSec,
                    expanded = expandedComments.contains(comment.id),
                    spoilerRevealed = revealedSpoilers.contains(comment.id),
                    cachedAvatarPath = comment.avatarUrl?.let {
                        state.imageVariantPaths[syntheticMediaId(it) to FfiImageVariant.THUMB]
                    },
                    resolveImage = resolveImage,
                    onToggleExpand = {
                        expandedComments = if (expandedComments.contains(comment.id)) {
                            expandedComments - comment.id
                        } else {
                            expandedComments + comment.id
                        }
                    },
                    onToggleSpoiler = {
                        revealedSpoilers = if (revealedSpoilers.contains(comment.id)) {
                            revealedSpoilers - comment.id
                        } else {
                            revealedSpoilers + comment.id
                        }
                    },
                )
            }

            if (state.commentsLoading) {
                item(key = "detail_comments_more_loading") { LoadingBox() }
            } else if (state.commentsHasMore) {
                item(key = "detail_comments_more") {
                    Box(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = Space.MD.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        SecondaryButton(label = "Загрузить ещё", onClick = onLoadMoreComments)
                    }
                }
            }
        }

        item(key = "detail_nav_spacer") {
            Spacer(Modifier.windowInsetsPadding(WindowInsets.navigationBars))
        }
    }

    if (statusSheetOpen) {
        val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
        ModalBottomSheet(
            onDismissRequest = { statusSheetOpen = false },
            sheetState = sheetState,
            containerColor = pal.surfaceCard,
            contentColor = pal.ink,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = Space.MD.dp)
                    .padding(bottom = Space.LG.dp),
                verticalArrangement = Arrangement.spacedBy(Space.SM.dp),
            ) {
                Text("Статус в списке", style = AniType.displayMd, color = pal.ink)
                AllWatchStatuses.forEach { st ->
                    val active = collectionItem?.status == st
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 50.dp)
                            .clip(RoundedCornerShape(Radius.MD.dp))
                            .background(if (active) pal.accent.copy(alpha = 0.16f) else pal.surfacePearl)
                            .clickable {
                                onSetStatus(mediaId, st, collectionItem?.progress ?: 0u)
                                statusSheetOpen = false
                            }
                            .padding(horizontal = 14.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            watchStatusLabel(st),
                            style = AniType.bodyStrong,
                            color = if (active) pal.accent else pal.ink,
                        )
                        if (active) Icon(Icons.Default.Check, null, tint = pal.accent)
                    }
                }
                Text("Личная оценка", style = AniType.bodyStrong, color = pal.ink)
                FlowRow(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    val curScore = collectionItem?.score?.toInt()?.let { (it + 5) / 10 }
                    AniChip(
                        label = "—",
                        selected = curScore == null || curScore == 0,
                        onClick = { onSetScore(mediaId, null) },
                    )
                    (1..10).forEach { n ->
                        AniChip(
                            label = "★ $n",
                            selected = curScore == n,
                            onClick = { onSetScore(mediaId, (n * 10).toUByte()) },
                        )
                    }
                }
                if (collectionItem != null) {
                    SecondaryButton(
                        label = "Удалить из списка",
                        icon = Icons.Default.DeleteOutline,
                        tint = pal.red,
                        onClick = {
                            onDeleteCollection(mediaId)
                            statusSheetOpen = false
                        },
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }
    }

    if (translationSheetOpen) {
        val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
        val sourceTranslations = state.translations.filter { it.kind == selectedSource }
        ModalBottomSheet(
            onDismissRequest = { translationSheetOpen = false },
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
                Text("Выбор озвучки", style = AniType.displayMd, color = pal.ink)
                LazyColumn(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    items(sourceTranslations, key = { "tr_sheet_${it.kind.name}:${it.id}" }) { tr ->
                        val active = selectedTranslation?.id == tr.id && selectedTranslation?.kind == tr.kind
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 50.dp)
                                .clip(RoundedCornerShape(Radius.MD.dp))
                                .background(if (active) pal.accent.copy(alpha = 0.16f) else pal.surfacePearl)
                                .clickable {
                                    selectedTranslation = tr
                                    onSelectTranslation(mediaId, tr.kind, tr.id)
                                    translationSheetOpen = false
                                }
                                .padding(horizontal = 14.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = "${tr.title} (${tr.episodesCount} эп.)",
                                style = AniType.bodyStrong,
                                color = if (active) pal.accent else pal.ink,
                                modifier = Modifier.weight(1f),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            if (active) Icon(Icons.Default.Check, null, tint = pal.accent)
                        }
                    }
                }
            }
        }
    }
}

internal data class WatchButtonState(
    val label: String,
    val enabled: Boolean,
    val loading: Boolean,
)

internal fun resolveWatchButtonState(
    sourcesLoading: Boolean,
    hasTranslations: Boolean,
    continueTarget: Pair<FfiEpisodeRow, Boolean>?,
    selectedTranslation: FfiTranslationOption?,
): WatchButtonState {
    if (continueTarget != null && selectedTranslation != null) {
        val label = if (continueTarget.second) "Продолжить просмотр" else "Смотреть"
        return WatchButtonState(label = label, enabled = true, loading = false)
    }
    if (sourcesLoading || (hasTranslations && selectedTranslation == null)) {
        return WatchButtonState(label = "Смотреть", enabled = false, loading = true)
    }
    return WatchButtonState(label = "Источники не найдены", enabled = false, loading = false)
}

@Composable
private fun EpisodeListRow(
    ep: FfiEpisodeRow,
    downloadStatus: FfiDownloadStatus?,
    downloadProgressPct: UByte?,
    flagLabel: String?,
    onPlay: () -> Unit,
    onToggleWatched: () -> Unit,
    onDownload: () -> Unit,
    onCancelDownload: () -> Unit,
    onDeleteDownload: () -> Unit,
) {
    val pal = LocalPalette.current
    val pct = if (ep.durationSec > 0u) {
        (ep.positionSec.toFloat() / ep.durationSec.toFloat()).coerceIn(0f, 1f)
    } else {
        0f
    }
    val epLabel = if (ep.title.isBlank() ||
        ep.title.equals("Серия ${ep.number}", ignoreCase = true) ||
        ep.title == ep.number.toString()
    ) {
        "Серия ${ep.number}"
    } else {
        "Серия ${ep.number}  ·  ${ep.title}"
    }
    val opTimecode = run {
        val os = ep.openingStartSec
        val oe = ep.openingEndSec
        if (os != null && oe != null && oe > os) {
            "OP ${os / 60u}:${(os % 60u).toString().padStart(2, '0')}–${oe / 60u}:${(oe % 60u).toString().padStart(2, '0')}"
        } else {
            null
        }
    }
    val baseSubLabel = when {
        downloadStatus == FfiDownloadStatus.COMPLETED -> "Офлайн готово"
        downloadStatus == FfiDownloadStatus.DOWNLOADING -> "Загрузка ${downloadProgressPct ?: 0u}%"
        downloadStatus == FfiDownloadStatus.QUEUED -> "В очереди загрузки"
        ep.watched -> "Просмотрено"
        ep.positionSec > 0u && ep.durationSec > 0u -> "${ep.positionSec / 60u} / ${ep.durationSec / 60u} мин"
        else -> null
    }
    val subLabel = listOfNotNull(flagLabel, baseSubLabel, opTimecode)
        .takeIf { it.isNotEmpty() }
        ?.joinToString("  ·  ")

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 54.dp)
            .clickable(onClick = onPlay)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(
            imageVector = Icons.Default.PlayArrow,
            contentDescription = "Смотреть",
            tint = if (ep.watched) pal.green else pal.accent,
            modifier = Modifier.size(20.dp),
        )
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(3.dp),
        ) {
            Text(
                text = epLabel,
                style = AniType.bodyStrong,
                color = pal.ink,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (subLabel != null) {
                Text(
                    text = subLabel,
                    style = AniType.finePrint,
                    color = when {
                        flagLabel != null -> pal.orange
                        ep.watched || downloadStatus == FfiDownloadStatus.COMPLETED -> pal.green
                        else -> pal.inkMuted
                    },
                )
            }
            if (pct > 0f) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(3.dp)
                        .clip(CircleShape)
                        .background(pal.dividerSoft),
                ) {
                    Box(
                        modifier = Modifier
                            .fillMaxHeight()
                            .fillMaxWidth(pct)
                            .clip(CircleShape)
                            .background(pal.accent),
                    )
                }
            }
        }
        IconAction(
            icon = Icons.Default.Check,
            contentDescription = if (ep.watched) "Снять отметку просмотра" else "Отметить просмотренной",
            onClick = onToggleWatched,
            tint = if (ep.watched) pal.green else pal.inkMuted,
        )
        when (downloadStatus) {
            FfiDownloadStatus.COMPLETED -> IconAction(
                icon = Icons.Default.DeleteOutline,
                contentDescription = "Удалить загрузку",
                onClick = onDeleteDownload,
                tint = pal.red,
            )
            FfiDownloadStatus.QUEUED, FfiDownloadStatus.DOWNLOADING -> IconAction(
                icon = Icons.Default.Close,
                contentDescription = "Отменить загрузку",
                onClick = onCancelDownload,
                tint = pal.orange,
            )
            else -> IconAction(
                icon = Icons.Default.Download,
                contentDescription = "Скачать серию",
                onClick = onDownload,
                tint = pal.inkMuted,
            )
        }
    }
}

@Composable
private fun DetailHeroSection(
    detail: FfiMediaDetail,
    title: String,
    subtitle: String?,
    collectionStatus: FfiWatchStatus?,
    collectionProgress: UShort,
    collectionScore: UByte?,
    episodes: List<FfiEpisodeRow>,
    sourcesLoading: Boolean,
    hasTranslations: Boolean,
    selectedTranslation: FfiTranslationOption?,
    imageVariantPaths: Map<Pair<UInt, FfiImageVariant>, String>,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onBack: () -> Unit,
    onPlayNext: () -> Unit,
    onOpenCollectionSheet: () -> Unit,
    onStepProgress: (UShort) -> Unit,
    onShare: () -> Unit,
) {
    val pal = LocalPalette.current
    val mediaId = detail.card.id
    val bannerUrl = detail.bannerUrl
    val bannerId = if (bannerUrl != null) syntheticMediaId(bannerUrl) else mediaId
    val posterUrl = detail.card.coverUrl ?: detail.card.thumbUrl
    val posterVar = if (detail.card.coverUrl != null) FfiImageVariant.COVER else FfiImageVariant.THUMB
    val posterPath = imageVariantPaths[mediaId to posterVar]
    val bannerVar = if (bannerUrl != null) FfiImageVariant.BANNER else posterVar
    val bannerPath = imageVariantPaths[bannerId to bannerVar]

    val meta = buildList {
        collectionScore?.toInt()?.takeIf { it > 0 }?.let { add("Моя ★ ${(it + 5) / 10}") }
        scoreText(detail.card.score)?.let { add("AL ★ $it") }
        scoreText(detail.shikimoriScore)?.let { add("SH ★ $it") }
        detail.card.year?.let { add(it.toString()) }
        detail.season?.let { add(seasonLabel(it)) }
        detail.card.episodes?.let { add("$it эп.") }
        detail.durationMins?.let { add("$it мин") }
        if (detail.isAdult) add("18+")
    }.joinToString("  ·  ")

    Column(modifier = Modifier.fillMaxWidth()) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(250.dp),
        ) {
            LocalBlobImage(
                mediaId = bannerId,
                variant = bannerVar,
                url = bannerUrl ?: posterUrl,
                cachedPath = bannerPath,
                resolveImage = resolveImage,
                contentDescription = title,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize(),
                placeholder = {
                    Box(Modifier.fillMaxSize().background(pal.tile1)) {
                        if (bannerUrl != null && posterUrl != null) {
                            LocalBlobImage(
                                mediaId = mediaId,
                                variant = posterVar,
                                url = posterUrl,
                                cachedPath = posterPath,
                                resolveImage = resolveImage,
                                contentDescription = null,
                                contentScale = ContentScale.Crop,
                                modifier = Modifier.fillMaxSize(),
                            )
                            Box(Modifier.fillMaxSize().background(pal.tile1.copy(alpha = 0.64f)))
                        }
                    }
                },
            )
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(100.dp)
                    .background(Brush.verticalGradient(listOf(Color.Black.copy(alpha = 0.56f), Color.Transparent))),
            )
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(170.dp)
                    .align(Alignment.BottomCenter)
                    .background(
                        Brush.verticalGradient(
                            0.0f to Color.Transparent,
                            0.65f to pal.canvas.copy(alpha = 0.78f),
                            1.0f to pal.canvas,
                        ),
                    ),
            )
            IconAction(
                icon = Icons.AutoMirrored.Filled.ArrowBack,
                contentDescription = "Назад",
                onClick = onBack,
                tint = Color.White,
                background = Color.Black.copy(alpha = 0.42f),
                modifier = Modifier
                    .windowInsetsPadding(WindowInsets.statusBars)
                    .padding(horizontal = Space.SM.dp, vertical = 8.dp),
            )
            IconAction(
                icon = Icons.Default.Share,
                contentDescription = "Поделиться ссылкой",
                onClick = onShare,
                tint = Color.White,
                background = Color.Black.copy(alpha = 0.42f),
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .windowInsetsPadding(WindowInsets.statusBars)
                    .padding(horizontal = Space.SM.dp, vertical = 8.dp),
            )
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = Space.MD.dp),
            horizontalArrangement = Arrangement.spacedBy(Space.MD.dp),
            verticalAlignment = Alignment.Top,
        ) {
            LocalBlobImage(
                mediaId = mediaId,
                variant = posterVar,
                url = posterUrl,
                cachedPath = posterPath,
                resolveImage = resolveImage,
                contentDescription = title,
                modifier = Modifier
                    .width(114.dp)
                    .height(164.dp)
                    .clip(RoundedCornerShape(Radius.CARD_ART.dp))
                    .border(BorderStroke(1.dp, pal.hairline), RoundedCornerShape(Radius.CARD_ART.dp)),
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(title, style = AniType.displayMd, color = pal.ink)
                if (!subtitle.isNullOrBlank()) {
                    Text(subtitle, style = AniType.caption, color = pal.inkMuted, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                if (meta.isNotEmpty()) {
                    Text(meta, style = AniType.captionStrong, color = pal.accent)
                }
            }
        }

        Spacer(Modifier.height(Space.MD.dp))

        // Primary actions: Watch/Continue + List Status + Progress Stepper
        val continueTarget = remember(episodes, collectionProgress) {
            resolveContinueTarget(episodes, collectionProgress)
        }
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = Space.MD.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            val watchBtn = resolveWatchButtonState(
                sourcesLoading = sourcesLoading,
                hasTranslations = hasTranslations,
                continueTarget = continueTarget,
                selectedTranslation = selectedTranslation,
            )
            PrimaryButton(
                label = watchBtn.label,
                icon = Icons.Default.PlayArrow,
                enabled = watchBtn.enabled,
                loading = watchBtn.loading,
                onClick = onPlayNext,
                modifier = Modifier.fillMaxWidth(),
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                SecondaryButton(
                    label = collectionStatus?.let(::watchStatusLabel) ?: "В список",
                    icon = Icons.Default.ExpandMore,
                    onClick = onOpenCollectionSheet,
                    tint = if (collectionStatus != null) pal.accent else pal.ink,
                    modifier = Modifier.weight(1f),
                )
                if (collectionStatus != null) {
                    val maxEp = (detail.card.episodes ?: 9999u).toInt().coerceAtLeast(1)
                    Row(
                        modifier = Modifier
                            .heightIn(min = 48.dp)
                            .clip(RoundedCornerShape(50))
                            .background(pal.surfacePearl)
                            .border(BorderStroke(1.dp, pal.hairline), RoundedCornerShape(50))
                            .padding(horizontal = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        IconAction(
                            icon = Icons.Default.Remove,
                            contentDescription = "-1 серия",
                            onClick = {
                                val next = (collectionProgress.toInt() - 1).coerceAtLeast(0).toUShort()
                                onStepProgress(next)
                            },
                            modifier = Modifier.size(36.dp),
                        )
                        Text(
                            collectionProgress.toString(),
                            style = AniType.captionStrong,
                            color = pal.ink,
                            modifier = Modifier.padding(horizontal = 4.dp),
                        )
                        IconAction(
                            icon = Icons.Default.Add,
                            contentDescription = "+1 серия",
                            onClick = {
                                val next = (collectionProgress.toInt() + 1).coerceAtMost(maxEp).toUShort()
                                onStepProgress(next)
                            },
                            modifier = Modifier.size(36.dp),
                        )
                    }
                }
            }
        }
    }
}

internal fun resolveContinueTarget(
    episodes: List<FfiEpisodeRow>,
    collectionProgress: UShort,
): Pair<FfiEpisodeRow, Boolean>? {
    if (episodes.isEmpty()) return null
    val progressNum = collectionProgress.toUInt()
    val maxWatched = maxOf(
        progressNum,
        episodes.filter { it.watched }.maxOfOrNull { it.number.toUInt() } ?: 0u,
    )

    var firstInProgress: FfiEpisodeRow? = null
    var nextInProgress: FfiEpisodeRow? = null
    var nextUnwatched: FfiEpisodeRow? = null

    for (ep in episodes) {
        if (ep.positionSec > 0u && !ep.watched) {
            if (firstInProgress == null) firstInProgress = ep
            if (ep.number.toUInt() > maxWatched && nextInProgress == null) {
                nextInProgress = ep
            }
        }
        if (maxWatched > 0u && !ep.watched && ep.number.toUInt() > maxWatched && nextUnwatched == null) {
            nextUnwatched = ep
        }
    }

    val continueEp = nextInProgress ?: firstInProgress ?: nextUnwatched
    if (continueEp != null) {
        return continueEp to true
    }
    return episodes.first() to false
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DetailOverviewCard(
    detail: FfiMediaDetail,
    cleanedDescription: String,
    expanded: Boolean,
    onToggleExpand: () -> Unit,
    onOpenGenre: (String) -> Unit,
    onOpenStudio: (String) -> Unit,
) {
    val pal = LocalPalette.current
    val hasMeta = detail.card.genres.isNotEmpty() || detail.studios.isNotEmpty() || detail.tags.isNotEmpty()
    if (!hasMeta && cleanedDescription.isBlank()) return

    AppCard(Modifier.fillMaxWidth().padding(horizontal = Space.MD.dp)) {
        Column(
            modifier = Modifier.padding(Space.MD.dp),
            verticalArrangement = Arrangement.spacedBy(Space.SM.dp),
        ) {
            if (detail.card.genres.isNotEmpty()) {
                Text("Жанры", style = AniType.captionStrong, color = pal.inkMuted)
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    detail.card.genres.forEach { g ->
                        AniChip(label = genreLabelRu(g), selected = false, onClick = { onOpenGenre(g) })
                    }
                }
            }

            if (detail.studios.isNotEmpty()) {
                Text("Студии", style = AniType.captionStrong, color = pal.inkMuted)
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    detail.studios.forEach { s ->
                        AniChip(label = s, selected = false, onClick = { onOpenStudio(s) })
                    }
                }
            }

            if (detail.tags.isNotEmpty()) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    detail.tags.take(8).forEach { tag ->
                        TagPill(text = tag, color = pal.inkMuted)
                    }
                }
            }

            if (hasMeta && cleanedDescription.isNotBlank()) {
                HairlineDivider(inset = 0.dp)
            }

            if (cleanedDescription.isNotBlank()) {
                Text("Описание", style = AniType.bodyStrong, color = pal.ink)
                val isLong = cleanedDescription.length > 320
                val shown = if (isLong && !expanded) cleanedDescription.take(320).trimEnd() + "…" else cleanedDescription
                Text(shown, style = AniType.body, color = pal.inkSecondary)
                if (isLong) {
                    Text(
                        text = if (expanded) "Свернуть" else "Показать полностью",
                        style = AniType.captionStrong,
                        color = pal.link,
                        modifier = Modifier
                            .clip(RoundedCornerShape(8.dp))
                            .clickable(onClick = onToggleExpand)
                            .padding(vertical = 4.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun CommentCard(
    comment: FfiComment,
    nowSec: Long,
    expanded: Boolean,
    spoilerRevealed: Boolean,
    cachedAvatarPath: String?,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onToggleExpand: () -> Unit,
    onToggleSpoiler: () -> Unit,
) {
    val pal = LocalPalette.current
    val synthId = comment.avatarUrl?.let(::syntheticMediaId) ?: 1u

    AppCard(Modifier.fillMaxWidth().padding(horizontal = Space.MD.dp)) {
        Column(
            modifier = Modifier.padding(Space.MD.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (!comment.avatarUrl.isNullOrBlank()) {
                    LocalBlobImage(
                        mediaId = synthId,
                        variant = FfiImageVariant.THUMB,
                        url = comment.avatarUrl,
                        cachedPath = cachedAvatarPath,
                        resolveImage = resolveImage,
                        contentDescription = comment.author,
                        modifier = Modifier
                            .size(34.dp)
                            .clip(CircleShape)
                            .border(BorderStroke(1.dp, pal.hairline), CircleShape),
                    )
                } else {
                    Box(
                        modifier = Modifier
                            .size(34.dp)
                            .clip(CircleShape)
                            .background(pal.tile2)
                            .border(BorderStroke(1.dp, pal.hairline), CircleShape),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = comment.author.firstOrNull()?.uppercase() ?: "?",
                            style = AniType.captionStrong,
                            color = pal.inkMuted,
                        )
                    }
                }
                Column(Modifier.weight(1f)) {
                    Text(comment.author, style = AniType.captionStrong, color = pal.ink)
                    if (comment.createdAtSec > 0) {
                        Text(
                            formatRelativeTime(comment.createdAtSec * 1000L, nowSec * 1000L),
                            style = AniType.finePrint,
                            color = pal.inkMuted,
                        )
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    if (comment.isSummary) TagPill("Отзыв", color = pal.accent)
                    if (comment.isOfftopic) TagPill("Оффтоп", color = pal.orange)
                    if (comment.hasSpoiler) TagPill("Спойлер", color = pal.red)
                }
            }

            if (comment.hasSpoiler && !spoilerRevealed) {
                SecondaryButton(
                    label = "Показать спойлер",
                    icon = Icons.Default.Visibility,
                    onClick = onToggleSpoiler,
                )
            } else {
                val isLong = comment.body.length > 380
                val shown = if (isLong && !expanded) comment.body.take(380).trimEnd() + "…" else comment.body
                Text(shown, style = AniType.caption, color = pal.inkSecondary)
                if (isLong || comment.hasSpoiler) {
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        if (isLong) {
                            Text(
                                text = if (expanded) "Свернуть" else "Показать полностью",
                                style = AniType.captionStrong,
                                color = pal.link,
                                modifier = Modifier.clickable(onClick = onToggleExpand).padding(vertical = 4.dp),
                            )
                        }
                        if (comment.hasSpoiler) {
                            Text(
                                text = "Скрыть спойлер",
                                style = AniType.captionStrong,
                                color = pal.link,
                                modifier = Modifier.clickable(onClick = onToggleSpoiler).padding(vertical = 4.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

internal fun resolveInitialEpisodeScrollIndex(
    visibleEpisodes: List<FfiEpisodeRow>,
    targetEpisodeNumber: UShort?,
    queryBlank: Boolean,
): Int {
    if (!queryBlank || targetEpisodeNumber == null || visibleEpisodes.isEmpty()) return 0
    val idx = visibleEpisodes.indexOfFirst { it.number == targetEpisodeNumber }
    return if (idx > 0) (idx - 1).coerceAtLeast(0) else 0
}

internal fun stripHtmlTags(raw: String): String {
    if (raw.isEmpty()) return ""
    val normalized = raw
        .replace("<br />", "\n")
        .replace("<br/>", "\n")
        .replace("<br>", "\n")
        .replace("<BR>", "\n")
        .replace("</p>", "\n")
    val sb = StringBuilder(normalized.length)
    var inTag = false
    for (ch in normalized) {
        when (ch) {
            '<' -> inTag = true
            '>' -> inTag = false
            else -> if (!inTag) sb.append(ch)
        }
    }
    val decoded = sb.toString()
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&mdash;", "—")
        .replace("&ndash;", "–")
        .replace("&hellip;", "…")
        .replace("&laquo;", "«")
        .replace("&raquo;", "»")
        .trim()
    val out = StringBuilder(decoded.length)
    var newlines = 0
    for (ch in decoded) {
        if (ch == '\n') {
            newlines++
            if (newlines <= 2) out.append('\n')
        } else {
            newlines = 0
            out.append(ch)
        }
    }
    return out.toString()
}
