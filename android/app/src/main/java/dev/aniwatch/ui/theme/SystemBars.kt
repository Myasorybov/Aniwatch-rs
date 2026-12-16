package dev.aniwatch.ui.theme

import android.app.Activity
import android.os.Build
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsBottomHeight
import androidx.compose.foundation.layout.windowInsetsTopHeight
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat

/**
 * Shared state of the system bars (status bar / navigation bar).
 *
 * The app is edge-to-edge; the bars are "painted" with the active palette. Screens that put a photo
 * under the status bar (home spotlight, detail banner, player) register a [hero]/[immersive] claim so
 * the bar becomes transparent with light icons or hides completely.
 */
@Stable
class SystemBarsController {
    private var heroClaims by mutableIntStateOf(0)
    private var immersiveClaims by mutableIntStateOf(0)

    /** True while a screen draws imagery under the status bar. */
    val hero: Boolean get() = heroClaims > 0

    /** True while bars should be hidden (full screen video). */
    val immersive: Boolean get() = immersiveClaims > 0

    internal fun claimHero(delta: Int) {
        heroClaims = (heroClaims + delta).coerceAtLeast(0)
    }

    internal fun claimImmersive(delta: Int) {
        immersiveClaims = (immersiveClaims + delta).coerceAtLeast(0)
    }
}

val LocalSystemBars = staticCompositionLocalOf { SystemBarsController() }

/** Declares that the calling screen draws imagery under the status bar (light status icons, no scrim). */
@Composable
fun HeroStatusBarEffect(active: Boolean = true) {
    val controller = LocalSystemBars.current
    DisposableEffect(controller, active) {
        if (active) {
            controller.claimHero(1)
            onDispose { controller.claimHero(-1) }
        } else {
            onDispose {}
        }
    }
}

/** Hides status + navigation bars while the calling screen (video player) is shown. */
@Composable
fun ImmersiveBarsEffect() {
    val controller = LocalSystemBars.current
    DisposableEffect(controller) {
        controller.claimImmersive(1)
        onDispose { controller.claimImmersive(-1) }
    }
}

/**
 * Applies the palette to the window: transparent bars (edge-to-edge), icon contrast per skin,
 * immersive hide for the player. Colors themselves are drawn by [SystemBarScrims].
 */
@Composable
internal fun ApplySystemBars(palette: AniPalette, controller: SystemBarsController) {
    val view = LocalView.current
    if (view.isInEditMode) return
    val hero = controller.hero
    val immersive = controller.immersive
    SideEffect {
        val window = (view.context as? Activity)?.window ?: return@SideEffect
        @Suppress("DEPRECATION")
        window.statusBarColor = Color.Transparent.toArgb()
        @Suppress("DEPRECATION")
        window.navigationBarColor = Color.Transparent.toArgb()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            window.isNavigationBarContrastEnforced = false
        }
        val insets = WindowCompat.getInsetsController(window, view)
        insets.isAppearanceLightStatusBars = !palette.isDark && !hero
        insets.isAppearanceLightNavigationBars = !palette.isDark
        if (immersive) {
            insets.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            insets.hide(WindowInsetsCompat.Type.systemBars())
        } else {
            insets.show(WindowInsetsCompat.Type.systemBars())
        }
    }
}

/**
 * Draws the colored backgrounds behind the system bars (status bar on top, gesture/3-button bar on
 * the bottom). Place as the last child of the root `Box` so scrolling content passes under them.
 */
@Composable
fun BoxScope.SystemBarScrims(
    palette: AniPalette,
    controller: SystemBarsController,
    bottomColor: Color = palette.canvas,
) {
    if (!controller.hero) {
        Box(
            Modifier
                .align(Alignment.TopStart)
                .fillMaxWidth()
                .windowInsetsTopHeight(WindowInsets.statusBars)
                .background(palette.canvas.copy(alpha = 0.9f)),
        )
    }
    Box(
        Modifier
            .align(Alignment.BottomStart)
            .fillMaxWidth()
            .windowInsetsBottomHeight(WindowInsets.navigationBars)
            .background(bottomColor),
    )
}
