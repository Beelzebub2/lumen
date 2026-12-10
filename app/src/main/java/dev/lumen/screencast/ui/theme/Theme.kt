package dev.lumen.screencast.ui.theme

import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontVariation
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import dev.lumen.screencast.R

/**
 * Warm graphite surfaces lit by a single amber accent: the "light" in Lumen.
 * Grays share one warm tint so nothing reads as a cool gray next to the accent.
 */
object LumenColors {
    val Background = Color(0xFF0E0D0B)
    /** Inset wells such as the link field and PIN cells, a step darker than the background. */
    val Well = Color(0xFF090807)
    val Surface = Color(0xFF171613)
    val SurfaceRaised = Color(0xFF201E1A)
    val SurfaceHigh = Color(0xFF2A2823)
    val Hairline = Color(0xFF2E2B26)

    val TextPrimary = Color(0xFFF4F1EA)
    val TextSecondary = Color(0xFFABA69C)
    /** Lightest gray that still meets 4.5:1 contrast on [Surface] for small text. */
    val TextMuted = Color(0xFF88837A)

    val Accent = Color(0xFFEDB86F)
    val AccentBright = Color(0xFFFFDCAA)
    val AccentDeep = Color(0xFFD0924A)
    val OnAccent = Color(0xFF2B1C08)
    val AccentContainer = Color(0xFF3A2E1C)
    val OnAccentContainer = Color(0xFFF8DDB5)

    val Live = Color(0xFFEB6E63)
    val Ready = Color(0xFF8CCB91)
}

private val scheme = darkColorScheme(
    primary = LumenColors.Accent,
    onPrimary = LumenColors.OnAccent,
    primaryContainer = LumenColors.AccentContainer,
    onPrimaryContainer = LumenColors.OnAccentContainer,
    secondary = LumenColors.Accent,
    onSecondary = LumenColors.OnAccent,
    secondaryContainer = LumenColors.SurfaceHigh,
    onSecondaryContainer = LumenColors.TextPrimary,
    background = LumenColors.Background,
    onBackground = LumenColors.TextPrimary,
    surface = LumenColors.Background,
    onSurface = LumenColors.TextPrimary,
    surfaceVariant = LumenColors.SurfaceRaised,
    onSurfaceVariant = LumenColors.TextSecondary,
    surfaceContainerLowest = LumenColors.Well,
    surfaceContainerLow = LumenColors.Surface,
    surfaceContainer = LumenColors.Surface,
    surfaceContainerHigh = LumenColors.SurfaceRaised,
    surfaceContainerHighest = LumenColors.SurfaceHigh,
    outline = LumenColors.Hairline,
    outlineVariant = Color(0xFF221F1B),
    error = Color(0xFFF07C70),
    onError = Color(0xFF2B0905),
    errorContainer = Color(0xFF3B1D18),
    onErrorContainer = Color(0xFFFFDAD3),
)

/** One weight instance of the Geist variable font (res/font/geist.ttf, SIL OFL 1.1). */
private fun geist(weight: FontWeight) =
    Font(R.font.geist, weight, variationSettings = FontVariation.Settings(FontVariation.weight(weight.weight)))

/** Geist, the one typeface used across the app and the PC viewer. */
val Geist = FontFamily(
    geist(FontWeight.Normal),
    geist(FontWeight.Medium),
    geist(FontWeight.SemiBold),
    geist(FontWeight.Bold),
)

private val base = Typography()

private fun TextStyle.inGeist() = copy(fontFamily = Geist)

private val typography = Typography(
    displayLarge = base.displayLarge.inGeist(),
    // The status headline ("Off air" / "On air"): large, tightly tracked.
    displayMedium = base.displayMedium.copy(
        fontFamily = Geist,
        fontSize = 54.sp,
        lineHeight = 58.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-2.2).sp,
    ),
    displaySmall = base.displaySmall.inGeist(),
    headlineLarge = base.headlineLarge.inGeist(),
    headlineMedium = base.headlineMedium.copy(
        fontFamily = Geist,
        fontSize = 30.sp,
        lineHeight = 36.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.9).sp,
    ),
    headlineSmall = base.headlineSmall.inGeist(),
    titleLarge = base.titleLarge.copy(
        fontFamily = Geist,
        fontSize = 21.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.4).sp,
    ),
    titleMedium = base.titleMedium.copy(
        fontFamily = Geist,
        fontSize = 17.sp,
        lineHeight = 24.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.2).sp,
    ),
    titleSmall = base.titleSmall.copy(
        fontFamily = Geist,
        fontSize = 15.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.1).sp,
    ),
    bodyLarge = base.bodyLarge.copy(fontFamily = Geist, fontSize = 16.sp, lineHeight = 24.sp, letterSpacing = 0.sp),
    bodyMedium = base.bodyMedium.copy(fontFamily = Geist, fontSize = 14.5.sp, lineHeight = 21.sp, letterSpacing = 0.sp),
    bodySmall = base.bodySmall.copy(fontFamily = Geist, fontSize = 12.5.sp, lineHeight = 18.sp, letterSpacing = 0.1.sp),
    labelLarge = base.labelLarge.copy(
        fontFamily = Geist,
        fontSize = 14.sp,
        fontWeight = FontWeight.Medium,
        letterSpacing = 0.1.sp,
    ),
    labelMedium = base.labelMedium.copy(
        fontFamily = Geist,
        fontSize = 12.5.sp,
        fontWeight = FontWeight.Medium,
        letterSpacing = 0.2.sp,
    ),
    labelSmall = base.labelSmall.inGeist(),
)

/** Tabular figures, so numbers that change in place do not shift sideways. */
const val TabularNumbers = "tnum"

/** Addresses and PIN digits: Geist with tabular figures so every digit takes the same width. */
val FigureStyle = TextStyle(fontFamily = Geist, fontWeight = FontWeight.Medium, fontFeatureSettings = TabularNumbers)

@Composable
fun LumenTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = scheme, typography = typography) {
        // Text outside a theme-coloured Surface would otherwise default to black.
        CompositionLocalProvider(LocalContentColor provides LumenColors.TextPrimary, content = content)
    }
}
