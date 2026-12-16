package dev.aniwatch.ui.theme

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.unit.dp
import uniffi.aniwatch_ffi.FfiThemeSkin

private fun AniPalette.toMaterial() = if (isDark) {
    darkColorScheme(
        primary = accent,
        onPrimary = onAccent,
        primaryContainer = accent.copy(alpha = 0.2f),
        onPrimaryContainer = ink,
        secondary = link,
        onSecondary = onAccent,
        tertiary = gold,
        background = canvas,
        onBackground = ink,
        surface = canvas,
        onSurface = ink,
        surfaceVariant = surfacePearl,
        onSurfaceVariant = inkMuted,
        surfaceContainer = surfaceCard,
        surfaceContainerHigh = surfacePearl,
        surfaceContainerHighest = surfacePearl,
        surfaceContainerLow = canvasAlt,
        surfaceContainerLowest = canvas,
        outline = hairline,
        outlineVariant = dividerSoft,
        error = red,
    )
} else {
    lightColorScheme(
        primary = accent,
        onPrimary = onAccent,
        primaryContainer = accent.copy(alpha = 0.12f),
        onPrimaryContainer = ink,
        secondary = link,
        onSecondary = onAccent,
        tertiary = gold,
        background = canvas,
        onBackground = ink,
        surface = canvas,
        onSurface = ink,
        surfaceVariant = canvasAlt,
        onSurfaceVariant = inkMuted,
        surfaceContainer = surfaceCard,
        surfaceContainerHigh = canvasAlt,
        surfaceContainerHighest = canvasAlt,
        surfaceContainerLow = canvasAlt,
        surfaceContainerLowest = canvas,
        outline = hairline,
        outlineVariant = dividerSoft,
        error = red,
    )
}

private val AniShapes = Shapes(
    extraSmall = RoundedCornerShape(Radius.XS.dp),
    small = RoundedCornerShape(Radius.SM.dp),
    medium = RoundedCornerShape(Radius.MD.dp),
    large = RoundedCornerShape(Radius.LG.dp),
    extraLarge = RoundedCornerShape(28.dp),
)

/**
 * App theme: palette per [FfiThemeSkin], Material mapping, typography, shapes and the system-bar
 * styling (see [ApplySystemBars]).
 */
@Composable
fun AniwatchTheme(
    skin: FfiThemeSkin,
    systemBars: SystemBarsController = remember { SystemBarsController() },
    content: @Composable () -> Unit,
) {
    val palette = paletteFor(skin)
    val scheme = remember(palette) { palette.toMaterial() }
    ApplySystemBars(palette, systemBars)
    CompositionLocalProvider(
        LocalPalette provides palette,
        LocalSystemBars provides systemBars,
    ) {
        MaterialTheme(
            colorScheme = scheme,
            typography = AniTypography,
            shapes = AniShapes,
            content = content,
        )
    }
}
