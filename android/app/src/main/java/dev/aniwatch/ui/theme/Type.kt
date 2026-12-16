package dev.aniwatch.ui.theme

import androidx.compose.material3.Typography
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

/**
 * Typography hierarchy, mirrors desktop `AppleType` (weights 400/600 only, 500 omitted per DESIGN.md).
 * Sizes are scaled down for phone widths (desktop hero 42 -> 34, display_lg 34 -> 28).
 */
object AniType {
    private val Semi = FontWeight.SemiBold
    private val Reg = FontWeight.Normal

    val heroDisplay = TextStyle(fontSize = 34.sp, lineHeight = 38.sp, fontWeight = Semi, letterSpacing = (-0.6).sp)
    val displayLg = TextStyle(fontSize = 28.sp, lineHeight = 33.sp, fontWeight = Semi, letterSpacing = (-0.4).sp)
    val displayMd = TextStyle(fontSize = 22.sp, lineHeight = 27.sp, fontWeight = Semi, letterSpacing = (-0.3).sp)
    val tagline = TextStyle(fontSize = 19.sp, lineHeight = 24.sp, fontWeight = Semi, letterSpacing = (-0.2).sp)
    val bodyStrong = TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = Semi)
    val body = TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = Reg)
    val captionStrong = TextStyle(fontSize = 13.sp, lineHeight = 18.sp, fontWeight = Semi)
    val caption = TextStyle(fontSize = 13.sp, lineHeight = 18.sp, fontWeight = Reg)
    val finePrint = TextStyle(fontSize = 11.sp, lineHeight = 14.sp, fontWeight = Reg)
}

internal val AniTypography = Typography(
    displayLarge = AniType.heroDisplay,
    displayMedium = AniType.displayLg,
    displaySmall = AniType.displayMd,
    headlineLarge = AniType.displayLg,
    headlineMedium = AniType.displayMd,
    headlineSmall = AniType.tagline,
    titleLarge = AniType.displayMd,
    titleMedium = AniType.bodyStrong,
    titleSmall = AniType.captionStrong,
    bodyLarge = AniType.body,
    bodyMedium = AniType.body.copy(fontSize = 15.sp, lineHeight = 21.sp),
    bodySmall = AniType.caption,
    labelLarge = AniType.captionStrong,
    labelMedium = AniType.captionStrong,
    labelSmall = AniType.finePrint,
)
