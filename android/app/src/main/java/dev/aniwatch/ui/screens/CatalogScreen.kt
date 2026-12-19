package dev.aniwatch.ui.screens

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import dev.aniwatch.core.posterVariant
import dev.aniwatch.core.AniwatchUiState
import dev.aniwatch.ui.components.AniChip
import dev.aniwatch.ui.components.AniSearchField
import dev.aniwatch.ui.components.EmptyState
import dev.aniwatch.ui.components.LoadingBox
import dev.aniwatch.ui.components.MediaCardItem
import dev.aniwatch.ui.util.posterColumns
import dev.aniwatch.ui.components.PrimaryButton
import dev.aniwatch.ui.components.ScreenHeader
import dev.aniwatch.ui.components.SecondaryButton
import dev.aniwatch.ui.components.SegmentedControl
import dev.aniwatch.ui.components.TagPill
import dev.aniwatch.ui.theme.AniType
import dev.aniwatch.ui.theme.LocalPalette
import dev.aniwatch.ui.theme.Radius
import dev.aniwatch.ui.theme.Space
import dev.aniwatch.ui.util.GenreLabelsRu
import dev.aniwatch.ui.util.formatLabel
import dev.aniwatch.ui.util.genreLabelRu
import dev.aniwatch.ui.util.seasonLabel
import uniffi.aniwatch_ffi.FfiCatalogSort
import uniffi.aniwatch_ffi.FfiImageVariant
import uniffi.aniwatch_ffi.FfiMediaCard
import uniffi.aniwatch_ffi.FfiMediaFormat
import uniffi.aniwatch_ffi.FfiMediaSeason
import uniffi.aniwatch_ffi.FfiWatchStatus

private val SortOptions = listOf(
    FfiCatalogSort.POPULARITY to "Популярные",
    FfiCatalogSort.TRENDING to "В тренде",
    FfiCatalogSort.SCORE to "Рейтинг",
    FfiCatalogSort.NEWEST to "Новинки",
)

private val FormatOptions = listOf(
    FfiMediaFormat.TV to "ТВ-сериал",
    FfiMediaFormat.MOVIE to "Фильм",
    FfiMediaFormat.OVA to "OVA",
    FfiMediaFormat.ONA to "ONA",
    FfiMediaFormat.SPECIAL to "Спецвыпуск",
)

