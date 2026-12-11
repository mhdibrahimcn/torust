package dev.mhdibrahimcn.torust.ui.components

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.FastOutLinearInEasing
import androidx.compose.animation.core.LinearOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearWavyProgressIndicator
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.mhdibrahimcn.torust.ui.icons.Lucide
import dev.mhdibrahimcn.torust.ui.theme.TColors
import dev.mhdibrahimcn.torust.ui.theme.TShapes
import dev.mhdibrahimcn.torust.ui.theme.TType

enum class BarKind { DOWNLOADING, PAUSED, FAILED, DONE, QUEUED }

/**
 * Expressive linear progress (spec 2.7): pill fill and track separated by a 4 dp gap, a 4 dp stop
 * dot at the track end in the fill colour, orange gradient while downloading.
 */
@Composable
fun TorustProgress(
    progress: Float,
    kind: BarKind,
    modifier: Modifier = Modifier,
    height: Dp = 10.dp,
) {
    val p by animateFloatAsState(progress.coerceIn(0f, 1f), tween(150, easing = LinearOutSlowInEasing), label = "progress")
    val fill = when (kind) {
        BarKind.DOWNLOADING -> TColors.orange
        BarKind.PAUSED -> TColors.tan
        BarKind.FAILED -> TColors.red
        BarKind.DONE -> TColors.gold
        BarKind.QUEUED -> TColors.text3
    }
    Canvas(
        modifier
            .fillMaxWidth()
            .height(height)
            .semantics { progressBarRangeInfo = ProgressBarRangeInfo(p, 0f..1f) },
    ) {
        val h = size.height
        val r = CornerRadius(h / 2, h / 2)
        val gap = 4.dp.toPx()
        val w = size.width
        val fillW = if (kind == BarKind.QUEUED) 0f else (w * p).coerceAtLeast(if (p > 0f) h else 0f)
        if (fillW > 0f) {
            val brush = if (kind == BarKind.DOWNLOADING) {
                Brush.horizontalGradient(listOf(TColors.orange, TColors.orangeLight), endX = w)
            } else Brush.linearGradient(listOf(fill, fill))
            drawRoundRect(brush, size = Size(fillW, h), cornerRadius = r)
        }
        val trackStart = if (fillW > 0f) fillW + gap else 0f
        if (trackStart < w) {
            drawRoundRect(TColors.surface3, topLeft = Offset(trackStart, 0f), size = Size(w - trackStart, h), cornerRadius = r)
            val dot = 4.dp.toPx()
            if (w - trackStart > h) {
                drawCircle(fill, radius = dot / 2, center = Offset(w - h / 2, h / 2))
            }
        }
    }
}

/** Unknown total (fetching metadata). */
@Composable
fun WavyProgress(modifier: Modifier = Modifier) {
    LinearWavyProgressIndicator(
        modifier = modifier.fillMaxWidth(),
        color = TColors.orange,
        trackColor = TColors.surface3,
    )
}

/** 3 bars 3 dp wide, 4/7/10 tall; [filled] of them gold. */
@Composable
fun HealthBars(filled: Int, modifier: Modifier = Modifier) {
    Canvas(modifier.size(width = 13.dp, height = 10.dp)) {
        val bw = 3.dp.toPx()
        val gap = 2.dp.toPx()
        listOf(4, 7, 10).forEachIndexed { i, hDp ->
            val h = hDp.dp.toPx()
            drawRoundRect(
                if (i < filled) TColors.gold else TColors.surface3,
                topLeft = Offset(i * (bw + gap), size.height - h),
                size = Size(bw, h),
                cornerRadius = CornerRadius(1.dp.toPx()),
            )
        }
    }
}

fun healthFor(peers: Int): Int = when {
    peers >= 30 -> 3
    peers >= 10 -> 2
    peers >= 1 -> 1
    else -> 0
}

fun seederColor(seeders: Int): Color = when {
    seeders > 50 -> TColors.gold
    seeders > 0 -> TColors.tan
    else -> TColors.red
}

