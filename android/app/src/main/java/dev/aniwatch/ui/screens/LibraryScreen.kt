package dev.aniwatch.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.DeleteOutline
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Share
import androidx.compose.material.icons.filled.SwapVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import dev.aniwatch.ui.components.LocalBlobImage
import dev.aniwatch.ui.components.PrimaryButton
import dev.aniwatch.ui.components.ScreenHeader
import dev.aniwatch.ui.components.SecondaryButton
import dev.aniwatch.ui.components.SegmentedControl
import dev.aniwatch.ui.theme.AniType
import dev.aniwatch.ui.theme.LocalPalette
import dev.aniwatch.ui.theme.Radius
import dev.aniwatch.ui.theme.Space
import dev.aniwatch.ui.util.formatBytes
import dev.aniwatch.ui.util.formatClock
import dev.aniwatch.ui.util.formatRelativeTime
import dev.aniwatch.ui.util.pickTitle
import dev.aniwatch.ui.util.watchStatusLabel
import uniffi.aniwatch_ffi.FfiCollectionItem
import uniffi.aniwatch_ffi.FfiDownloadStatus
import uniffi.aniwatch_ffi.FfiDownloadedEpisode
import uniffi.aniwatch_ffi.FfiImageVariant
import uniffi.aniwatch_ffi.FfiWatchHistoryEntry
import uniffi.aniwatch_ffi.FfiWatchStatus

private val LibraryTabs = listOf("История", "Списки", "Загрузки", "Статистика")
private val StatusOrder = listOf(
    FfiWatchStatus.WATCHING,
    FfiWatchStatus.REPEATING,
    FfiWatchStatus.PLANNING,
    FfiWatchStatus.COMPLETED,
    FfiWatchStatus.PAUSED,
    FfiWatchStatus.DROPPED,
)

@Composable
fun LibraryScreen(
    state: AniwatchUiState,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onIncrementProgress: (FfiCollectionItem) -> Unit,
    onDeleteCollection: (UInt) -> Unit,
    onOpenMedia: (UInt, UInt?, String) -> Unit,
    onPlayOffline: (FfiDownloadedEpisode) -> Unit,
    onCancelDownload: (UInt, UShort) -> Unit,
    onRetryDownload: (UInt, UShort) -> Unit,
    onDeleteDownload: (UInt, UShort) -> Unit,
    onShareCollection: (String, FfiWatchStatus?) -> Unit,
    onOpenMagicLink: (String) -> Unit,
    onContinueHistory: (FfiWatchHistoryEntry, String) -> Unit = { entry, title -> onOpenMedia(entry.mediaId, null, title) },
    onDeleteHistoryItem: (UInt, UShort) -> Unit = { _, _ -> },
    onClearHistory: () -> Unit = {},
    onBatchSetStatus: (List<UInt>, FfiWatchStatus) -> Unit = { _, _ -> },
    onBatchDelete: (List<UInt>) -> Unit = {},
    onSetMediaTags: (UInt, List<String>) -> Unit = { _, _ -> },
    onRefreshInsights: () -> Unit = {},
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    var activeTab by remember { mutableIntStateOf(0) }

    Column(modifier = modifier.fillMaxSize().background(pal.canvas)) {
        ScreenHeader("Библиотека")
        SegmentedControl(
            options = LibraryTabs,
            selectedIndex = activeTab,
            onSelect = { activeTab = it },
            modifier = Modifier.padding(horizontal = Space.MD.dp),
        )
        Spacer(Modifier.height(Space.SM.dp))

        when (activeTab) {
            0 -> HistoryTab(
                state = state,
                resolveImage = resolveImage,
                onOpenMedia = onOpenMedia,
                onContinueHistory = onContinueHistory,
                onDeleteHistoryItem = onDeleteHistoryItem,
                onClearHistory = onClearHistory,
                modifier = Modifier.weight(1f),
            )
            1 -> ListsTab(
                state = state,
                resolveImage = resolveImage,
                onIncrementProgress = onIncrementProgress,
                onDeleteCollection = onDeleteCollection,
                onOpenMedia = onOpenMedia,
                onShareCollection = onShareCollection,
                onOpenMagicLink = onOpenMagicLink,
                onBatchSetStatus = onBatchSetStatus,
                onBatchDelete = onBatchDelete,
                onSetMediaTags = onSetMediaTags,
                modifier = Modifier.weight(1f),
            )
            2 -> DownloadsTab(
                state = state,
                resolveImage = resolveImage,
                onOpenMedia = onOpenMedia,
                onPlayOffline = onPlayOffline,
                onCancelDownload = onCancelDownload,
                onRetryDownload = onRetryDownload,
                onDeleteDownload = onDeleteDownload,
                modifier = Modifier.weight(1f),
            )
            else -> StatsTab(state = state, onRefreshInsights = onRefreshInsights, modifier = Modifier.weight(1f))
        }
    }
}