private val SeasonOptions = listOf(
    FfiMediaSeason.WINTER to "Зима",
    FfiMediaSeason.SPRING to "Весна",
    FfiMediaSeason.SUMMER to "Лето",
    FfiMediaSeason.FALL to "Осень",
)

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun CatalogScreen(
    state: AniwatchUiState,
    requestSearchFocus: Boolean,
    onSearchFocusConsumed: () -> Unit,
    onQueryChange: (String, Boolean) -> Unit,
    onUpdateFilters: (
        FfiCatalogSort,
        FfiMediaFormat?,
        FfiMediaSeason?,
        UShort?,
        List<String>,
        String?,
        Boolean,
    ) -> Unit,
    onResetFilters: () -> Unit,
    onLoadNextPage: () -> Unit,
    onReportViewport: (UShort, Int, Int, List<FfiMediaCard>) -> Unit,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onOpenMedia: (FfiMediaCard) -> Unit,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    val searchFocusRequester = remember { FocusRequester() }
    var filtersSheetOpen by remember { mutableStateOf(false) }

    LaunchedEffect(requestSearchFocus) {
        if (requestSearchFocus) {
            searchFocusRequester.requestFocus()
            keyboard?.show()
            onSearchFocusConsumed()
        }
    }

    val cards = remember(state.searchCards, state.hideCompleted, state.collection) {
        if (!state.hideCompleted) {
            state.searchCards
        } else {
            val completed = state.collection.asSequence()
                .filter { it.status == FfiWatchStatus.COMPLETED }
                .mapTo(HashSet()) { it.mediaId }
            state.searchCards.filterNot { it.id in completed }
        }
    }

    val activeFilterCount = (if (state.searchFormat != null) 1 else 0) +
        (if (state.searchSeason != null) 1 else 0) +
        (if (state.searchYear != null) 1 else 0) +
        state.searchGenres.size +
        (if (state.searchStudio != null) 1 else 0) +
        (if (state.hideCompleted) 1 else 0)

    val gridState = rememberLazyGridState()
    val results = state.searchResults
    LaunchedEffect(gridState, cards, results) {
        if (cards.isEmpty()) {
            if (results?.hasMore == true) onLoadNextPage()
            return@LaunchedEffect
        }
        snapshotFlow {
            val visible = gridState.layoutInfo.visibleItemsInfo
            val first = visible.firstOrNull()?.index
            val last = visible.lastOrNull { it.index < cards.size }?.index
            if (first == null || last == null) null else first..last
        }.collect { range ->
            if (range != null) {
                onReportViewport(100u, range.first, range.last - range.first + 1, cards)
                if (range.last >= cards.size - 4 && results?.hasMore == true) onLoadNextPage()
            }
        }
    }

    // Dismiss keyboard when scrolling results
    LaunchedEffect(gridState.isScrollInProgress) {
        if (gridState.isScrollInProgress) {
            focusManager.clearFocus()
            keyboard?.hide()
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(pal.canvas)
            .imePadding(),
    ) {
        ScreenHeader(
            title = "Каталог",
            trailing = {
                if (!state.netHealth.online) {
                    TagPill("Офлайн", color = pal.red)
                } else if (state.netHealth.anilistBlocked) {
                    TagPill("Shikimori", color = pal.orange)
                } else if (state.netHealth.anilistRateLimited) {
                    TagPill("Лимит API", color = pal.orange)
                }
            },
        )

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = Space.MD.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            AniSearchField(
                value = state.searchQuery,
                onValueChange = { onQueryChange(it, false) },
                hint = "Поиск аниме…",
                onSearch = {
                    onQueryChange(state.searchQuery, true)
                    focusManager.clearFocus()
                    keyboard?.hide()
                },
                focusRequester = searchFocusRequester,
                modifier = Modifier.weight(1f),
            )
            val filterShape = RoundedCornerShape(50)
            Row(
                modifier = Modifier
                    .heightIn(min = 48.dp)
                    .clip(filterShape)
                    .background(if (activeFilterCount > 0) pal.accent else pal.surfacePearl)
                    .border(
                        BorderStroke(1.dp, if (activeFilterCount > 0) pal.accent else pal.hairline),
                        filterShape,
                    )
                    .clickable {
                        focusManager.clearFocus()
                        keyboard?.hide()
                        filtersSheetOpen = true
                    }
                    .padding(horizontal = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    Icons.Default.Tune,
                    contentDescription = "Фильтры",
                    tint = if (activeFilterCount > 0) pal.onAccent else pal.ink,
                    modifier = Modifier.size(18.dp),
                )
                if (activeFilterCount > 0) {
                    Text(
                        activeFilterCount.toString(),
                        style = AniType.captionStrong,
                        color = pal.onAccent,
                    )
                }
            }
        }

        Spacer(Modifier.height(10.dp))

        val sortIdx = SortOptions.indexOfFirst { it.first == state.searchSort }.coerceAtLeast(0)
        SegmentedControl(
            options = SortOptions.map { it.second },
            selectedIndex = sortIdx,
            onSelect = { idx ->
                onUpdateFilters(
                    SortOptions[idx].first,
                    state.searchFormat,
                    state.searchSeason,
                    state.searchYear,
                    state.searchGenres,
                    state.searchStudio,
                    state.hideCompleted,
                )
            },
            modifier = Modifier.padding(horizontal = Space.MD.dp),
        )

        if (activeFilterCount > 0) {
            Spacer(Modifier.height(8.dp))
            LazyRow(
                contentPadding = PaddingValues(horizontal = Space.MD.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                state.searchStudio?.let { studio ->
                    item(key = "act_studio") {
                        AniChip(
                            label = "Студия: $studio ✕",
                            selected = true,
                            onClick = {
                                onUpdateFilters(
                                    state.searchSort,
                                    state.searchFormat,
                                    state.searchSeason,
                                    state.searchYear,
                                    state.searchGenres,
                                    null,
                                    state.hideCompleted,
                                )
                            },
                        )
                    }
                }
                state.searchFormat?.let { fmt ->
                    item(key = "act_fmt") {
                        AniChip(
                            label = "${formatLabel(fmt)} ✕",
                            selected = true,
                            onClick = {
                                onUpdateFilters(state.searchSort, null, state.searchSeason, state.searchYear, state.searchGenres, state.searchStudio, state.hideCompleted)
                            },
                        )
                    }
                }
                state.searchSeason?.let { ssn ->
                    item(key = "act_ssn") {
                        AniChip(
                            label = "${seasonLabel(ssn)} ✕",
                            selected = true,
                            onClick = {
                                onUpdateFilters(state.searchSort, state.searchFormat, null, state.searchYear, state.searchGenres, state.searchStudio, state.hideCompleted)
                            },
                        )
                    }
                }
                state.searchYear?.let { yr ->
                    item(key = "act_yr") {
                        AniChip(
                            label = "$yr ✕",
                            selected = true,
                            onClick = {
                                onUpdateFilters(state.searchSort, state.searchFormat, state.searchSeason, null, state.searchGenres, state.searchStudio, state.hideCompleted)
                            },
                        )
                    }
                }
                items(state.searchGenres, key = { "act_g_$it" }) { genre ->
                    AniChip(
                        label = "${genreLabelRu(genre)} ✕",
                        selected = true,
                        onClick = {
                            onUpdateFilters(
                                state.searchSort,
                                state.searchFormat,
                                state.searchSeason,
                                state.searchYear,
                                state.searchGenres - genre,
                                state.searchStudio,
                                state.hideCompleted,
                            )
                        },
                    )
                }
                if (state.hideCompleted) {
                    item(key = "act_hide") {
                        AniChip(
                            label = "Скрыть просмотренные ✕",
                            selected = true,
                            onClick = {
                                onUpdateFilters(state.searchSort, state.searchFormat, state.searchSeason, state.searchYear, state.searchGenres, state.searchStudio, false)
                            },
                        )
                    }
                }
                item(key = "act_clear") {
                    AniChip(label = "Сбросить все", selected = false, onClick = onResetFilters)
                }
            }
        }

        Spacer(Modifier.height(8.dp))

        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            val cols = posterColumns(maxWidth.value - 2 * Space.MD)
            if (cards.isEmpty() && !state.searchLoading) {
                EmptyState(
                    title = "Ничего не найдено",
                    subtitle = "Попробуйте изменить запрос или сбросить фильтры.",
                )
            } else {
                LazyVerticalGrid(
                    state = gridState,
                    columns = GridCells.Fixed(cols),
                    contentPadding = PaddingValues(
                        start = Space.MD.dp,
                        end = Space.MD.dp,
                        top = 4.dp,
                        bottom = 110.dp,
                    ),
                    verticalArrangement = Arrangement.spacedBy(Space.MD.dp),
                    horizontalArrangement = Arrangement.spacedBy(Space.SM.dp),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    items(items = cards, key = { it.id.toLong() }) { card ->
                        MediaCardItem(
                            card = card,
                            preferRussian = state.settings.preferRussianTitles,
                            cachedPath = state.imageVariantPaths[card.id to card.posterVariant],
                            resolveImage = resolveImage,
                            onClick = { onOpenMedia(card) },
                        )
                    }
                    if (state.searchLoading) {
                        item(key = "catalog_loading", span = { GridItemSpan(cols) }) {
                            LoadingBox()
                        }
                    }
                    item(key = "catalog_nav_spacer", span = { GridItemSpan(cols) }) {
                        Spacer(Modifier.windowInsetsPadding(WindowInsets.navigationBars))
                    }
                }
            }
        }
    }

    if (filtersSheetOpen) {
        CatalogFilterSheet(
            state = state,
            onDismiss = { filtersSheetOpen = false },
            onApply = { fmt, ssn, year, genres, studio, hide ->
                filtersSheetOpen = false
                onUpdateFilters(state.searchSort, fmt, ssn, year, genres, studio, hide)
            },
            onReset = {
                filtersSheetOpen = false
                onResetFilters()
            },
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
private fun CatalogFilterSheet(
    state: AniwatchUiState,
    onDismiss: () -> Unit,
    onApply: (FfiMediaFormat?, FfiMediaSeason?, UShort?, List<String>, String?, Boolean) -> Unit,
    onReset: () -> Unit,
) {
    val pal = LocalPalette.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var format by remember(state.searchFormat) { mutableStateOf(state.searchFormat) }
    var season by remember(state.searchSeason) { mutableStateOf(state.searchSeason) }
    var yearText by remember(state.searchYear) { mutableStateOf(state.searchYear?.toString().orEmpty()) }
    var genres by remember(state.searchGenres) { mutableStateOf(state.searchGenres) }
    var studio by remember(state.searchStudio) { mutableStateOf(state.searchStudio) }
    var hideCompleted by remember(state.hideCompleted) { mutableStateOf(state.hideCompleted) }
    val focusManager = LocalFocusManager.current

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = pal.surfaceCard,
        contentColor = pal.ink,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .imePadding()
                .padding(horizontal = Space.MD.dp)
                .padding(bottom = Space.LG.dp),
            verticalArrangement = Arrangement.spacedBy(Space.MD.dp),
        ) {
            Text("Фильтры", style = AniType.displayMd, color = pal.ink)

            studio?.let { s ->
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("Студия", style = AniType.captionStrong, color = pal.inkMuted)
                    AniChip(
                        label = "$s ✕",
                        selected = true,
                        onClick = { studio = null },
                    )
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Формат", style = AniType.captionStrong, color = pal.inkMuted)
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    FormatOptions.forEach { (fmt, label) ->
                        AniChip(
                            label = label,
                            selected = format == fmt,
                            onClick = { format = if (format == fmt) null else fmt },
                        )
                    }
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Сезон", style = AniType.captionStrong, color = pal.inkMuted)
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    SeasonOptions.forEach { (ssn, label) ->
                        AniChip(
                            label = label,
                            selected = season == ssn,
                            onClick = { season = if (season == ssn) null else ssn },
                        )
                    }
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Год", style = AniType.captionStrong, color = pal.inkMuted)
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    val currentYear = remember { java.time.Year.now().value }
                    repeat(5) { offset ->
                        val yr = (currentYear - offset).toString()
                        AniChip(
                            label = yr,
                            selected = yearText == yr,
                            onClick = { yearText = if (yearText == yr) "" else yr },
                        )
                    }
                }
                OutlinedTextField(
                    value = yearText,
                    onValueChange = { raw ->
                        yearText = raw.filter(Char::isDigit).take(4)
                    },
                    placeholder = { Text("Например: 2025") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(
                        keyboardType = KeyboardType.Number,
                        imeAction = ImeAction.Done,
                    ),
                    keyboardActions = KeyboardActions(onDone = { focusManager.clearFocus() }),
                    shape = RoundedCornerShape(Radius.MD.dp),
                    modifier = Modifier.fillMaxWidth(),
                )
            }

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Жанры", style = AniType.captionStrong, color = pal.inkMuted)
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    GenreLabelsRu.forEach { (en, ru) ->
                        val active = genres.contains(en)
                        AniChip(
                            label = ru,
                            selected = active,
                            onClick = {
                                genres = if (active) genres - en else genres + en
                            },
                        )
                    }
                    if (!state.settings.censorshipEnabled) {
                        val active = genres.contains("Hentai")
                        AniChip(
                            label = "Хентай",
                            selected = active,
                            onClick = {
                                genres = if (active) genres - "Hentai" else genres + "Hentai"
                            },
                        )
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("Скрыть просмотренные", style = AniType.body, color = pal.ink)
                Switch(checked = hideCompleted, onCheckedChange = { hideCompleted = it })
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                SecondaryButton(
                    label = "Сбросить",
                    onClick = onReset,
                    modifier = Modifier.weight(1f),
                )
                PrimaryButton(
                    label = "Применить",
                    onClick = {
                        val parsedYear = yearText.toIntOrNull()?.takeIf { it in 1960..2100 }?.toUShort()
                        onApply(format, season, parsedYear, genres, studio, hideCompleted)
                    },
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}
