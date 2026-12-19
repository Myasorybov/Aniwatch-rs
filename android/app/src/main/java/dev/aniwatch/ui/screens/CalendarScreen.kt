package dev.aniwatch.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aniwatch.core.AniwatchUiState
import dev.aniwatch.ui.components.AniChip
import dev.aniwatch.ui.components.AniSearchField
import dev.aniwatch.ui.components.AppCard
import dev.aniwatch.ui.components.EmptyState
import dev.aniwatch.ui.components.IconAction
import dev.aniwatch.ui.components.LoadingBox
import dev.aniwatch.ui.components.LocalBlobImage
import dev.aniwatch.ui.components.ScreenHeader
import dev.aniwatch.ui.components.SegmentedControl
import dev.aniwatch.ui.components.TagPill
import dev.aniwatch.ui.theme.AniType
import dev.aniwatch.ui.theme.LocalPalette
import dev.aniwatch.ui.theme.Radius
import dev.aniwatch.ui.theme.Space
import dev.aniwatch.ui.util.DayLabelsRu
import dev.aniwatch.ui.util.formatCountdown
import dev.aniwatch.ui.util.pickTitle
import dev.aniwatch.ui.util.timeHm
import dev.aniwatch.ui.util.weekdayIndex
import java.time.LocalDate
import uniffi.aniwatch_ffi.FfiImageVariant
import uniffi.aniwatch_ffi.FfiWatchStatus

@Composable
fun CalendarScreen(
    state: AniwatchUiState,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onRefresh: () -> Unit,
    onOpenMedia: (UInt, String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    var selectedDay by remember {
        mutableIntStateOf(LocalDate.now().dayOfWeek.value - 1)
    }
    var onlyMine by remember { mutableStateOf(false) }
    var searchQuery by remember { mutableStateOf("") }

    val nowSecs = remember(state.airing, selectedDay) { System.currentTimeMillis() / 1000L }
    val myMediaIds = remember(state.collection) {
        state.collection
            .asSequence()
            .filter { it.status != FfiWatchStatus.DROPPED }
            .mapTo(HashSet()) { it.mediaId }
    }
    val dayEntries = remember(state.airing, selectedDay, onlyMine, myMediaIds, searchQuery, state.settings.preferRussianTitles) {
        val q = searchQuery.trim().lowercase()
        state.airing.filter { entry ->
            if (weekdayIndex(entry.airingAtSec) != selectedDay) return@filter false
            if (onlyMine && entry.mediaId !in myMediaIds) return@filter false
            if (q.isNotEmpty()) {
                val title = pickTitle(state.settings.preferRussianTitles, entry.title, entry.russianTitle)
                if (!title.lowercase().contains(q) && !entry.title.lowercase().contains(q)) {
                    return@filter false
                }
            }
            true
        }
    }

    Column(modifier = modifier.fillMaxSize().background(pal.canvas)) {
        ScreenHeader(
            title = "Календарь",
            subtitle = "Расписание онгоингов по дням недели",
            trailing = {
                IconAction(
                    icon = Icons.Default.Refresh,
                    contentDescription = "Обновить расписание",
                    onClick = onRefresh,
                )
            },
        )

        SegmentedControl(
            options = DayLabelsRu,
            selectedIndex = selectedDay,
            onSelect = { selectedDay = it },
            modifier = Modifier.padding(horizontal = Space.MD.dp),
        )
        Spacer(Modifier.height(Space.SM.dp))
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = Space.MD.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            AniChip(
                label = "Только мои",
                selected = onlyMine,
                onClick = { onlyMine = !onlyMine },
            )
            AniSearchField(
                value = searchQuery,
                onValueChange = { searchQuery = it },
                hint = "Поиск…",
                modifier = Modifier.weight(1f),
            )
        }
        Spacer(Modifier.height(Space.SM.dp))

        if (state.airingLoading && state.airing.isEmpty()) {
            LoadingBox(label = "Загрузка расписания…")
        } else if (dayEntries.isEmpty()) {
            EmptyState(
                title = if (onlyMine || searchQuery.isNotBlank()) {
                    "Ничего не найдено"
                } else {
                    "На этот день выходов не запланировано"
                },
                subtitle = if (onlyMine || searchQuery.isNotBlank()) {
                    "Попробуйте сбросить фильтр «Только мои» или изменить запрос."
                } else {
                    "Выберите другой день недели или обновите расписание."
                },
            )
        } else {
            LazyColumn(
                modifier = Modifier.weight(1f),
                contentPadding = PaddingValues(
                    start = Space.MD.dp,
                    end = Space.MD.dp,
                    top = 6.dp,
                    bottom = 110.dp,
                ),
                verticalArrangement = Arrangement.spacedBy(Space.SM.dp),
            ) {
                items(
                    items = dayEntries,
                    key = { "${it.mediaId}:${it.episode}" },
                ) { entry ->
                    val title = pickTitle(state.settings.preferRussianTitles, entry.title, entry.russianTitle)
                    val countdown = formatCountdown(entry.airingAtSec, nowSecs)
                    val isAired = entry.airingAtSec <= nowSecs
                    val timeStr = timeHm(entry.airingAtSec)

                    AppCard(onClick = { onOpenMedia(entry.mediaId, title) }) {
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(10.dp),
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            LocalBlobImage(
                                mediaId = entry.mediaId,
                                variant = FfiImageVariant.THUMB,
                                url = entry.thumbUrl,
                                cachedPath = state.imageVariantPaths[entry.mediaId to FfiImageVariant.THUMB],
                                resolveImage = resolveImage,
                                contentDescription = title,
                                modifier = Modifier
                                    .width(48.dp)
                                    .height(68.dp)
                                    .clip(RoundedCornerShape(Radius.SM.dp)),
                            )
                            Column(
                                modifier = Modifier.weight(1f),
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Text(
                                    text = title,
                                    style = AniType.bodyStrong,
                                    color = pal.ink,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                Text(
                                    text = "Серия ${entry.episode}  ·  $timeStr",
                                    style = AniType.caption,
                                    color = pal.inkMuted,
                                )
                            }
                            TagPill(
                                text = countdown,
                                color = if (isAired) pal.green else pal.accent,
                            )
                        }
                    }
                }
                item(key = "calendar_nav_spacer") {
                    Spacer(Modifier.windowInsetsPadding(WindowInsets.navigationBars))
                }
            }
        }
    }
}