@Composable
private fun ListsTab(
    state: AniwatchUiState,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onIncrementProgress: (FfiCollectionItem) -> Unit,
    onDeleteCollection: (UInt) -> Unit,
    onOpenMedia: (UInt, UInt?, String) -> Unit,
    onShareCollection: (String, FfiWatchStatus?) -> Unit,
    onOpenMagicLink: (String) -> Unit,
    onBatchSetStatus: (List<UInt>, FfiWatchStatus) -> Unit,
    onBatchDelete: (List<UInt>) -> Unit,
    onSetMediaTags: (UInt, List<String>) -> Unit,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    var selectedStatus by remember { mutableStateOf(FfiWatchStatus.WATCHING) }
    var sortByTitle by remember { mutableStateOf(false) }
    var listQuery by remember { mutableStateOf("") }
    var activeTag by remember { mutableStateOf<String?>(null) }
    var batchMode by remember { mutableStateOf(false) }
    var batchSelected by remember { mutableStateOf(setOf<UInt>()) }
    var tagDialogFor by remember { mutableStateOf<UInt?>(null) }
    var tagInput by remember { mutableStateOf("") }
    var linkDialogOpen by remember { mutableStateOf(false) }
    var linkInput by remember { mutableStateOf("") }
    val listState = rememberLazyListState()

    val allTags = remember(state.collectionTags) {
        state.collectionTags.values.flatten().distinct().sorted()
    }
    val counts = remember(state.collection) {
        state.collection.groupingBy { it.status }.eachCount()
    }
    val filtered = remember(state.collection, selectedStatus, sortByTitle, listQuery, activeTag, state.collectionTags, state.settings.preferRussianTitles) {
        val q = listQuery.trim().lowercase()
        val base = state.collection.filter { item ->
            if (item.status != selectedStatus) return@filter false
            if (activeTag != null && state.collectionTags[item.mediaId]?.contains(activeTag) != true) return@filter false
            if (q.isEmpty()) return@filter true
            val title = pickTitle(state.settings.preferRussianTitles, item.title, item.russianTitle)
            title.lowercase().contains(q) || item.title.lowercase().contains(q)
        }
        if (sortByTitle) {
            base.sortedBy {
                pickTitle(state.settings.preferRussianTitles, it.title, it.russianTitle).lowercase()
            }
        } else {
            base.sortedByDescending { it.updatedAtMs }
        }
    }

    Column(modifier = modifier.fillMaxSize()) {
        LazyRow(
            contentPadding = PaddingValues(horizontal = Space.MD.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            items(StatusOrder, key = { it.name }) { st ->
                val count = counts[st] ?: 0
                val label = if (count > 0) "${watchStatusLabel(st)} ($count)" else watchStatusLabel(st)
                AniChip(
                    label = label,
                    selected = selectedStatus == st,
                    onClick = { selectedStatus = st },
                )
            }
            item(key = "list_sort") {
                AniChip(
                    label = if (sortByTitle) "По названию" else "Недавние",
                    selected = sortByTitle,
                    leading = Icons.Default.SwapVert,
                    onClick = { sortByTitle = !sortByTitle },
                )
            }
            if (filtered.isNotEmpty()) {
                item(key = "list_share") {
                    AniChip(
                        label = "Поделиться",
                        selected = false,
                        leading = Icons.Default.Share,
                        onClick = {
                            onShareCollection(watchStatusLabel(selectedStatus), selectedStatus)
                        },
                    )
                }
            }
            item(key = "list_open_link") {
                AniChip(
                    label = "Открыть ссылку",
                    selected = false,
                    leading = Icons.Default.Link,
                    onClick = { linkDialogOpen = true },
                )
            }
        }

        AniSearchField(
            value = listQuery,
            onValueChange = { listQuery = it },
            hint = "Поиск в списке…",
            modifier = Modifier.padding(horizontal = Space.MD.dp, vertical = 4.dp),
        )
        LazyRow(
            contentPadding = PaddingValues(horizontal = Space.MD.dp, vertical = 2.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            item(key = "batch_toggle") {
                AniChip(
                    label = if (batchMode) "Готово" else "Выбрать",
                    selected = batchMode,
                    onClick = {
                        batchMode = !batchMode
                        if (!batchMode) batchSelected = emptySet()
                    },
                )
            }
            if (batchMode && batchSelected.isNotEmpty()) {
                item(key = "batch_complete") {
                    AniChip(
                        label = "Просмотрено (${batchSelected.size})",
                        selected = false,
                        onClick = {
                            onBatchSetStatus(batchSelected.toList(), FfiWatchStatus.COMPLETED)
                            batchSelected = emptySet()
                            batchMode = false
                        },
                    )
                }
                item(key = "batch_delete") {
                    AniChip(
                        label = "Удалить (${batchSelected.size})",
                        selected = false,
                        onClick = {
                            onBatchDelete(batchSelected.toList())
                            batchSelected = emptySet()
                            batchMode = false
                        },
                    )
                }
            }
            items(allTags.take(10), key = { "tag_$it" }) { tag ->
                AniChip(
                    label = "#$tag",
                    selected = activeTag == tag,
                    onClick = { activeTag = if (activeTag == tag) null else tag },
                )
            }
        }
        val editingId = tagDialogFor
        if (editingId != null) {
            val curTags = state.collectionTags[editingId].orEmpty()
            AlertDialog(
                onDismissRequest = { tagDialogFor = null },
                title = { Text("Теги тайтла") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedTextField(
                            value = tagInput,
                            onValueChange = { tagInput = it },
                            placeholder = { Text("Новый тег") },
                            singleLine = true,
                        )
                        if (curTags.isNotEmpty()) {
                            LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                items(curTags, key = { it }) { t ->
                                    AniChip(
                                        label = "$t ×",
                                        selected = true,
                                        onClick = { onSetMediaTags(editingId, curTags - t) },
                                    )
                                }
                            }
                        }
                    }
                },
                confirmButton = {
                    TextButton(
                        onClick = {
                            val trimmed = tagInput.trim()
                            if (trimmed.isNotEmpty()) {
                                onSetMediaTags(editingId, (curTags + trimmed).distinct())
                                tagInput = ""
                            }
                        },
                    ) { Text("Добавить") }
                },
                dismissButton = {
                    TextButton(onClick = { tagDialogFor = null }) { Text("Закрыть") }
                },
            )
        }

        if (linkDialogOpen) {
            AlertDialog(
                onDismissRequest = { linkDialogOpen = false },
                title = { Text("Открыть ссылку Aniwatch") },
                text = {
                    OutlinedTextField(
                        value = linkInput,
                        onValueChange = { linkInput = it },
                        placeholder = { Text("aniwatch:// или https://…") },
                        singleLine = true,
                    )
                },
                confirmButton = {
                    TextButton(
                        onClick = {
                            val raw = linkInput.trim()
                            linkDialogOpen = false
                            linkInput = ""
                            if (raw.isNotEmpty()) onOpenMagicLink(raw)
                        },
                    ) { Text("Открыть") }
                },
                dismissButton = {
                    TextButton(onClick = { linkDialogOpen = false }) { Text("Отмена") }
                },
            )
        }

        if (filtered.isEmpty()) {
            EmptyState(
                title = if (listQuery.isNotBlank()) {
                    "Ничего не найдено"
                } else {
                    "В списке «${watchStatusLabel(selectedStatus)}» пусто"
                },
                subtitle = if (listQuery.isNotBlank()) {
                    "Попробуйте изменить поисковый запрос."
                } else {
                    "Добавьте аниме со страницы тайтла, чтобы отслеживать прогресс."
                },
            )
            return@Column
        }

        LazyColumn(
            state = listState,
            modifier = Modifier.weight(1f),
            contentPadding = PaddingValues(
                start = Space.MD.dp,
                end = Space.MD.dp,
                top = 8.dp,
                bottom = 110.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(Space.SM.dp),
        ) {
            items(items = filtered, key = { it.mediaId.toLong() }) { item ->
                val title = pickTitle(state.settings.preferRussianTitles, item.title, item.russianTitle)
                val pct = item.episodes?.toInt()?.takeIf { it > 0 }?.let { total ->
                    (item.progress.toFloat() / total.toFloat()).coerceIn(0f, 1f)
                } ?: 0f

                AppCard(onClick = {
                    if (batchMode) {
                        batchSelected = if (item.mediaId in batchSelected) batchSelected - item.mediaId else batchSelected + item.mediaId
                    } else {
                        onOpenMedia(item.mediaId, item.malId, title)
                    }
                }) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(10.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        LocalBlobImage(
                            mediaId = item.mediaId,
                            variant = FfiImageVariant.THUMB,
                            url = item.thumbUrl,
                            cachedPath = state.imageVariantPaths[item.mediaId to FfiImageVariant.THUMB],
                            resolveImage = resolveImage,
                            contentDescription = title,
                            modifier = Modifier
                                .width(52.dp)
                                .height(72.dp)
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
                            val scoreSuffix = item.score?.toInt()?.takeIf { it > 0 }?.let { "  ·  ★ ${(it + 5) / 10}" } ?: ""
                            Text(
                                text = "${item.progress} / ${item.episodes?.toString() ?: "?"} эп.$scoreSuffix",
                                style = AniType.caption,
                                color = pal.inkMuted,
                            )
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(4.dp)
                                    .clip(CircleShape)
                                    .background(pal.dividerSoft),
                            ) {
                                if (pct > 0f) {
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
                        if (batchMode) {
                            Checkbox(
                                checked = item.mediaId in batchSelected,
                                onCheckedChange = { checked ->
                                    batchSelected = if (checked) batchSelected + item.mediaId else batchSelected - item.mediaId
                                },
                            )
                        } else {
                            PrimaryButton(
                                label = "+1",
                                onClick = { onIncrementProgress(item) },
                            )
                            IconAction(
                                icon = Icons.Default.Link,
                                contentDescription = "Теги",
                                onClick = {
                                    tagDialogFor = item.mediaId
                                    tagInput = ""
                                },
                                tint = pal.inkMuted,
                                modifier = Modifier.size(40.dp),
                            )
                            IconAction(
                                icon = Icons.Default.DeleteOutline,
                                contentDescription = "Удалить из списка",
                                onClick = { onDeleteCollection(item.mediaId) },
                                tint = pal.red,
                                modifier = Modifier.size(40.dp),
                            )
                        }
                    }
                }
            }
            item(key = "lists_nav_spacer") {
                Spacer(Modifier.windowInsetsPadding(WindowInsets.navigationBars))
            }
        }
    }
}

@Composable
private fun HistoryTab(
    state: AniwatchUiState,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onOpenMedia: (UInt, UInt?, String) -> Unit,
    onContinueHistory: (FfiWatchHistoryEntry, String) -> Unit,
    onDeleteHistoryItem: (UInt, UShort) -> Unit,
    onClearHistory: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    var confirmClear by remember { mutableStateOf(false) }

    if (state.watchHistory.isEmpty()) {
        EmptyState(
            title = "История просмотра пуста",
            subtitle = "Начните смотреть любое аниме — здесь появятся недавние серии.",
            modifier = modifier,
        )
        return
    }

    if (confirmClear) {
        AlertDialog(
            onDismissRequest = { confirmClear = false },
            title = { Text("Очистить историю?") },
            text = { Text("Все записи о просмотренных позициях будут удалены с этого устройства.") },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmClear = false
                        onClearHistory()
                    },
                ) { Text("Очистить", color = pal.red) }
            },
            dismissButton = {
                TextButton(onClick = { confirmClear = false }) { Text("Отмена") }
            },
        )
    }

    val nowMs = remember(state.watchHistory) { System.currentTimeMillis() }
    Column(modifier = modifier.fillMaxSize()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = Space.MD.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "Недавние (${state.watchHistory.size})",
                style = AniType.captionStrong,
                color = pal.inkMuted,
            )
            TextButton(onClick = { confirmClear = true }) {
                Text("Очистить историю", color = pal.red, style = AniType.captionStrong)
            }
        }
        LazyColumn(
            modifier = Modifier.weight(1f),
            contentPadding = PaddingValues(
                start = Space.MD.dp,
                end = Space.MD.dp,
                top = 4.dp,
                bottom = 110.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(Space.SM.dp),
        ) {
            items(
                items = state.watchHistory,
                key = { "${it.mediaId}:${it.episode}" },
            ) { entry ->
                val title = pickTitle(state.settings.preferRussianTitles, entry.title, entry.russianTitle)
                val pct = if (entry.durationSec > 0u) {
                    (entry.positionSec.toFloat() / entry.durationSec.toFloat()).coerceIn(0f, 1f)
                } else {
                    0f
                }
                val posText = "${formatClock(entry.positionSec.toLong())} / ${formatClock(entry.durationSec.toLong())}"
                val ago = formatRelativeTime(entry.updatedAtMs.toLong(), nowMs)

                AppCard(onClick = { onOpenMedia(entry.mediaId, null, title) }) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(10.dp),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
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
                                .width(50.dp)
                                .height(70.dp)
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
                                text = "Серия ${entry.episode}  ·  $posText  ·  $ago",
                                style = AniType.caption,
                                color = pal.inkMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(4.dp)
                                    .clip(CircleShape)
                                    .background(pal.dividerSoft),
                            ) {
                                if (pct > 0f) {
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
                            icon = Icons.Default.PlayArrow,
                            contentDescription = "Продолжить",
                            onClick = { onContinueHistory(entry, title) },
                            tint = pal.accent,
                            modifier = Modifier.size(40.dp),
                        )
                        IconAction(
                            icon = Icons.Default.DeleteOutline,
                            contentDescription = "Удалить из истории",
                            onClick = { onDeleteHistoryItem(entry.mediaId, entry.episode) },
                            tint = pal.red,
                            modifier = Modifier.size(40.dp),
                        )
                    }
                }
            }
            item(key = "history_nav_spacer") {
                Spacer(Modifier.windowInsetsPadding(WindowInsets.navigationBars))
            }
        }
    }
}

