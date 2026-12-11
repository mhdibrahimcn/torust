package dev.mhdibrahimcn.torust.ui.theme

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialExpressiveTheme
import androidx.compose.material3.MotionScheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import dev.mhdibrahimcn.torust.R

/** Spec 1.1. Dark is the hero theme; orange only where something acts or moves. */
object TColors {
    val bg = Color(0xFF1C1C1E)
    val surface1 = Color(0xFF26262A)
    val surface2 = Color(0xFF2F2F34)
    val surface3 = Color(0xFF38383E)
    val navBar = Color(0xFF222225)
    val outline = Color(0xFF3A3A40)
    val text1 = Color(0xFFF4F1EE)
    val text2 = Color(0xFFA7A3A0)
    val text3 = Color(0xFF6E6B69)
    val orange = Color(0xFFF74C00)
    val orangeLight = Color(0xFFFF8A3D)
    val orangeText = Color(0xFFFF6A2E)
    val orangeContainer = Color(0x29F74C00) // 16%
    val tan = Color(0xFFDEA584)
    val tanContainer = Color(0x24DEA584) // 14%
    val onTan = Color(0xFF2A1A10)
    val gold = Color(0xFFFFD166)
    val goldContainer = Color(0x21FFD166) // 13%
    val red = Color(0xFFEF5A46)
    val redBrand = Color(0xFFCE412B)
    val redContainer = Color(0x29CE412B) // 16%
    val scrim = Color(0x9E080809) // 62%
    val inverseSurface = Color(0xFFECE8E4)
    val inversePrimary = Color(0xFFC43D00)
    val checkboxBorder = Color(0xFF77736F)
    val hairline = Color(0x0AFFFFFF)
    val divider = Color(0x08FFFFFF)
}

private val darkScheme = darkColorScheme(
    primary = TColors.orange,
    onPrimary = Color.White,
    primaryContainer = TColors.orangeContainer,
    onPrimaryContainer = TColors.orangeText,
    secondary = TColors.tan,
    onSecondary = TColors.onTan,
    secondaryContainer = TColors.tanContainer,
    onSecondaryContainer = TColors.tan,
    tertiary = TColors.gold,
    onTertiary = TColors.bg,
    tertiaryContainer = TColors.goldContainer,
    onTertiaryContainer = TColors.gold,
    error = TColors.red,
    onError = Color.White,
    errorContainer = TColors.redContainer,
    onErrorContainer = TColors.red,
    background = TColors.bg,
    onBackground = TColors.text1,
    surface = TColors.bg,
    onSurface = TColors.text1,
    surfaceVariant = TColors.surface2,
    onSurfaceVariant = TColors.text2,
    surfaceContainerLowest = TColors.bg,
    surfaceContainerLow = TColors.navBar,
    surfaceContainer = TColors.surface1,
    surfaceContainerHigh = TColors.surface2,
    surfaceContainerHighest = TColors.surface3,
    surfaceBright = TColors.surface3,
    surfaceDim = TColors.bg,
    outline = TColors.text3,
    outlineVariant = TColors.outline,
    scrim = Color(0xFF080809),
    inverseSurface = TColors.inverseSurface,
    inverseOnSurface = TColors.bg,
    inversePrimary = TColors.inversePrimary,
)

val Inter = FontFamily(
    Font(R.font.inter_regular, FontWeight.Normal),
    Font(R.font.inter_medium, FontWeight.Medium),
    Font(R.font.inter_semibold, FontWeight.SemiBold),
    Font(R.font.inter_bold, FontWeight.Bold),
)
val Mono = FontFamily(
    Font(R.font.jetbrains_mono_regular, FontWeight.Normal),
    Font(R.font.jetbrains_mono_medium, FontWeight.Medium),
)

private fun style(size: Int, line: Int, weight: FontWeight, tracking: Double = 0.0) = TextStyle(
    fontFamily = Inter,
    fontSize = size.sp,
    lineHeight = line.sp,
    fontWeight = weight,
    letterSpacing = tracking.em,
)

/** Spec 1.2 type scale. */
object TType {
    val display = style(60, 60, FontWeight.Bold, -0.03).copy(fontFeatureSettings = "tnum")
    val headlineLarge = style(34, 40, FontWeight.Bold, -0.025)
    val headlineMedium = style(28, 34, FontWeight.Bold, -0.02)
    val wordmark = style(26, 32, FontWeight.Bold, -0.03)
    val titleLarge = style(22, 28, FontWeight.Bold, -0.01)
    val titleMedium = style(17, 24, FontWeight.Medium)
    val rate = style(19, 24, FontWeight.Bold).copy(fontFeatureSettings = "tnum")
    val tileValue = style(20, 26, FontWeight.Bold).copy(fontFeatureSettings = "tnum")
    val bodyLarge = style(15, 22, FontWeight.Medium)
    val bodyMedium = style(14, 20, FontWeight.Normal)
    val bodySmall = style(13, 18, FontWeight.Normal)
    val labelSmall = style(12, 16, FontWeight.Medium)
    val badge = style(11, 14, FontWeight.Bold, 0.02)
    val mono = TextStyle(fontFamily = Mono, fontSize = 13.sp, lineHeight = 18.sp)
    val num = TextStyle(fontFeatureSettings = "tnum")
}

private val typography = Typography(
    displayLarge = TType.display,
    headlineLarge = TType.headlineLarge,
    headlineMedium = TType.headlineMedium,
    titleLarge = TType.titleLarge,
    titleMedium = TType.titleMedium,
    titleSmall = style(15, 22, FontWeight.SemiBold),
    bodyLarge = TType.bodyLarge,
    bodyMedium = TType.bodyMedium,
    bodySmall = TType.bodySmall,
    labelLarge = style(15, 20, FontWeight.SemiBold),
    labelMedium = style(13, 18, FontWeight.SemiBold),
    labelSmall = TType.labelSmall,
)

/** Spec 1.4 shape scale. */
object TShapes {
    val card = RoundedCornerShape(26.dp)
    val tile = RoundedCornerShape(20.dp)
    val tileLarge = RoundedCornerShape(22.dp)
    val icon = RoundedCornerShape(14.dp)
    val sheet = RoundedCornerShape(topStart = 32.dp, topEnd = 32.dp)
    val fab = RoundedCornerShape(22.dp)
    val checkbox = RoundedCornerShape(7.dp)
    val chipSquare = RoundedCornerShape(12.dp)
    val pill = RoundedCornerShape(percent = 50)
}

private val shapes = Shapes(
    extraSmall = RoundedCornerShape(7.dp),
    small = RoundedCornerShape(12.dp),
    medium = RoundedCornerShape(14.dp),
    large = RoundedCornerShape(26.dp),
    extraLarge = RoundedCornerShape(32.dp),
)

@Composable
fun TorustTheme(content: @Composable () -> Unit) {
    MaterialExpressiveTheme(
        colorScheme = darkScheme,
        typography = typography,
        shapes = shapes,
        motionScheme = MotionScheme.expressive(),
        content = content,
    )
}