enum class ChipKind { ORANGE, TAN, GOLD, RED, NEUTRAL }

@Composable
fun StatusChip(text: String, kind: ChipKind, icon: ImageVector? = null, modifier: Modifier = Modifier) {
    val (bg, fg) = when (kind) {
        ChipKind.ORANGE -> TColors.orangeContainer to TColors.orangeText
        ChipKind.TAN -> TColors.tanContainer to TColors.tan
        ChipKind.GOLD -> TColors.goldContainer to TColors.gold
        ChipKind.RED -> TColors.redContainer to TColors.red
        ChipKind.NEUTRAL -> TColors.surface2 to TColors.text2
    }
    Row(
        modifier
            .clip(TShapes.pill)
            .background(bg)
            .padding(horizontal = 9.dp, vertical = 3.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) {
            Icon(icon, null, tint = fg, modifier = Modifier.size(12.dp))
            Spacer(Modifier.width(4.dp))
        }
        Text(text, style = TType.labelSmall.copy(fontWeight = FontWeight.SemiBold), color = fg, maxLines = 1)
    }
}

/** "TPB" style badge: 11/700 tan text, 1 dp tan@45% border, pill. */
@Composable
fun SourceBadge(label: String, color: Color = TColors.tan) {
    Text(
        label.uppercase(),
        style = TType.badge,
        color = color,
        modifier = Modifier
            .border(1.dp, color.copy(alpha = 0.45f), TShapes.pill)
            .padding(horizontal = 6.dp, vertical = 1.dp),
    )
}

data class SegItem<T>(val key: T, val label: String, val count: Int?)

/** Spec 2.3: pill track, selected segment surface3, counts in orange when selected; right edge fades. */
@Composable
fun <T> Segments(
    items: List<SegItem<T>>,
    selected: T,
    onSelect: (T) -> Unit,
    modifier: Modifier = Modifier,
    fill: Boolean = false,
) {
    val scroll = rememberScrollState()
    Box(
        modifier
            .graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen)
            .drawWithContent {
                drawContent()
                // Fade only an edge that really has more content behind it.
                if (!fill && scroll.canScrollForward) {
                    drawRect(Brush.horizontalGradient(0.88f to Color.Black, 1f to Color.Transparent), blendMode = BlendMode.DstIn)
                }
                if (!fill && scroll.canScrollBackward) {
                    drawRect(Brush.horizontalGradient(0f to Color.Transparent, 0.12f to Color.Black), blendMode = BlendMode.DstIn)
                }
            },
    ) {
        Row(
            Modifier
                .then(if (fill) Modifier.fillMaxWidth() else Modifier.horizontalScroll(scroll))
                .clip(TShapes.pill)
                .background(TColors.surface1)
                .border(1.dp, TColors.hairline, TShapes.pill)
                .padding(4.dp),
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            items.forEach { item ->
                val on = item.key == selected
                val bg by animateColorAsState(if (on) TColors.surface3 else Color.Transparent, spring(1f, 1600f), label = "seg")
                Row(
                    Modifier
                        .then(if (fill) Modifier.weight(1f) else Modifier)
                        .height(36.dp)
                        .clip(TShapes.pill)
                        .background(bg)
                        .clickable(role = Role.Tab) { onSelect(item.key) }
                        .padding(horizontal = 12.dp)
                        .semantics { contentDescription = "${item.label}${item.count?.let { ", $it" } ?: ""}" },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.Center,
                ) {
                    Text(
                        item.label,
                        style = TType.bodyMedium.copy(fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium),
                        color = if (on) TColors.text1 else TColors.text2,
                        maxLines = 1,
                    )
                    if (item.count != null) {
                        Spacer(Modifier.width(6.dp))
                        Text(
                            "${item.count}",
                            style = TType.bodySmall.merge(TType.num).copy(fontWeight = FontWeight.SemiBold),
                            color = if (on) TColors.orangeText else TColors.text3,
                        )
                    }
                }
            }
        }
    }
}

