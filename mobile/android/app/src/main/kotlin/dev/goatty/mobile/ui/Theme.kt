package dev.goatty.mobile.ui

import androidx.compose.material3.ColorScheme
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Tone
import dev.goatty.mobile.core.UiColors

val Inter = FontFamily(
    Font(R.font.inter_regular),
    Font(R.font.inter_medium, FontWeight.Medium),
    Font(R.font.inter_semibold, FontWeight.SemiBold),
    Font(R.font.inter_bold, FontWeight.Bold),
)

private var bundled: FontFamily? = null

/** goatty's terminal font, for the name, commands and addresses in the UI. */
val Mono: FontFamily
    @Composable get() {
        val assets = LocalContext.current.applicationContext.assets
        return remember {
            bundled ?: FontFamily(
                Font("fonts/JetBrainsMonoNerdFont-Regular.ttf", assets),
                Font("fonts/JetBrainsMonoNerdFont-Bold.ttf", assets, FontWeight.Bold),
            ).also { bundled = it }
        }
    }

/** goatty's colors, made from the terminal's theme by the core. */
val LocalColors = staticCompositionLocalOf<UiColors> { error("no theme") }

val goatty: UiColors
    @Composable get() = LocalColors.current

val UInt.c: Color get() = Color(toLong() and 0xffffffffL)

val Tone.back: Color get() = container.c
val Tone.front: Color get() = text.c

private fun scheme(u: UiColors): ColorScheme {
    val base = if (u.dark) darkColorScheme() else lightColorScheme()
    return base.copy(
        primary = u.primary.c, onPrimary = u.onPrimary.c,
        primaryContainer = u.accentSoft.c, onPrimaryContainer = u.accentText.c,
        secondary = u.accent.c, onSecondary = u.onAccent.c,
        secondaryContainer = u.accentSoft.c, onSecondaryContainer = u.accentText.c,
        tertiary = u.accent.c, onTertiary = u.onAccent.c,
        background = u.bg.c, onBackground = u.text.c,
        surface = u.bg.c, onSurface = u.text.c,
        surfaceVariant = u.field.c, onSurfaceVariant = u.muted.c,
        surfaceTint = Color.Transparent,
        surfaceContainerLowest = u.bg.c, surfaceContainerLow = u.dialog.c, surfaceContainer = u.menu.c,
        surfaceContainerHigh = u.dialog.c, surfaceContainerHighest = u.field.c,
        inverseSurface = u.toast.c, inverseOnSurface = u.text.c, inversePrimary = u.accentText.c,
        outline = u.border.c, outlineVariant = u.divider.c,
        error = u.danger.c, onError = u.dangerTone.onSolid.c,
        errorContainer = u.dangerTone.container.c, onErrorContainer = u.dangerTone.text.c,
        scrim = u.scrim.c,
    )
}

private fun style(size: Int, line: Int, weight: FontWeight = FontWeight.Normal) =
    TextStyle(fontFamily = Inter, fontSize = size.sp, lineHeight = line.sp, fontWeight = weight)

private val type = Typography(
    headlineLarge = style(28, 34, FontWeight.Bold),
    headlineMedium = style(24, 30, FontWeight.SemiBold),
    headlineSmall = style(20, 26, FontWeight.SemiBold),
    titleLarge = style(18, 24, FontWeight.SemiBold),
    titleMedium = style(16, 22, FontWeight.SemiBold),
    titleSmall = style(14, 20, FontWeight.SemiBold),
    bodyLarge = style(16, 23),
    bodyMedium = style(14, 20),
    bodySmall = style(12, 17),
    labelLarge = style(14, 20, FontWeight.Medium),
    labelMedium = style(12, 16, FontWeight.Medium),
    labelSmall = style(11, 15, FontWeight.Medium),
)

private val shapes = Shapes(
    extraSmall = RoundedCornerShape(6.dp),
    small = RoundedCornerShape(8.dp),
    medium = RoundedCornerShape(12.dp),
    large = RoundedCornerShape(18.dp),
    extraLarge = RoundedCornerShape(22.dp),
)

@Composable
fun GoattyTheme(colors: UiColors, content: @Composable () -> Unit) {
    CompositionLocalProvider(LocalColors provides colors) {
        MaterialTheme(colorScheme = scheme(colors), typography = type, shapes = shapes) {
            // Text outside of any surface would be black.
            CompositionLocalProvider(LocalContentColor provides colors.text.c, content = content)
        }
    }
}
