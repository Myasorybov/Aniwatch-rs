package dev.aniwatch.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Share
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import dev.aniwatch.core.AniwatchUiState
import dev.aniwatch.core.posterVariant
import dev.aniwatch.ui.components.EmptyState
import dev.aniwatch.ui.components.IconAction
import dev.aniwatch.ui.components.LoadingBox
import dev.aniwatch.ui.components.MediaCardItem
import dev.aniwatch.ui.components.PrimaryButton
import dev.aniwatch.ui.theme.AniType
import dev.aniwatch.ui.theme.LocalPalette
import dev.aniwatch.ui.theme.Space
import uniffi.aniwatch_ffi.FfiImageVariant

@Composable
fun SharedCollectionScreen(
    state: AniwatchUiState,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onBack: () -> Unit,
    onOpenMedia: (UInt, UInt?, String) -> Unit,
    onImportAll: () -> Unit,
    onShare: (String, String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    val snapshot = state.sharedCollection

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(pal.canvas)
            .windowInsetsPadding(WindowInsets.statusBars),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = Space.SM.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(Space.SM.dp),
        ) {
            IconAction(
                icon = Icons.AutoMirrored.Filled.ArrowBack,
                contentDescription = "Назад",
                onClick = onBack,
                background = pal.surfacePearl,
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = snapshot?.title ?: "Общая коллекция",
                    style = AniType.displayMd,
                    color = pal.ink,
                    maxLines = 1,
                )
                if (snapshot != null) {
                    Text(
                        text = "${snapshot.items.size} тайтлов",
                        style = AniType.caption,
                        color = pal.inkMuted,
                    )
                }
            }
            if (snapshot != null) {
                IconAction(
                    icon = Icons.Default.Share,
                    contentDescription = "Поделиться",
                    onClick = { onShare(snapshot.title, snapshot.sourceUrl) },
                    background = pal.surfacePearl,
                )
            }
        }

        when {
            state.sharedCollectionLoading -> {
                Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    LoadingBox(label = "Загрузка коллекции…")
                }
            }
            state.sharedCollectionError != null -> {
                EmptyState(
                    title = "Не удалось загрузить коллекцию",
                    subtitle = state.sharedCollectionError,
                    modifier = Modifier.fillMaxSize(),
                )
            }
            snapshot == null -> {
                EmptyState(
                    title = "Нет данных коллекции",
                    subtitle = "Проверьте ссылку и попробуйте снова.",
                    modifier = Modifier.fillMaxSize(),
                )
            }
            else -> {
                val cards = snapshot.items.mapNotNull { it.card }
                Column(modifier = Modifier.fillMaxSize()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = Space.MD.dp, vertical = Space.XS.dp),
                        horizontalArrangement = Arrangement.spacedBy(Space.SM.dp),
                    ) {
                        PrimaryButton(
                            label = "Добавить в коллекцию",
                            icon = Icons.Default.Add,
                            onClick = onImportAll,
                        )
                    }

                    if (cards.isEmpty()) {
                        EmptyState(
                            title = "Карточки не загрузились",
                            subtitle = "Вы всё равно можете нажать «Добавить в коллекцию», чтобы сохранить тайтлы.",
                            modifier = Modifier.weight(1f),
                        )
                    } else {
                        LazyVerticalGrid(
                            columns = GridCells.Adaptive(minSize = 140.dp),
                            modifier = Modifier.weight(1f),
                            contentPadding = PaddingValues(
                                start = Space.MD.dp,
                                end = Space.MD.dp,
                                top = Space.SM.dp,
                                bottom = 96.dp,
                            ),
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                            verticalArrangement = Arrangement.spacedBy(16.dp),
                        ) {
                            items(cards, key = { it.id.toLong() }) { card ->
                                MediaCardItem(
                                    card = card,
                                    preferRussian = state.settings.preferRussianTitles,
                                    cachedPath = state.imageVariantPaths[card.id to card.posterVariant],
                                    resolveImage = resolveImage,
                                    onClick = { onOpenMedia(card.id, card.malId, card.title) },
                                )
                            }
                            item(span = { GridItemSpan(maxLineSpan) }) {
                                Spacer(Modifier.windowInsetsPadding(WindowInsets.navigationBars))
                            }
                        }
                    }
                }
            }
        }
    }
}