enum class PillStyle { FILLED, TONAL, DESTRUCTIVE, OUTLINE }

@Composable
fun PillButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    style: PillStyle = PillStyle.FILLED,
    icon: ImageVector? = null,
    enabled: Boolean = true,
    height: Dp = 52.dp,
    highlighted: Boolean = false,
) {
    val (bg, fg) = when (style) {
        PillStyle.FILLED -> TColors.orange to Color.White
        PillStyle.TONAL -> (if (highlighted) TColors.orangeContainer else TColors.surface3) to (if (highlighted) TColors.orangeText else TColors.text1)
        PillStyle.DESTRUCTIVE -> TColors.redContainer to TColors.red
        PillStyle.OUTLINE -> TColors.surface2 to TColors.text1
    }
    Surface(
        onClick = onClick,
        enabled = enabled,
        shape = TShapes.pill,
        color = if (enabled) bg else TColors.surface3,
        contentColor = if (enabled) fg else TColors.text3,
        modifier = modifier.height(height),
    ) {
        Row(
            Modifier.padding(horizontal = 18.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.Center,
        ) {
            if (icon != null) {
                Icon(icon, null, modifier = Modifier.size(if (height < 48.dp) 16.dp else 20.dp))
                Spacer(Modifier.width(8.dp))
            }
            Text(
                text,
                style = TType.bodyLarge.copy(fontWeight = if (style == PillStyle.FILLED) FontWeight.Bold else FontWeight.SemiBold, fontSize = if (height < 48.dp) 14.sp else 15.sp),
                maxLines = 1,
            )
        }
    }
}

/** 40 dp visual circle inside a 48 dp target. */
@Composable
fun CircleIconButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    bg: Color = TColors.surface2,
    tint: Color = TColors.text1,
    size: Dp = 40.dp,
    iconSize: Dp = 20.dp,
) {
    Box(
        modifier
            .size(48.dp)
            .clip(CircleShape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { this.contentDescription = contentDescription },
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.size(size).clip(CircleShape).background(bg), contentAlignment = Alignment.Center) {
            Icon(icon, null, tint = tint, modifier = Modifier.size(iconSize))
        }
    }
}

@Composable
fun RowTile(icon: ImageVector, bg: Color = TColors.surface2, tint: Color = TColors.tan, size: Dp = 44.dp, dashed: Boolean = false) {
    Box(
        Modifier.size(size).clip(TShapes.icon).background(bg),
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, null, tint = tint, modifier = Modifier.size(20.dp))
    }
}

@Composable
fun StatTile(caption: String, value: String, icon: ImageVector?, color: Color, modifier: Modifier = Modifier, suffix: String? = null, leading: (@Composable () -> Unit)? = null) {
    Column(
        modifier
            .clip(TShapes.tile)
            .background(TColors.surface2)
            .padding(horizontal = 16.dp, vertical = 12.dp),
    ) {
        Text(caption, style = TType.labelSmall, color = TColors.text2)
        Spacer(Modifier.height(4.dp))
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (leading != null) {
                leading(); Spacer(Modifier.width(8.dp))
            } else if (icon != null) {
                Icon(icon, null, tint = color, modifier = Modifier.size(20.dp)); Spacer(Modifier.width(6.dp))
            }
            Text(value, style = TType.tileValue, color = color, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
            if (suffix != null) Text(" $suffix", style = TType.bodySmall.merge(TType.num), color = TColors.text2)
        }
    }
}

@Composable
fun TorustSwitch(checked: Boolean, onCheckedChange: (Boolean) -> Unit, modifier: Modifier = Modifier) {
    Switch(
        checked = checked,
        onCheckedChange = onCheckedChange,
        modifier = modifier,
        colors = SwitchDefaults.colors(
            checkedTrackColor = TColors.orange,
            checkedThumbColor = Color.White,
            checkedBorderColor = TColors.orange,
            uncheckedTrackColor = TColors.surface3,
            uncheckedThumbColor = TColors.text3,
            uncheckedBorderColor = TColors.text3,
        ),
    )
}

