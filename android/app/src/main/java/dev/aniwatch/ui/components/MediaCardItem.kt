package dev.aniwatch.ui.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import coil.compose.AsyncImage
import coil.request.CachePolicy
import coil.request.ImageRequest
import dev.aniwatch.core.posterVariant
import dev.aniwatch.ui.theme.AniType
import dev.aniwatch.ui.theme.LocalPalette
import dev.aniwatch.ui.theme.Radius
import dev.aniwatch.ui.util.progressLabel
import dev.aniwatch.ui.util.metaLine
import dev.aniwatch.ui.util.pickTitle
import dev.aniwatch.ui.util.scoreText
import dev.aniwatch.ui.util.watchStatusLabel
import java.io.File
import uniffi.aniwatch_ffi.FfiCollectionItem
import uniffi.aniwatch_ffi.FfiImageVariant
import uniffi.aniwatch_ffi.FfiMediaCard
import uniffi.aniwatch_ffi.FfiWatchStatus

val LocalNetworkGeneration = compositionLocalOf { 0 }

/** Deterministic synthetic `MediaId` (top bit set) mirroring desktop `synthetic_image_media_id`. */
fun syntheticMediaId(url: String): UInt {
    var hash = 0x811C_9DC5u
    for (b in url.toByteArray(Charsets.UTF_8)) {
        hash = hash xor (b.toUInt() and 0xFFu)
        hash *= 0x0100_0193u
    }
    return hash or 0x8000_0000u
}

/**
 * Displays a local file resolved via Rust's `BlobStore`. Never triggers Coil HTTP calls.
 */
@Composable
fun LocalBlobImage(
    mediaId: UInt,
    variant: FfiImageVariant,
    url: String?,
    cachedPath: String?,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    contentDescription: String?,
    modifier: Modifier = Modifier,
    contentScale: ContentScale = ContentScale.Crop,
    placeholder: @Composable () -> Unit = {
        Box(Modifier.fillMaxSize().background(LocalPalette.current.tile2))
    },
) {
    val networkGeneration = LocalNetworkGeneration.current
    var resolvedPath by remember(mediaId, variant, url, cachedPath) { mutableStateOf(cachedPath) }
    LaunchedEffect(mediaId, variant, url, cachedPath, networkGeneration) {
        if (resolvedPath == null && cachedPath == null && !url.isNullOrBlank()) {
            resolvedPath = resolveImage(mediaId, variant, url)
        }
    }
    val path = resolvedPath
    Box(modifier = modifier) {
        if (path == null) {
            placeholder()
        } else {
            val context = LocalContext.current
            val request = remember(path, context) {
                ImageRequest.Builder(context)
                    .data(File(path))
                    .diskCachePolicy(CachePolicy.DISABLED)
                    .build()
            }
            AsyncImage(
                model = request,
                contentDescription = contentDescription,
                contentScale = contentScale,
                modifier = Modifier.fillMaxSize(),
            )
        }
    }
}

@Composable
fun MediaCardItem(
    card: FfiMediaCard,
    preferRussian: Boolean,
    cachedPath: String?,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    val displayTitle = pickTitle(preferRussian, card.title, card.russianTitle)
    val meta = remember(card.year, card.episodes, card.format) {
        metaLine(card.year, card.episodes, card.format)
    }
    val score = remember(card.score) { scoreText(card.score) }
    val posterShape = RoundedCornerShape(Radius.CARD_ART.dp)
    val cardTopShape = RoundedCornerShape(topStart = Radius.CARD_ART.dp, topEnd = Radius.CARD_ART.dp)

    Column(
        modifier = modifier
            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
            .clip(cardTopShape)
            .clickable(onClick = onClick)
            .padding(bottom = 2.dp),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .aspectRatio(0.69f)
                .clip(posterShape)
                .background(pal.tile2)
                .border(BorderStroke(1.dp, pal.hairline), posterShape),
        ) {
            LocalBlobImage(
                mediaId = card.id,
                variant = card.posterVariant,
                url = card.coverUrl ?: card.thumbUrl,
                cachedPath = cachedPath,
                resolveImage = resolveImage,
                contentDescription = null,
                modifier = Modifier.fillMaxSize(),
            )
            card.watchStatus?.let { status ->
                val dot = when (status) {
                    FfiWatchStatus.WATCHING, FfiWatchStatus.REPEATING -> Color(0xFF96AEFF)
                    FfiWatchStatus.COMPLETED -> pal.green
                    FfiWatchStatus.PLANNING -> Color(0xFFBFBFBF)
                    FfiWatchStatus.PAUSED -> pal.orange
                    FfiWatchStatus.DROPPED -> pal.red
                }
                Row(
                    modifier = Modifier
                        .align(Alignment.BottomStart)
                        .padding(8.dp)
                        .clip(CircleShape)
                        .background(Color.Black.copy(alpha = 0.78f))
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(Modifier.size(6.dp).background(dot, CircleShape))
                    Text(
                        watchStatusLabel(status),
                        style = AniType.finePrint,
                        color = Color.White,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (score != null) {
                ScorePill(
                    text = score,
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .padding(8.dp),
                )
            }
        }
        Spacer(Modifier.height(8.dp))
        Text(
            text = displayTitle,
            style = AniType.captionStrong,
            color = pal.ink,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        if (meta.isNotEmpty()) {
            Spacer(Modifier.height(2.dp))
            Text(
                text = meta,
                style = AniType.finePrint,
                color = pal.inkMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/**
 * Compact horizontal continue-watching card, mirrors desktop `draw_continue_rail`.
 */
@Composable
fun ContinueWatchingCard(
    item: FfiCollectionItem,
    preferRussian: Boolean,
    cachedPath: String?,
    resolveImage: suspend (UInt, FfiImageVariant, String) -> String?,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val pal = LocalPalette.current
    val title = pickTitle(preferRussian, item.title, item.russianTitle)
    val epLabel = progressLabel(item.progress, item.episodes)
    val pct = item.episodes?.toInt()?.takeIf { it > 0 }?.let { total ->
        (item.progress.toFloat() / total).coerceIn(0f, 1f)
    }

    AppCard(
        onClick = onClick,
        modifier = modifier
            .width(268.dp)
            .heightIn(min = 92.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(10.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            LocalBlobImage(
                mediaId = item.mediaId,
                variant = FfiImageVariant.THUMB,
                url = item.thumbUrl,
                cachedPath = cachedPath,
                resolveImage = resolveImage,
                contentDescription = title,
                modifier = Modifier
                    .width(52.dp)
                    .height(72.dp)
                    .clip(RoundedCornerShape(Radius.SM.dp)),
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = title,
                    style = AniType.captionStrong,
                    color = pal.ink,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = epLabel,
                    style = AniType.finePrint,
                    color = pal.inkMuted,
                    maxLines = 1,
                )
                if (pct != null) {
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
                                .fillMaxWidth(pct)
                                .clip(CircleShape)
                                .background(pal.accent),
                        )
                    }
                }
            }
        }
    }
}