@Composable
private fun DownloadsTab(
    state: AniwatchUiState,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onOpenMedia: (UInt, UInt?, String) -> Unit,
    onPlayOffline: (FfiDownloadedEpisode) -> Unit,
    onCancelDownload: (UInt, UShort) -> Unit,
    onRetryDownload: (UInt, UShort) -> Unit,
    onDeleteDownload: (UInt, UShort) -> Unit,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    if (state.downloads.isEmpty()) {
        EmptyState(
            title = "Загрузок нет",
            subtitle = "Скачивайте серии на странице тайтла для офлайн-просмотра.",
            modifier = modifier,
        )
        return
    }

    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(
            start = Space.MD.dp,
            end = Space.MD.dp,
            top = 6.dp,
            bottom = 110.dp,
        ),
        verticalArrangement = Arrangement.spacedBy(Space.SM.dp),
    ) {
        items(
            items = state.downloads,
            key = { "${it.mediaId}:${it.episode}" },
        ) { dl ->
            val title = pickTitle(state.settings.preferRussianTitles, dl.mediaTitle, dl.russianTitle)
            val statusStr = when (dl.status) {
                FfiDownloadStatus.QUEUED -> "В очереди"
                FfiDownloadStatus.DOWNLOADING -> "Загрузка ${dl.progressPct}%"
                FfiDownloadStatus.COMPLETED -> "Готово (${formatBytes(dl.downloadedBytes.toLong())})"
                FfiDownloadStatus.FAILED -> dl.errorMsg ?: "Ошибка загрузки"
                FfiDownloadStatus.CANCELLED -> "Отменено"
            }
            val pct = (dl.progressPct.toFloat() / 100f).coerceIn(0f, 1f)

            AppCard(onClick = { onOpenMedia(dl.mediaId, null, title) }) {
                Column(
                    modifier = Modifier.fillMaxWidth().padding(10.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        LocalBlobImage(
                            mediaId = dl.mediaId,
                            variant = FfiImageVariant.THUMB,
                            url = dl.thumbUrl,
                            cachedPath = state.imageVariantPaths[dl.mediaId to FfiImageVariant.THUMB],
                            resolveImage = resolveImage,
                            contentDescription = title,
                            modifier = Modifier
                                .width(50.dp)
                                .height(70.dp)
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
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                text = "Серия ${dl.episode}  ·  ${dl.translationTitle}  ·  $statusStr",
                                style = AniType.caption,
                                color = if (dl.status == FfiDownloadStatus.FAILED) pal.red else pal.inkMuted,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                            if (dl.status != FfiDownloadStatus.COMPLETED) {
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .height(4.dp)
                                        .clip(CircleShape)
                                        .background(pal.dividerSoft),
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .fillMaxHeight()
                                            .fillMaxWidth(pct.coerceAtLeast(0.03f))
                                            .clip(CircleShape)
                                            .background(pal.accent),
                                    )
                                }
                            }
                        }
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        when (dl.status) {
                            FfiDownloadStatus.COMPLETED -> {
                                PrimaryButton(
                                    label = "Смотреть",
                                    icon = Icons.Default.PlayArrow,
                                    onClick = { onPlayOffline(dl) },
                                )
                            }
                            FfiDownloadStatus.QUEUED, FfiDownloadStatus.DOWNLOADING -> {
                                SecondaryButton(
                                    label = "Отмена",
                                    icon = Icons.Default.Close,
                                    onClick = { onCancelDownload(dl.mediaId, dl.episode) },
                                )
                            }
                            FfiDownloadStatus.FAILED, FfiDownloadStatus.CANCELLED -> {
                                SecondaryButton(
                                    label = "Повтор",
                                    icon = Icons.Default.Refresh,
                                    onClick = { onRetryDownload(dl.mediaId, dl.episode) },
                                )
                            }
                        }
                        IconAction(
                            icon = Icons.Default.DeleteOutline,
                            contentDescription = "Удалить загрузку",
                            onClick = { onDeleteDownload(dl.mediaId, dl.episode) },
                            tint = pal.red,
                        )
                    }
                }
            }
        }
        item(key = "downloads_nav_spacer") {
            Spacer(Modifier.windowInsetsPadding(WindowInsets.navigationBars))
        }
    }
}