@Composable
fun Stepper(value: Int, onChange: (Int) -> Unit, min: Int = 0, max: Int = 20, label: (Int) -> String = { "$it" }) {
    Row(
        // 48dp tall for the StepButtons' touch targets; the visible pill stays 40dp (4dp inset top and bottom),
        // and the buttons' own 8dp hit margin replaces the old horizontal padding.
        Modifier.height(48.dp).drawBehind {
            val inset = 4.dp.toPx()
            drawRoundRect(
                TColors.surface2,
                topLeft = androidx.compose.ui.geometry.Offset(0f, inset),
                size = androidx.compose.ui.geometry.Size(size.width, size.height - 2 * inset),
                cornerRadius = androidx.compose.ui.geometry.CornerRadius((size.height - 2 * inset) / 2),
            )
        },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        StepButton(Lucide.Minus, "Decrease", enabled = value > min) { onChange(value - 1) }
        Text(
            label(value),
            style = TType.bodyLarge.merge(TType.num).copy(fontWeight = FontWeight.Bold),
            color = TColors.text1,
            modifier = Modifier.widthIn(min = 28.dp).semantics { contentDescription = "Value ${label(value)}" },
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
        StepButton(Lucide.Plus, "Increase", enabled = value < max) { onChange(value + 1) }
    }
}

@Composable
private fun StepButton(icon: ImageVector, cd: String, enabled: Boolean, onClick: () -> Unit) {
    // 48dp touch target, 32dp visual.
    Box(
        Modifier.size(48.dp).clip(CircleShape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = cd },
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.size(32.dp), contentAlignment = Alignment.Center) {
            Icon(icon, null, tint = if (enabled) TColors.text1 else TColors.text3, modifier = Modifier.size(16.dp))
        }
    }
}

/** 22 dp checkbox, radius 7, orange when on (spec 2.5). */
@Composable
fun TorustCheckbox(checked: Boolean, modifier: Modifier = Modifier) {
    val bg by animateColorAsState(if (checked) TColors.orange else Color.Transparent, tween(150, easing = FastOutLinearInEasing), label = "cb")
    Box(
        modifier
            .size(22.dp)
            .clip(TShapes.checkbox)
            .background(bg)
            .then(if (checked) Modifier else Modifier.border(2.dp, TColors.checkboxBorder, TShapes.checkbox)),
        contentAlignment = Alignment.Center,
    ) {
        if (checked) Icon(Lucide.Check, null, tint = Color.White, modifier = Modifier.size(15.dp))
    }
}

@Composable
fun SectionHeader(text: String, modifier: Modifier = Modifier) {
    Text(
        text,
        style = TType.bodyMedium.copy(fontWeight = FontWeight.SemiBold),
        color = TColors.orangeText,
        modifier = modifier.padding(start = 24.dp, top = 18.dp, bottom = 8.dp),
    )
}

@Composable
fun Card26(modifier: Modifier = Modifier, color: Color = TColors.surface1, content: @Composable () -> Unit) {
    Surface(shape = TShapes.card, color = color, modifier = modifier, content = content)
}

/** Text that never jitters while numbers tick. */
@Composable
fun NumText(text: String, color: Color, style: androidx.compose.ui.text.TextStyle = TType.bodySmall, modifier: Modifier = Modifier) {
    Text(text, style = style.merge(TType.num), color = color, modifier = modifier, maxLines = 1, overflow = TextOverflow.Clip)
}

@Composable
fun RowScope.Grow() = Spacer(Modifier.weight(1f))

val ScreenPadding = PaddingValues(horizontal = 16.dp)

@Composable
fun outlinedBorder(color: Color = TColors.outline) = BorderStroke(1.dp, color)
