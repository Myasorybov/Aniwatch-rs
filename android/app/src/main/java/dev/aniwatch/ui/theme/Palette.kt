package dev.aniwatch.ui.theme

import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import uniffi.aniwatch_ffi.FfiThemeSkin

/** Spacing scale (8 dp base unit), mirrors desktop `theme.rs` `SPACE_*`. */
object Space {
    const val XXS = 4
    const val XS = 8
    const val SM = 12
    const val MD = 16
    const val LG = 24
    const val XL = 32
}

/** Corner radii, mirrors desktop `RADIUS_*`. */
object Radius {
    const val XS = 5
    const val SM = 8
    const val MD = 11
    const val CARD_ART = 14
    const val LG = 18
}

/**
 * Color palette, 1:1 with desktop `ApplePalette` (Apple DESIGN.md + Liquid Glass skins).
 * Every screen reads colors from here; Material `ColorScheme` is derived from it.
 */
@Immutable
data class AniPalette(
    val isDark: Boolean,
    val accent: Color,
    val accentFocus: Color,
    val link: Color,
    val canvas: Color,
    val canvasAlt: Color,
    val tile1: Color,
    val tile2: Color,
    val tile3: Color,
    val surfaceCard: Color,
    val surfacePearl: Color,
    val ink: Color,
    val inkSecondary: Color,
    val inkMuted: Color,
    val hairline: Color,
    val dividerSoft: Color,
    val onAccent: Color,
    val gold: Color,
    val green: Color,
    val orange: Color,
    val red: Color,
)

private val Gold = Color(0xFFF5B73B)
private val Green = Color(0xFF34C759)
private val Orange = Color(0xFFFF9500)
private val Red = Color(0xFFFF3B30)

val LightPalette = AniPalette(
    isDark = false,
    accent = Color(0xFF354BC2),
    accentFocus = Color(0xFF4057D6),
    link = Color(0xFF354BC2),
    canvas = Color(0xFFFFFFFF),
    canvasAlt = Color(0xFFF2F4FA),
    tile1 = Color(0xFFFFFFFF),
    tile2 = Color(0xFFF2F4FA),
    tile3 = Color(0xFFF7F8FC),
    surfaceCard = Color(0xFFFFFFFF),
    surfacePearl = Color(0xFFF7F8FC),
    ink = Color(0xFF191C2A),
    inkSecondary = Color(0xFF373C50),
    inkMuted = Color(0xFF606578),
    hairline = Color(0xFFDCE0ED),
    dividerSoft = Color(0xFFE9EBF4),
    onAccent = Color(0xFFFFFFFF),
    gold = Gold,
    green = Green,
    orange = Orange,
    red = Red,
)

/** Pure-black skin (desktop `Amoled` palette). */
val AmoledPalette = AniPalette(
    isDark = true,
    accent = Color(0xFF4057D6),
    accentFocus = Color(0xFF96AEFF),
    link = Color(0xFF96AEFF),
    canvas = Color(0xFF000000),
    canvasAlt = Color(0xFF0A0A0C),
    tile1 = Color(0xFF0D0D0F),
    tile2 = Color(0xFF141416),
    tile3 = Color(0xFF08080A),
    surfaceCard = Color(0xFF111113),
    surfacePearl = Color(0xFF1A1A1D),
    ink = Color(0xFFFFFFFF),
    inkSecondary = Color(0xFFD6DAE9),
    inkMuted = Color(0xFFA4A9BC),
    hairline = Color.White.copy(alpha = 0.11f),
    dividerSoft = Color.White.copy(alpha = 0.06f),
    onAccent = Color(0xFFFFFFFF),
    gold = Gold,
    green = Green,
    orange = Orange,
    red = Red,
)

/** Softer dark skin: same accents, lifted canvas (not pure black). */
val DarkPalette = AmoledPalette.copy(
    canvas = Color(0xFF10121A),
    canvasAlt = Color(0xFF151824),
    tile1 = Color(0xFF191D29),
    tile2 = Color(0xFF222736),
    tile3 = Color(0xFF141721),
    surfaceCard = Color(0xFF1B1F2C),
    surfacePearl = Color(0xFF252A3A),
)

fun paletteFor(skin: FfiThemeSkin): AniPalette = when (skin) {
    FfiThemeSkin.LIGHT -> LightPalette
    FfiThemeSkin.DARK -> DarkPalette
    FfiThemeSkin.AMOLED -> AmoledPalette
}

val LocalPalette = staticCompositionLocalOf { AmoledPalette }
