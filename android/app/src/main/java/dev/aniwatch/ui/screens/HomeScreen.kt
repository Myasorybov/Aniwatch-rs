package dev.aniwatch.ui.screens

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aniwatch.core.posterVariant
import dev.aniwatch.core.AniwatchUiState
import dev.aniwatch.ui.components.ContinueWatchingCard
import dev.aniwatch.ui.components.EmptyState
import dev.aniwatch.ui.components.IconAction
import dev.aniwatch.ui.components.LoadingBox
import dev.aniwatch.ui.components.LocalBlobImage
import dev.aniwatch.ui.components.MediaCardItem
import dev.aniwatch.ui.util.posterColumns
import dev.aniwatch.ui.components.PrimaryButton
import dev.aniwatch.ui.components.SecondaryButton
import dev.aniwatch.ui.components.SectionHeader
import dev.aniwatch.ui.components.syntheticMediaId
import dev.aniwatch.ui.theme.AniType
import dev.aniwatch.ui.theme.HeroStatusBarEffect
import dev.aniwatch.ui.theme.LocalPalette
import dev.aniwatch.ui.theme.Space
import dev.aniwatch.ui.util.metaLine
import dev.aniwatch.ui.util.pickTitle
import dev.aniwatch.ui.util.scoreText
import kotlinx.coroutines.flow.distinctUntilChanged
import uniffi.aniwatch_ffi.FfiCatalogSort
import uniffi.aniwatch_ffi.FfiImageVariant
import uniffi.aniwatch_ffi.FfiMediaCard
import uniffi.aniwatch_ffi.FfiMediaDetail
import uniffi.aniwatch_ffi.FfiShelfKind
import uniffi.aniwatch_ffi.FfiWatchStatus

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun HomeScreen(
    state: AniwatchUiState,
    onRefresh: () -> Unit,
    onEnsureSpotlight: (UInt) -> Unit,
    onLoadFeedMore: (UShort) -> Unit,
    onReportViewport: (UShort, Int, Int, List<FfiMediaCard>) -> Unit,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onOpenMedia: (UInt, UInt?, String) -> Unit,
    onQuickSortCatalog: (FfiCatalogSort) -> Unit,
    onQuickSearch: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    val shelves = state.home?.shelves.orEmpty()

    val continueItems = remember(state.collection) {
        state.collection.filter {
            it.status == FfiWatchStatus.WATCHING || it.status == FfiWatchStatus.REPEATING
        }
    }

    val listState = rememberLazyListState()
    val heroAtTop by remember {
        derivedStateOf { listState.firstVisibleItemIndex == 0 }
    }
    HeroStatusBarEffect(active = heroAtTop)
    val feedCards = state.homeFeedCards

    BoxWithConstraints(modifier = modifier.fillMaxSize().background(pal.canvas)) {
        val cols = posterColumns(maxWidth.value - 2 * Space.MD)
        val rowCount = (feedCards.size + cols - 1) / cols
        // Hero, optional continue rail, shelves and the discovery heading.
        val firstFeedRow = 2 + shelves.size +
            (if (continueItems.isEmpty()) 0 else 1) +
            (if (state.recommendations.isEmpty()) 0 else 1)
        val page = state.homeFeedPage
        val hasMore = state.homeFeedHasMore
        LaunchedEffect(listState, feedCards, cols, firstFeedRow, page, hasMore) {
            snapshotFlow {
                val visible = listState.layoutInfo.visibleItemsInfo
                val first = visible.firstOrNull { it.contentType == "feed" }?.index
                val last = visible.lastOrNull { it.contentType == "feed" }?.index
                if (first == null || last == null) null else (first - firstFeedRow)..(last - firstFeedRow)
            }.collect { rows ->
                if (rows != null && rows.first >= 0 && rows.last < rowCount) {
                    val first = rows.first * cols
                    val end = minOf((rows.last + 1) * cols, feedCards.size)
                    onReportViewport(2u, first, end - first, feedCards)
                    if (rows.last >= rowCount - 2 && hasMore && page < UShort.MAX_VALUE) {
                        onLoadFeedMore((page.toInt() + 1).toUShort())
                    }
                }
            }
        }

        PullToRefreshBox(
            isRefreshing = state.homeRefreshing,
            onRefresh = onRefresh,
            modifier = Modifier.fillMaxSize(),
        ) {
            LazyColumn(
                state = listState,
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(bottom = 110.dp),
                verticalArrangement = Arrangement.spacedBy(Space.LG.dp),
            ) {
                // 1. Full-bleed Spotlight Hero Carousel
                item(key = "home_spotlight") {
                    SpotlightCarousel(
                        state = state,
                        onEnsureSpotlight = onEnsureSpotlight,
                        resolveImage = resolveImage,
                        onOpenMedia = onOpenMedia,
                        onRefresh = onRefresh,
                        onQuickSearch = onQuickSearch,
                    )
                }

                // 2. Continue Watching Rail
                if (continueItems.isNotEmpty()) {
                    item(key = "home_continue") {
                        Column(verticalArrangement = Arrangement.spacedBy(Space.SM.dp)) {
                            SectionHeader("Продолжить просмотр")
                            LazyRow(
                                contentPadding = PaddingValues(horizontal = Space.MD.dp),
                                horizontalArrangement = Arrangement.spacedBy(Space.SM.dp),
                            ) {
                                items(continueItems, key = { it.mediaId.toLong() }) { item ->
                                    ContinueWatchingCard(
                                        item = item,
                                        preferRussian = state.settings.preferRussianTitles,
                                        cachedPath = state.imageVariantPaths[item.mediaId to FfiImageVariant.THUMB],
                                        resolveImage = resolveImage,
                                        onClick = {
                                            onOpenMedia(
                                                item.mediaId,
                                                item.malId,
                                                pickTitle(state.settings.preferRussianTitles, item.title, item.russianTitle),
                                            )
                                        },
                                    )
                                }
                            }
                        }
                    }
                }

                // 2.5 Personalized recommendations
                if (state.recommendations.isNotEmpty()) {
                    item(key = "home_personal_recs") {
                        Column(verticalArrangement = Arrangement.spacedBy(Space.SM.dp)) {
                            SectionHeader("Рекомендации для вас")
                            LazyRow(
                                contentPadding = PaddingValues(horizontal = Space.MD.dp),
                                horizontalArrangement = Arrangement.spacedBy(Space.SM.dp),
                            ) {
                                items(state.recommendations, key = { "rec_${it.id}" }) { card ->
                                    MediaCardItem(
                                        card = card,
                                        preferRussian = state.settings.preferRussianTitles,
                                        cachedPath = state.imageVariantPaths[card.id to card.posterVariant],
                                        resolveImage = resolveImage,
                                        onClick = { onOpenMedia(card.id, card.malId, card.title) },
                                        modifier = Modifier.width(156.dp),
                                    )
                                }
                            }
                        }
                    }
                }

                // 3. Curated Horizontal Rails
                items(items = shelves, key = { it.kind.name }) { shelf ->
                    val rowState = rememberLazyListState()
                    LaunchedEffect(rowState, shelf.cards) {
                        snapshotFlow {
                            val info = rowState.layoutInfo
                            info.visibleItemsInfo.firstOrNull()?.index to info.visibleItemsInfo.size
                        }
                            .distinctUntilChanged()
                            .collect { (first, count) ->
                                if (first != null) {
                                    onReportViewport(
                                        (10 + shelf.kind.ordinal).toUShort(),
                                        first,
                                        count,
                                        shelf.cards,
                                    )
                                }
                            }
                    }

                    val shelfTitle = when (shelf.kind) {
                        FfiShelfKind.TRENDING -> "В тренде сейчас"
                        FfiShelfKind.AIRING -> "Онгоинги сезона"
                        FfiShelfKind.TOP -> "Топ рейтинга"
                        FfiShelfKind.GENRE -> "Популярное"
                        FfiShelfKind.RECOMMENDED -> "Рекомендуем"
                    }
                    val quickSort = when (shelf.kind) {
                        FfiShelfKind.TRENDING -> FfiCatalogSort.TRENDING
                        FfiShelfKind.TOP -> FfiCatalogSort.SCORE
                        else -> FfiCatalogSort.POPULARITY
                    }

                    Column(verticalArrangement = Arrangement.spacedBy(Space.SM.dp)) {
                        SectionHeader(
                            title = shelfTitle,
                            actionLabel = "Все →",
                            onAction = { onQuickSortCatalog(quickSort) },
                        )
                        LazyRow(
                            state = rowState,
                            contentPadding = PaddingValues(horizontal = Space.MD.dp),
                            horizontalArrangement = Arrangement.spacedBy(Space.SM.dp),
                        ) {
                            items(shelf.cards, key = { it.id.toLong() }) { card ->
                                MediaCardItem(
                                    card = card,
                                    preferRussian = state.settings.preferRussianTitles,
                                    cachedPath = state.imageVariantPaths[card.id to card.posterVariant],
                                    resolveImage = resolveImage,
                                    onClick = { onOpenMedia(card.id, card.malId, card.title) },
                                    modifier = Modifier.width(156.dp),
                                )
                            }
                        }
                    }
                }

                // 4. Discovery Feed Grid ("Откройте для себя")
                if (feedCards.isNotEmpty() || state.homeFeedLoading) {
                    item(key = "home_feed_header") {
                        SectionHeader("Откройте для себя")
                    }

                    items(
                        count = rowCount,
                        key = { idx -> feedCards[idx * cols].id.toLong() },
                        contentType = { "feed" },
                    ) { rowIdx ->
                        val start = rowIdx * cols
                        val end = minOf(start + cols, feedCards.size)
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = Space.MD.dp),
                            horizontalArrangement = Arrangement.spacedBy(Space.SM.dp),
                        ) {
                            for (index in start until end) {
                                val card = feedCards[index]
                                MediaCardItem(
                                    card = card,
                                    preferRussian = state.settings.preferRussianTitles,
                                    cachedPath = state.imageVariantPaths[card.id to card.posterVariant],
                                    resolveImage = resolveImage,
                                    onClick = { onOpenMedia(card.id, card.malId, card.title) },
                                    modifier = Modifier.weight(1f),
                                )
                            }
                            repeat(cols - (end - start)) {
                                Spacer(Modifier.weight(1f))
                            }
                        }
                    }

                    if (state.homeFeedLoading) {
                        item(key = "home_feed_loading") { LoadingBox() }
                    } else if (state.homeFeedHasMore) {
                        item(key = "home_feed_more") {
                            Box(
                                modifier = Modifier.fillMaxWidth().padding(horizontal = Space.MD.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                SecondaryButton(
                                    label = "Загрузить ещё",
                                    onClick = {
                                        val next = (state.homeFeedPage.toInt() + 1).coerceAtLeast(1).toUShort()
                                        onLoadFeedMore(next)
                                    },
                                )
                            }
                        }
                    }
                } else if (shelves.isEmpty()) {
                    item(key = "home_empty") {
                        if (state.home == null && !state.homeLoadFailed) {
                            LoadingBox(label = "Загружаем каталог…")
                        } else {
                            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                                EmptyState(
                                    title = "Каталог недоступен",
                                    subtitle = "Проверьте подключение или выберите другой источник в настройках.",
                                )
                                PrimaryButton(label = "Повторить", icon = Icons.Default.Refresh, onClick = onRefresh)
                            }
                        }
                    }
                }

                item(key = "home_bottom_spacer") {
                    Spacer(Modifier.windowInsetsPadding(WindowInsets.navigationBars))
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SpotlightCarousel(
    state: AniwatchUiState,
    onEnsureSpotlight: (UInt) -> Unit,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onOpenMedia: (UInt, UInt?, String) -> Unit,
    onRefresh: () -> Unit,
    onQuickSearch: () -> Unit,
) {
    val pal = LocalPalette.current
    val ids = state.spotlightIds
    val pagerState = rememberPagerState(pageCount = { ids.size.coerceAtLeast(1) })

    LaunchedEffect(pagerState.currentPage, ids) {
        if (ids.isNotEmpty()) {
            val cur = pagerState.currentPage.coerceIn(0, ids.lastIndex)
            onEnsureSpotlight(ids[cur])
            if (ids.size > 1) {
                onEnsureSpotlight(ids[(cur + 1) % ids.size])
                onEnsureSpotlight(ids[(cur + ids.size - 1) % ids.size])
                ids.forEach { onEnsureSpotlight(it) }
            }
        }
    }

    Box(
        modifier = Modifier
            .fillMaxWidth()
            .height(if (ids.isEmpty()) 112.dp else 410.dp)
            .background(pal.tile1),
    ) {
        if (ids.isEmpty()) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(
                        Brush.verticalGradient(listOf(Color.Black.copy(alpha = 0.78f), pal.canvas)),
                    ),
            )
        } else {
            HorizontalPager(
                state = pagerState,
                beyondViewportPageCount = 1,
                key = { idx -> ids.getOrNull(idx)?.toLong() ?: -1L },
                modifier = Modifier.fillMaxSize(),
            ) { pageIdx ->
                val mediaId = ids[pageIdx]
                val detail: FfiMediaDetail? = state.spotlightDetails[mediaId]
                val cardFallback = remember(state.home, mediaId) {
                    state.home?.shelves?.firstNotNullOfOrNull { s ->
                        s.cards.firstOrNull { it.id == mediaId }
                    }
                }

                val bannerUrl = detail?.bannerUrl
                val card = detail?.card ?: cardFallback
                val coverUrl = card?.coverUrl ?: cardFallback?.coverUrl
                val imgMediaId = if (bannerUrl != null) syntheticMediaId(bannerUrl) else mediaId
                val imgVariant = when {
                    bannerUrl != null -> FfiImageVariant.BANNER
                    coverUrl != null -> FfiImageVariant.COVER
                    else -> FfiImageVariant.THUMB
                }
                val imgUrl = bannerUrl ?: coverUrl ?: card?.thumbUrl
                val cached = state.imageVariantPaths[imgMediaId to imgVariant]

                val rawTitle = card?.title ?: "Aniwatch"
                val title = pickTitle(state.settings.preferRussianTitles, rawTitle, detail?.russianTitle ?: card?.russianTitle)
                val malId = card?.malId
                val meta = remember(card) {
                    card?.let {
                        val score = scoreText(it.score)?.let { value -> "★ $value" }
                        val line = metaLine(it.year, it.episodes, it.format)
                        listOfNotNull(score, line.takeIf(String::isNotEmpty)).joinToString("  ·  ")
                    }.orEmpty()
                }

                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .clickable { onOpenMedia(mediaId, malId, rawTitle) },
                ) {
                    val fallbackUrl = coverUrl ?: card?.thumbUrl
                    val fallbackVariant = card?.posterVariant ?: FfiImageVariant.THUMB
                    LocalBlobImage(
                        mediaId = imgMediaId,
                        variant = imgVariant,
                        url = imgUrl,
                        cachedPath = cached,
                        resolveImage = resolveImage,
                        contentDescription = title,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier.fillMaxSize(),
                        placeholder = {
                            Box(Modifier.fillMaxSize().background(pal.tile1)) {
                                if (bannerUrl != null && fallbackUrl != null) {
                                    LocalBlobImage(
                                        mediaId = mediaId,
                                        variant = fallbackVariant,
                                        url = fallbackUrl,
                                        cachedPath = state.imageVariantPaths[mediaId to fallbackVariant],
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
                    // Top status bar scrim for white icons + floating bar
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(110.dp)
                            .background(
                                Brush.verticalGradient(
                                    listOf(Color.Black.copy(alpha = 0.56f), Color.Transparent),
                                ),
                            ),
                    )
                    // Bottom dissolve into canvas
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(260.dp)
                            .align(Alignment.BottomCenter)
                            .background(
                                Brush.verticalGradient(
                                    0.0f to Color.Transparent,
                                    0.45f to pal.canvas.copy(alpha = 0.84f),
                                    1.0f to pal.canvas,
                                ),
                            ),
                    )

                    Column(
                        modifier = Modifier
                            .align(Alignment.BottomStart)
                            .fillMaxWidth()
                            .padding(horizontal = Space.MD.dp, vertical = Space.MD.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = title,
                            style = AniType.heroDisplay,
                            color = pal.ink,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                        if (meta.isNotEmpty()) {
                            Text(
                                text = meta,
                                style = AniType.captionStrong,
                                color = pal.inkSecondary,
                            )
                        }
                        PrimaryButton(
                            label = "Подробнее",
                            icon = Icons.Default.Info,
                            onClick = { onOpenMedia(mediaId, malId, rawTitle) },
                        )
                    }
                }
            }
        }

        // Top overlay bar clearing system status bar
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .windowInsetsPadding(WindowInsets.statusBars)
                .padding(horizontal = Space.MD.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "Aniwatch",
                    style = AniType.tagline,
                    color = Color.White,
                )
                val netPill = when {
                    !state.netHealth.online -> "Офлайн" to pal.red
                    state.netHealth.anilistBlocked -> "Shikimori" to pal.orange
                    state.netHealth.anilistRateLimited -> "Лимит" to pal.orange
                    state.home?.fromCache == true -> "Кэш" to Color.Black
                    else -> null
                }
                netPill?.let { (txt, col) ->
                    Text(
                        text = txt,
                        style = AniType.finePrint,
                        color = Color.White,
                        modifier = Modifier
                            .clip(RoundedCornerShape(50))
                            .background(col.copy(alpha = 0.78f))
                            .padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                IconAction(
                    icon = Icons.Default.Search,
                    contentDescription = "Поиск",
                    onClick = onQuickSearch,
                    tint = Color.White,
                    background = Color.Black.copy(alpha = 0.34f),
                )
                IconAction(
                    icon = Icons.Default.Refresh,
                    contentDescription = "Обновить",
                    onClick = onRefresh,
                    tint = Color.White,
                    background = Color.Black.copy(alpha = 0.34f),
                )
            }
        }

        // Pager indicator dots
        if (ids.size > 1) {
            Row(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(end = Space.MD.dp, bottom = 37.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                repeat(ids.size) { i ->
                    val active = i == pagerState.currentPage
                    Box(
                        modifier = Modifier
                            .size(width = if (active) 18.dp else 6.dp, height = 6.dp)
                            .clip(CircleShape)
                            .background(if (active) pal.link else pal.inkMuted.copy(alpha = 0.4f)),
                    )
                }
            }
        }
    }
}
