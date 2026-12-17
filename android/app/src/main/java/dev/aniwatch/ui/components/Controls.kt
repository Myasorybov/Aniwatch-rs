package dev.aniwatch.ui.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Star
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.aniwatch.ui.theme.AniType
import dev.aniwatch.ui.theme.LocalPalette
import dev.aniwatch.ui.theme.Radius
import dev.aniwatch.ui.theme.Space

/** Utility card: `surfaceCard` + 1 dp hairline, radius 18 (desktop `draw_utility_card_bg`). */
@Composable
fun AppCard(
    modifier: Modifier = Modifier,
    onClick: (() -> Unit)? = null,
    content: @Composable () -> Unit,
) {
    val pal = LocalPalette.current
    val shape = RoundedCornerShape(Radius.LG.dp)
    Box(
        modifier = modifier
            .clip(shape)
            .background(pal.surfaceCard)
            .border(BorderStroke(1.dp, pal.hairline), shape)
            .let { if (onClick != null) it.clickable(onClick = onClick) else it },
    ) { content() }
}

/** Large page title that clears the status bar (desktop `display_md` + muted caption). */
@Composable
fun ScreenHeader(
    title: String,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    trailing: @Composable RowScope.() -> Unit = {},
) {
    val pal = LocalPalette.current
    Row(
        modifier = modifier
            .fillMaxWidth()
            .windowInsetsPadding(WindowInsets.statusBars)
            .padding(horizontal = Space.MD.dp, vertical = Space.SM.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, style = AniType.displayLg, color = pal.ink, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (subtitle != null) {
                Text(subtitle, style = AniType.caption, color = pal.inkMuted)
            }
        }
        trailing()
    }
}

@Composable
fun SectionHeader(
    title: String,
    modifier: Modifier = Modifier,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
) {
    val pal = LocalPalette.current
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = Space.MD.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            title,
            style = AniType.displayMd,
            color = pal.ink,
            modifier = Modifier.weight(1f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (actionLabel != null && onAction != null) {
            Text(
                actionLabel,
                style = AniType.captionStrong,
                color = pal.link,
                modifier = Modifier
                    .clip(RoundedCornerShape(Radius.MD.dp))
                    .clickable(onClick = onAction)
                    .heightIn(min = 48.dp)
                    .padding(horizontal = Space.SM.dp)
                    .padding(vertical = 14.dp),
            )
        }
    }
}

/** Selectable pill (format / season / genre / status filters). */
@Composable
fun AniChip(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    leading: ImageVector? = null,
) {
    val pal = LocalPalette.current
    val shape = RoundedCornerShape(50)
    val bg = if (selected) pal.accent else pal.surfacePearl
    val fg = if (selected) pal.onAccent else pal.ink
    Row(
        modifier = modifier
            .heightIn(min = 48.dp)
            .clip(shape)
            .background(bg)
            .border(BorderStroke(1.dp, if (selected) Color.Transparent else pal.hairline), shape)
            .clickable(onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 7.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (leading != null) Icon(leading, null, tint = fg, modifier = Modifier.size(16.dp))
        Text(label, style = AniType.captionStrong, color = fg, maxLines = 1)
    }
}

/** iOS-style segmented control (desktop `Segmented`). */
@Composable
fun SegmentedControl(
    options: List<String>,
    selectedIndex: Int,
    onSelect: (Int) -> Unit,
    modifier: Modifier = Modifier,
    compact: Boolean = false,
) {
    val pal = LocalPalette.current
    val outer = RoundedCornerShape(Radius.MD.dp)
    val itemMinHeight = if (compact) 36.dp else 48.dp
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clip(outer)
            .background(pal.surfacePearl)
            .padding(if (compact) 2.dp else 3.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        options.forEachIndexed { i, label ->
            val sel = i == selectedIndex
            Box(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = itemMinHeight)
                    .clip(RoundedCornerShape(Radius.MD.dp - 3.dp))
                    .background(if (sel) pal.accent else Color.Transparent)
                    .clickable(
                        interactionSource = remember { MutableInteractionSource() },
                        indication = null,
                        onClick = { onSelect(i) },
                    ),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    label,
                    style = AniType.captionStrong,
                    color = if (sel) pal.onAccent else pal.inkSecondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.padding(horizontal = 4.dp),
                )
            }
        }
    }
}

@Composable
fun PrimaryButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    enabled: Boolean = true,
    loading: Boolean = false,
    container: Color = LocalPalette.current.accent,
    content: Color = LocalPalette.current.onAccent,
) {
    val shape = RoundedCornerShape(50)
    val interactive = enabled && !loading
    val effectiveContent = if (interactive) content else content.copy(alpha = 0.72f)
    Row(
        modifier = modifier
            .heightIn(min = 48.dp)
            .clip(shape)
            .background(if (interactive) container else container.copy(alpha = 0.4f))
            .clickable(enabled = interactive, onClick = onClick)
            .padding(horizontal = 22.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
    ) {
        if (loading) {
            CircularProgressIndicator(
                color = effectiveContent,
                strokeWidth = 2.dp,
                modifier = Modifier.size(18.dp),
            )
        } else if (icon != null) {
            Icon(icon, null, tint = effectiveContent, modifier = Modifier.size(20.dp))
        }
        Text(label, style = AniType.bodyStrong, color = effectiveContent, maxLines = 1)
    }
}

@Composable
fun SecondaryButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    enabled: Boolean = true,
    tint: Color = LocalPalette.current.ink,
) {
    val pal = LocalPalette.current
    val shape = RoundedCornerShape(50)
    Row(
        modifier = modifier
            .heightIn(min = 48.dp)
            .clip(shape)
            .background(pal.surfacePearl)
            .border(BorderStroke(1.dp, pal.hairline), shape)
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 20.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
    ) {
        if (icon != null) Icon(icon, null, tint = tint, modifier = Modifier.size(20.dp))
        Text(label, style = AniType.bodyStrong, color = if (enabled) tint else tint.copy(alpha = 0.4f), maxLines = 1)
    }
}

