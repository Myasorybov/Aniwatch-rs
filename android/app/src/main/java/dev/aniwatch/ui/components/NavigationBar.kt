package dev.aniwatch.ui.components

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CalendarMonth
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.GridView
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.VideoLibrary
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aniwatch.ui.theme.AniType
import dev.aniwatch.ui.theme.LocalPalette
import dev.aniwatch.ui.theme.Space
import dev.aniwatch.ui.util.formatClock

enum class AppTab(val route: String, val label: String, val icon: ImageVector) {
    Home("home", "Главная", Icons.Default.Home),
    Catalog("catalog", "Каталог", Icons.Default.GridView),
    Library("library", "Библиотека", Icons.Default.VideoLibrary),
    Calendar("calendar", "Календарь", Icons.Default.CalendarMonth),
    Settings("settings", "Настройки", Icons.Default.Settings),
}

@Composable
fun isImeOpen(): Boolean {
    val density = LocalDensity.current
    return WindowInsets.ime.getBottom(density) > 0
}

/**
 * 5-tab mobile navigation bar matching desktop sections, painted in `surfaceCard` and clearing the
 * gesture/3-button system navigation bar. Hides automatically while the soft keyboard is up.
 */
@Composable
fun AniBottomBar(
    currentRoute: String?,
    activeDownloads: Int,
    onSelect: (AppTab) -> Unit,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    val imeOpen = isImeOpen()
    AnimatedVisibility(
        visible = !imeOpen,
        enter = fadeIn() + expandVertically(expandFrom = Alignment.Bottom),
        exit = fadeOut() + shrinkVertically(shrinkTowards = Alignment.Bottom),
        modifier = modifier,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .windowInsetsPadding(WindowInsets.navigationBars)
                .padding(horizontal = 8.dp, vertical = 6.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Row(
                modifier = Modifier
                    .widthIn(max = 520.dp)
                    .fillMaxWidth()
                    .clip(CircleShape)
                    .background(pal.surfaceCard)
                    .border(BorderStroke(1.dp, pal.hairline), CircleShape)
                    .heightIn(min = 60.dp)
                    .padding(horizontal = 4.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.SpaceEvenly,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                AppTab.entries.forEach { tab ->
                    val selected = currentRoute == tab.route
                    val fg = if (selected) pal.link else pal.inkSecondary
                    Column(
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = 52.dp)
                            .clip(CircleShape)
                            .background(if (selected) pal.link.copy(alpha = 0.12f) else Color.Transparent)
                            .clickable(
                                interactionSource = remember { MutableInteractionSource() },
                                indication = null,
                                onClick = { onSelect(tab) },
                            )
                            .padding(vertical = 4.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
                    ) {
                        Box(contentAlignment = Alignment.TopEnd) {
                            Box(
                                modifier = Modifier
                                    .padding(horizontal = 14.dp, vertical = 4.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(tab.icon, contentDescription = null, tint = fg, modifier = Modifier.size(22.dp))
                            }
                            if (tab == AppTab.Library && activeDownloads > 0) {
                                Box(
                                    modifier = Modifier
                                        .padding(top = 2.dp, end = 6.dp)
                                        .size(8.dp)
                                        .clip(CircleShape)
                                        .background(pal.accent),
                                )
                            }
                        }
                        Text(
                            text = tab.label,
                            style = AniType.finePrint,
                            color = fg,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
        }
    }
}

/** Floating capsule mini-player above the bottom bar (mirrors desktop `now_playing.rs`). */
@Composable
fun NowPlayingBar(
    title: String,
    isPlaying: Boolean,
    positionSec: Long,
    durationSec: Long,
    onTogglePause: () -> Unit,
    onExpand: () -> Unit,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    val shape = RoundedCornerShape(50)
    val frac = if (durationSec > 0) (positionSec.toFloat() / durationSec.toFloat()).coerceIn(0f, 1f) else 0f

    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = Space.SM.dp, vertical = 6.dp)
            .heightIn(min = 54.dp)
            .clip(shape)
            .background(pal.surfacePearl)
            .border(BorderStroke(1.dp, pal.hairline), shape)
            .clickable(onClick = onExpand)
            .padding(start = 6.dp, end = 6.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        IconAction(
            icon = if (isPlaying) Icons.Default.Pause else Icons.Default.PlayArrow,
            contentDescription = if (isPlaying) "Пауза" else "Воспроизвести",
            onClick = onTogglePause,
            tint = pal.onAccent,
            background = pal.accent,
            modifier = Modifier.size(40.dp),
        )
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = title,
                    style = AniType.captionStrong,
                    color = pal.ink,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (durationSec > 0) {
                    Text(
                        text = "${formatClock(positionSec)} / ${formatClock(durationSec)}",
                        style = AniType.finePrint,
                        color = pal.inkMuted,
                        modifier = Modifier.padding(start = 8.dp),
                    )
                }
            }
            if (durationSec > 0) {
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
                            .fillMaxWidth(frac.coerceAtLeast(0.02f))
                            .clip(CircleShape)
                            .background(pal.accent),
                    )
                }
            }
        }
        IconAction(
            icon = Icons.Default.Close,
            contentDescription = "Закрыть плеер",
            onClick = onClose,
            tint = pal.inkMuted,
            modifier = Modifier.size(40.dp),
        )
    }
}