@Composable
private fun StatsTab(
    state: AniwatchUiState,
    onRefreshInsights: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    if (state.collection.isEmpty()) {
        EmptyState(
            title = "Статистика пока пуста",
            subtitle = "Добавляйте тайтлы в списки, чтобы видеть прогресс и оценки.",
            modifier = modifier,
        )
        return
    }

    val totalTitles = state.collection.size
    val totalEpisodes = remember(state.collection) { state.collection.sumOf { it.progress.toInt() } }
    val avgScore = remember(state.collection) {
        val scores = state.collection.mapNotNull { it.score?.toInt() }
        if (scores.isEmpty()) "—" else "%.2f".format((scores.average() / 10.0))
    }

    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(
            start = Space.MD.dp,
            end = Space.MD.dp,
            top = 6.dp,
            bottom = 110.dp,
        ),
        verticalArrangement = Arrangement.spacedBy(Space.SM.dp),
    ) {
        item(key = "stats_kpis") {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(Space.SM.dp),
            ) {
                StatTile(
                    label = "Тайтлов",
                    value = totalTitles.toString(),
                    accentColor = pal.ink,
                    modifier = Modifier.weight(1f),
                )
                StatTile(
                    label = "Серий",
                    value = totalEpisodes.toString(),
                    accentColor = pal.ink,
                    modifier = Modifier.weight(1f),
                )
                StatTile(
                    label = "Ср. балл",
                    value = avgScore,
                    accentColor = pal.accent,
                    modifier = Modifier.weight(1f),
                )
            }
        }

        item(key = "stats_dist") {
            AppCard(Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(Space.MD.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Text("Распределение по статусам", style = AniType.bodyStrong, color = pal.ink)
                    StatusOrder.forEach { st ->
                        val count = state.collection.count { it.status == st }
                        val frac = if (totalTitles > 0) count.toFloat() / totalTitles.toFloat() else 0f
                        Row(
                            modifier = Modifier.fillMaxWidth().heightIn(min = 24.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Text(
                                text = watchStatusLabel(st),
                                style = AniType.caption,
                                color = pal.ink,
                                modifier = Modifier.width(108.dp),
                            )
                            Box(
                                modifier = Modifier
                                    .weight(1f)
                                    .height(8.dp)
                                    .clip(CircleShape)
                                    .background(pal.dividerSoft),
                            ) {
                                if (frac > 0f) {
                                    Box(
                                        modifier = Modifier
                                            .fillMaxHeight()
                                            .fillMaxWidth(frac)
                                            .clip(CircleShape)
                                            .background(pal.accent),
                                    )
                                }
                            }
                            Text(
                                text = count.toString(),
                                style = AniType.captionStrong,
                                color = pal.inkMuted,
                                modifier = Modifier.width(32.dp),
                            )
                        }
                    }
                }
            }
        }

        item(key = "stats_wrapped") {
            val ins = state.libraryInsights
            if (ins != null && (ins.topGenres.isNotEmpty() || ins.topStudios.isNotEmpty())) {
                AppCard(Modifier.fillMaxWidth()) {
                    Column(
                        modifier = Modifier.padding(Space.MD.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text("Wrapped — аналитика вкусов", style = AniType.bodyStrong, color = pal.ink)
                            TextButton(onClick = onRefreshInsights) { Text("Обновить") }
                        }
                        if (ins.topGenres.isNotEmpty()) {
                            Text("Топ жанров", style = AniType.captionStrong, color = pal.inkMuted)
                            val maxG = ins.topGenres.maxOf { it.count }.coerceAtLeast(1u).toFloat()
                            ins.topGenres.take(6).forEach { entry ->
                                Text(
                                    "${entry.label}  ·  ${entry.count}",
                                    style = AniType.caption,
                                    color = pal.ink,
                                )
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .height(6.dp)
                                        .clip(CircleShape)
                                        .background(pal.dividerSoft),
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .fillMaxHeight()
                                            .fillMaxWidth((entry.count.toFloat() / maxG).coerceIn(0.05f, 1f))
                                            .clip(CircleShape)
                                            .background(pal.accent),
                                    )
                                }
                            }
                        }
                        if (ins.topStudios.isNotEmpty()) {
                            Text("Топ студий", style = AniType.captionStrong, color = pal.inkMuted)
                            Text(
                                ins.topStudios.take(5).joinToString(" · ") { "${it.label} (${it.count})" },
                                style = AniType.caption,
                                color = pal.ink,
                            )
                        }
                        if (ins.byMonth.isNotEmpty()) {
                            Text("Активность", style = AniType.captionStrong, color = pal.inkMuted)
                            Text(
                                ins.byMonth.take(4).joinToString(" · ") { "${it.label}: ${it.count}" },
                                style = AniType.caption,
                                color = pal.ink,
                            )
                        }
                    }
                }
            }
        }

        item(key = "stats_nav_spacer") {
            Spacer(Modifier.windowInsetsPadding(WindowInsets.navigationBars))
        }
    }
}

@Composable
private fun StatTile(
    label: String,
    value: String,
    accentColor: androidx.compose.ui.graphics.Color,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    AppCard(modifier = modifier) {
        Column(
            modifier = Modifier.padding(Space.MD.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(label, style = AniType.caption, color = pal.inkMuted, maxLines = 1)
            Text(value, style = AniType.displayMd, color = accentColor, maxLines = 1)
        }
    }
}