/** 48 dp round icon button. */
@Composable
fun IconAction(
    icon: ImageVector,
    contentDescription: String?,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    tint: Color = LocalPalette.current.ink,
    background: Color = Color.Transparent,
) {
    Box(
        modifier = modifier
            .size(48.dp)
            .clip(CircleShape)
            .background(background)
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, contentDescription, tint = tint, modifier = Modifier.size(24.dp))
    }
}

/**
 * Rounded search field. IME handling: `ImeAction.Search` submits, the clear button keeps focus,
 * pass a [FocusRequester] to open the keyboard programmatically.
 */
@Composable
fun AniSearchField(
    value: String,
    onValueChange: (String) -> Unit,
    hint: String,
    modifier: Modifier = Modifier,
    onSearch: () -> Unit = {},
    focusRequester: FocusRequester? = null,
) {
    val pal = LocalPalette.current
    val shape = RoundedCornerShape(50)
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        singleLine = true,
        textStyle = AniType.body.copy(color = pal.ink),
        cursorBrush = SolidColor(pal.accent),
        keyboardOptions = KeyboardOptions(
            imeAction = ImeAction.Search,
            keyboardType = KeyboardType.Text,
            autoCorrectEnabled = false,
        ),
        keyboardActions = KeyboardActions(onSearch = { onSearch() }),
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .let { if (focusRequester != null) it.focusRequester(focusRequester) else it },
        decorationBox = { inner ->
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
                    .clip(shape)
                    .background(pal.surfacePearl)
                    .border(BorderStroke(1.dp, pal.hairline), shape)
                    .padding(start = 16.dp, end = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(Icons.Default.Search, null, tint = pal.inkMuted, modifier = Modifier.size(20.dp))
                Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                    if (value.isEmpty()) {
                        Text(hint, style = AniType.body, color = pal.inkMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    inner()
                }
                if (value.isNotEmpty()) {
                    IconAction(
                        icon = Icons.Default.Close,
                        contentDescription = "Очистить",
                        onClick = { onValueChange("") },
                        tint = pal.inkMuted,
                    )
                } else {
                    Box(Modifier.size(12.dp))
                }
            }
        },
    )
}

@Composable
fun ScorePill(text: String, modifier: Modifier = Modifier) {
    val pal = LocalPalette.current
    Row(
        modifier = modifier
            .clip(CircleShape)
            .background(Color.Black.copy(alpha = 0.78f))
            .padding(horizontal = 7.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Default.Star, contentDescription = "Рейтинг", tint = pal.gold, modifier = Modifier.size(12.dp))
        Text(text, style = AniType.finePrint, color = Color.White, maxLines = 1)
    }
}

@Composable
fun TagPill(
    text: String,
    modifier: Modifier = Modifier,
    color: Color = LocalPalette.current.accent,
) {
    Text(
        text = text,
        style = AniType.finePrint.copy(fontWeight = androidx.compose.ui.text.font.FontWeight.SemiBold),
        color = color,
        maxLines = 1,
        modifier = modifier
            .clip(RoundedCornerShape(6.dp))
            .background(color.copy(alpha = 0.16f))
            .padding(horizontal = 6.dp, vertical = 2.dp),
    )
}

@Composable
fun LoadingBox(modifier: Modifier = Modifier, label: String? = null) {
    val pal = LocalPalette.current
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(Space.LG.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        CircularProgressIndicator(color = pal.accent, strokeWidth = 3.dp, modifier = Modifier.size(28.dp))
        if (label != null) Text(label, style = AniType.caption, color = pal.inkMuted)
    }
}

@Composable
fun EmptyState(
    title: String,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    padding: PaddingValues = PaddingValues(horizontal = Space.MD.dp, vertical = Space.SM.dp),
) {
    val pal = LocalPalette.current
    AppCard(modifier = modifier.fillMaxWidth().padding(padding)) {
        Column(Modifier.padding(Space.LG.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(title, style = AniType.bodyStrong, color = pal.ink)
            if (subtitle != null) Text(subtitle, style = AniType.caption, color = pal.inkMuted)
        }
    }
}

/** Settings-style row: title/subtitle + trailing control, min 56 dp. */
@Composable
fun SettingRow(
    title: String,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    onClick: (() -> Unit)? = null,
    trailing: @Composable () -> Unit = {},
) {
    val pal = LocalPalette.current
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .let { if (onClick != null) it.clickable(onClick = onClick) else it }
            .padding(horizontal = Space.MD.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, style = AniType.body, color = pal.ink)
            if (subtitle != null) Text(subtitle, style = AniType.caption, color = pal.inkMuted)
        }
        trailing()
    }
}

@Composable
fun HairlineDivider(modifier: Modifier = Modifier, inset: Dp = Space.MD.dp) {
    val pal = LocalPalette.current
    Box(
        modifier
            .fillMaxWidth()
            .padding(start = inset)
            .size(width = Dp.Unspecified, height = 1.dp)
            .background(pal.dividerSoft),
    )
}
