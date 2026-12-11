package dev.mhdibrahimcn.torust.ui.downloads

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Icon
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.mhdibrahimcn.torust.DownloadItem
import dev.mhdibrahimcn.torust.DownloadStatus
import dev.mhdibrahimcn.torust.SeedItem
import dev.mhdibrahimcn.torust.SeedStatus
import dev.mhdibrahimcn.torust.ui.Fmt
import dev.mhdibrahimcn.torust.ui.components.BarKind
import dev.mhdibrahimcn.torust.ui.components.ChipKind
import dev.mhdibrahimcn.torust.ui.components.HealthBars
import dev.mhdibrahimcn.torust.ui.components.PillButton
import dev.mhdibrahimcn.torust.ui.components.PillStyle
import dev.mhdibrahimcn.torust.ui.components.RowTile
import dev.mhdibrahimcn.torust.ui.components.SourceBadge
import dev.mhdibrahimcn.torust.ui.components.StatusChip
import dev.mhdibrahimcn.torust.ui.components.TorustProgress
import dev.mhdibrahimcn.torust.ui.components.WavyProgress
import dev.mhdibrahimcn.torust.ui.components.healthFor
import dev.mhdibrahimcn.torust.ui.icons.Lucide
import dev.mhdibrahimcn.torust.ui.theme.TColors
import dev.mhdibrahimcn.torust.ui.theme.TShapes
import dev.mhdibrahimcn.torust.ui.theme.TType
import kotlinx.coroutines.launch

/** Tile icon by kind: disc for ISOs/software, film for movies, link for HTTP. */
fun kindIcon(name: String, isLink: Boolean): ImageVector {
    val n = name.lowercase()
    return when {
        isLink -> Lucide.Link
        n.endsWith(".iso") || n.contains("linux") || n.contains("ubuntu") || n.contains("debian") || n.contains("fedora") -> Lucide.Disc
        n.contains(" s0") || n.contains("episode") -> Lucide.Tv
        n.contains("game") || n.contains("alpha") -> Lucide.Gamepad
        else -> Lucide.Film
    }
}

fun DownloadItem.barKind(): BarKind = when (status) {
    DownloadStatus.DOWNLOADING -> BarKind.DOWNLOADING
    DownloadStatus.PAUSED -> BarKind.PAUSED
    DownloadStatus.FAILED -> BarKind.FAILED
    DownloadStatus.COMPLETED -> BarKind.DONE
    DownloadStatus.QUEUED -> BarKind.QUEUED
}

val DownloadItem.metadataPending: Boolean get() = !isLink && status == DownloadStatus.DOWNLOADING && totalBytes == 0L

/** A direct download whose size the server hasn't reported (yet, or at all). */
val DownloadItem.sizeUnknown: Boolean get() = isLink && http?.sizeKnown != true

/**
 * Row meta bytes. Direct downloads use the compact "164/312 MB" (their row also carries the
 * LINK tag and the connection count), or just "164 MB" while the size is unknown.
 */
fun DownloadItem.bytesText(): String = when {
    sizeUnknown -> Fmt.bytes(downloadedBytes)
    isLink -> Fmt.bytesOf(downloadedBytes, totalBytes).replace(" of ", "/")
    else -> Fmt.bytesOf(downloadedBytes, totalBytes)
}

/** Row badge: what the item is ("LINK" for every direct download, wherever it came from). */
val DownloadItem.linkTag: String? get() = if (isLink) "Link" else null

/** Detail / Add sheet badge: where the link came from ("SHARED" from another app, else "LINK"). */
val DownloadItem.originTag: String? get() = if (!isLink) null
    else if (http?.origin == dev.mhdibrahimcn.torust.LinkOrigin.SHARED) "Shared" else "Link"

/** Live connection count of a direct download: "16 conn"; "connecting" before any byte arrived. */
fun DownloadItem.connText(): String = (http?.connections ?: 0).let { if (it > 0 || downloadedBytes > 0) "$it conn" else "connecting" }

fun DownloadItem.describe(): String = buildString {
    append(name).append(", ")
    append(
        when (status) {
            DownloadStatus.DOWNLOADING -> "Downloading, ${if (sizeUnknown) bytesText() else Fmt.percent(progress)}, ${Fmt.rate(speedBps)}" +
                (etaSeconds?.let { ", ${Fmt.eta(it)} left" } ?: "") + (if (isLink) ", ${connText()}" else "")
            DownloadStatus.QUEUED -> "Queued"
            DownloadStatus.PAUSED -> "Paused at ${if (sizeUnknown) bytesText() else Fmt.percent(progress)}"
            DownloadStatus.FAILED -> "Failed: ${error ?: "unknown error"}"
            DownloadStatus.COMPLETED -> "Done"
        },
    )
}

/**
 * Swipe container (spec 2.8): start->end pauses/resumes and settles back; end->start removes.
 * [canToggle] false (a finished file): only the remove swipe and action are offered.
 */
@Composable
fun SwipeRow(
    paused: Boolean,
    onToggle: () -> Unit,
    onRemove: () -> Unit,
    modifier: Modifier = Modifier,
    canToggle: Boolean = true,
    content: @Composable () -> Unit,
) {
    val state = rememberSwipeToDismissBoxState(positionalThreshold = { it * 0.35f })
    val scope = rememberCoroutineScope()
    val haptics = LocalHapticFeedback.current
    var crossed by remember { mutableStateOf(false) }
    LaunchedEffect(state) {
        snapshotFlow { state.targetValue }.collect {
            val past = it != SwipeToDismissBoxValue.Settled
            if (past && !crossed) haptics.performHapticFeedback(HapticFeedbackType.LongPress)
            crossed = past
        }
    }
    // SwipeToDismissBox re-runs onDismiss when the lambda changes while the box is still
    // swiped (the toggle flips `paused`, which recomposes the row before reset() settles).
    // A stable lambda plus a one-shot guard per gesture keeps one swipe = one toggle.
    val toggle by rememberUpdatedState(onToggle)
    val remove by rememberUpdatedState(onRemove)
    val dismiss: (SwipeToDismissBoxValue) -> Unit = remember(state) {
        var lastToggle = 0L
        { value ->
            when (value) {
                SwipeToDismissBoxValue.StartToEnd -> {
                    val now = android.os.SystemClock.uptimeMillis()
                    if (now - lastToggle > 800) {
                        lastToggle = now
                        toggle()
                    }
                    scope.launch { state.reset() }
                }
                SwipeToDismissBoxValue.EndToStart -> remove()
                SwipeToDismissBoxValue.Settled -> Unit
            }
        }
    }
    SwipeToDismissBox(
        state = state,
        modifier = modifier.semantics {
            customActions = listOfNotNull(
                CustomAccessibilityAction(if (paused) "Resume" else "Pause") { onToggle(); true }.takeIf { canToggle },
                CustomAccessibilityAction("Remove") { onRemove(); true },
            )
        },
        enableDismissFromStartToEnd = canToggle,
        onDismiss = dismiss,
        backgroundContent = {
            val dir = state.dismissDirection
            val fraction = runCatching { state.progress }.getOrDefault(0f)
            val alpha = (fraction / 0.35f).coerceIn(0f, 1f)
            val toStart = dir == SwipeToDismissBoxValue.StartToEnd
            Box(
                Modifier
                    .fillMaxSize()
                    .clip(TShapes.card)
                    .graphicsLayer { this.alpha = if (dir == SwipeToDismissBoxValue.Settled) 0f else alpha }
                    .background(if (toStart) TColors.tan else TColors.redBrand),
                contentAlignment = if (toStart) Alignment.CenterStart else Alignment.CenterEnd,
            ) {
                Column(
                    Modifier.width(120.dp).fillMaxHeight(),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    val fg = if (toStart) TColors.onTan else Color.White
                    Icon(if (!toStart) Lucide.Trash else if (paused) Lucide.Play else Lucide.Pause, null, tint = fg, modifier = Modifier.size(22.dp))
                    Spacer(Modifier.height(6.dp))
                    Text(
                        if (!toStart) "Remove" else if (paused) "Resume" else "Pause",
                        style = TType.bodySmall.copy(fontWeight = FontWeight.Bold), color = fg,
                    )
                }
            }
        },
    ) { content() }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun DownloadCard(
    d: DownloadItem,
    selected: Boolean,
    heldByRule: Boolean,
    onClick: () -> Unit,
    onLongClick: () -> Unit,
    onRetry: () -> Unit,
    onRemove: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val failed = d.status == DownloadStatus.FAILED
    val bg = when {
        selected -> TColors.orangeContainer.compositeOver(TColors.surface1)
        failed -> TColors.redContainer.compositeOver(TColors.surface1)
        else -> TColors.surface1
    }
    Column(
        modifier
            .fillMaxWidth()
            .clip(TShapes.card)
            .background(bg)
            .combinedClickable(onClick = onClick, onLongClick = onLongClick)
            .padding(horizontal = 16.dp, vertical = 14.dp)
            .semantics(mergeDescendants = true) { contentDescription = d.describe() }
            .testTag("download:${d.name}"),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (failed) RowTile(Lucide.Alert, TColors.redContainer, TColors.red)
            else RowTile(kindIcon(d.name, d.isLink))
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text(d.name, style = TType.bodyLarge.copy(fontWeight = FontWeight.SemiBold), color = TColors.text1, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Spacer(Modifier.height(2.dp))
                MetaLine(d, heldByRule)
            }
            Spacer(Modifier.width(8.dp))
            Trailing(d)
        }
        if (failed) {
            Row(Modifier.padding(start = 56.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(d.error ?: "Failed", style = TType.bodySmall.copy(fontWeight = FontWeight.SemiBold), color = TColors.red, modifier = Modifier.weight(1f))
                PillButton("Retry", onRetry, style = PillStyle.TONAL, icon = Lucide.RotateCcw, height = 36.dp)
                Spacer(Modifier.width(4.dp))
                dev.mhdibrahimcn.torust.ui.components.CircleIconButton(Lucide.Trash, "Remove ${d.name}", onRemove, bg = Color.Transparent, tint = TColors.text2, iconSize = 18.dp)
            }
        } else {
            Row(Modifier.padding(start = 56.dp), verticalAlignment = Alignment.CenterVertically) {
                if (d.metadataPending || d.sizeUnknown && d.status == DownloadStatus.DOWNLOADING) {
                    WavyProgress(Modifier.weight(1f))
                } else {
                    TorustProgress(if (d.sizeUnknown && d.status != DownloadStatus.COMPLETED) 0f else d.progress.toFloat(), d.barKind(), Modifier.weight(1f))
                }
                Spacer(Modifier.width(8.dp))
                Text(
                    if (d.metadataPending || d.sizeUnknown && d.status != DownloadStatus.COMPLETED) "" else Fmt.percent(if (d.status == DownloadStatus.COMPLETED) 1.0 else d.progress),
                    style = TType.bodyMedium.merge(TType.num).copy(fontWeight = FontWeight.SemiBold),
                    color = if (d.status == DownloadStatus.QUEUED) TColors.text3 else TColors.text1,
                    textAlign = TextAlign.End,
                    modifier = Modifier.width(48.dp),
                )
            }
        }
    }
}

@Composable
private fun MetaLine(d: DownloadItem, heldByRule: Boolean) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        d.linkTag?.let {
            SourceBadge(it)
            Spacer(Modifier.width(6.dp))
        }
        val host = d.http?.host ?: d.source ?: "direct"
        val text = when {
            d.metadataPending -> "Fetching metadata · ${d.peers} peers"
            d.isLink && d.status == DownloadStatus.QUEUED -> (if (d.sizeUnknown) host else Fmt.bytes(d.totalBytes)) + " · waits for a free slot"
            d.status == DownloadStatus.QUEUED -> "${Fmt.bytes(d.totalBytes)} · waits for a free slot"
            d.isLink && d.status == DownloadStatus.DOWNLOADING -> "${d.bytesText()} · $host"
            d.isLink && d.status == DownloadStatus.COMPLETED -> "${Fmt.bytes(d.downloadedBytes)} · $host"
            d.status == DownloadStatus.PAUSED -> "${d.bytesText()} · " + if (heldByRule) "Wi-Fi only" else "paused"
            d.isLink -> "${d.bytesText()} · $host"
            d.status == DownloadStatus.FAILED -> "${Fmt.bytesOf(d.downloadedBytes, d.totalBytes)}"
            else -> "${Fmt.bytesOf(d.downloadedBytes, d.totalBytes)} · "
        }
        // A link's bytes never ellipsize; its host gives way instead ("164/312 MB · downl…").
        val keep = if (d.isLink && text.contains(" · ")) text.substringBefore(" · ") else null
        if (keep != null) {
            Text(keep, style = TType.bodySmall.merge(TType.num), color = TColors.text2, maxLines = 1, softWrap = false)
            Text(" · " + text.substringAfter(" · "), style = TType.bodySmall.merge(TType.num), color = TColors.text2, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
        } else {
            Text(text, style = TType.bodySmall.merge(TType.num), color = TColors.text2, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
        }
        if (d.status == DownloadStatus.DOWNLOADING && !d.isLink && !d.metadataPending) {
            HealthBars(healthFor(d.peers))
            Spacer(Modifier.width(4.dp))
            Text("${d.peers} peers", style = TType.bodySmall.merge(TType.num), color = TColors.text2, maxLines = 1)
        }
    }
}

@Composable
private fun Trailing(d: DownloadItem) {
    when (d.status) {
        DownloadStatus.DOWNLOADING -> Column(horizontalAlignment = Alignment.End) {
            val (num, unit) = Fmt.rateParts(d.speedBps)
            Row(verticalAlignment = Alignment.Bottom) {
                Icon(Lucide.ArrowDown, null, tint = TColors.orangeText, modifier = Modifier.size(16.dp).padding(bottom = 2.dp))
                Text(num, style = TType.rate, color = TColors.orangeText)
                Text(unit, style = TType.labelSmall, color = TColors.text2, modifier = Modifier.padding(start = 2.dp, bottom = 2.dp))
            }
            // Direct downloads add their parallel connections here (the meta line carries the host).
            val eta = Fmt.etaShort(d.etaSeconds)
            Text((if (d.isLink) listOf(eta.removeSuffix(" left"), d.connText()).filter { it.isNotEmpty() }.joinToString(" · ") else eta).ifEmpty { " " }, style = TType.labelSmall.merge(TType.num).copy(fontWeight = FontWeight.Normal), color = TColors.text2)
        }
        DownloadStatus.QUEUED -> StatusChip("Queued", ChipKind.NEUTRAL)
        DownloadStatus.PAUSED -> StatusChip("Paused", ChipKind.TAN, Lucide.Pause)
        DownloadStatus.FAILED -> StatusChip("Failed", ChipKind.RED, Lucide.Alert)
        DownloadStatus.COMPLETED -> StatusChip("Done", ChipKind.GOLD, Lucide.Check)
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun SeedCard(
    s: SeedItem,
    goal: Double,
    heldByRule: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val done = goal > 0 && s.ratio >= goal
    val paused = s.status != SeedStatus.SEEDING
    Column(
        modifier
            .fillMaxWidth()
            .clip(TShapes.card)
            .background(TColors.surface1)
            .combinedClickable(onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 14.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = "${s.name}, ${if (done) "goal reached" else if (paused) "paused" else "seeding at ${Fmt.rate(s.uploadBps)}"}, ratio ${Fmt.ratio(s.ratio)}"
            }
            .testTag("seed:${s.name}"),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            RowTile(if (done) Lucide.Check else Lucide.UploadLine, TColors.goldContainer, TColors.gold)
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text(s.name, style = TType.bodyLarge.copy(fontWeight = FontWeight.SemiBold), color = TColors.text1, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Spacer(Modifier.height(2.dp))
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(Fmt.bytes(s.sizeBytes) + " · ", style = TType.bodySmall.merge(TType.num), color = TColors.text2)
                    when {
                        done -> Text("goal reached, stopped", style = TType.bodySmall, color = TColors.text2, maxLines = 1)
                        s.status == SeedStatus.MISSING -> Text("files missing", style = TType.bodySmall, color = TColors.red)
                        paused -> Text(if (heldByRule) "paused on mobile data" else "paused", style = TType.bodySmall, color = TColors.text2, maxLines = 1)
                        else -> {
                            HealthBars(healthFor(s.peers))
                            Spacer(Modifier.width(4.dp))
                            Text("${s.peers} peers", style = TType.bodySmall.merge(TType.num), color = TColors.text2)
                        }
                    }
                }
            }
            Spacer(Modifier.width(8.dp))
            when {
                done -> StatusChip("Done", ChipKind.GOLD, Lucide.Check)
                paused -> StatusChip("Paused", ChipKind.TAN, Lucide.Pause)
                else -> Column(horizontalAlignment = Alignment.End) {
                    val (num, unit) = Fmt.rateParts(s.uploadBps)
                    Row(verticalAlignment = Alignment.Bottom) {
                        Icon(Lucide.ArrowUp, null, tint = TColors.tan, modifier = Modifier.size(16.dp).padding(bottom = 2.dp))
                        Text(num, style = TType.rate, color = TColors.tan)
                        Text(unit, style = TType.labelSmall, color = TColors.text2, modifier = Modifier.padding(start = 2.dp, bottom = 2.dp))
                    }
                    Text("${Fmt.bytes(s.uploadedBytes)} sent", style = TType.labelSmall.merge(TType.num).copy(fontWeight = FontWeight.Normal), color = TColors.text2)
                }
            }
        }
        Row(Modifier.padding(start = 56.dp), verticalAlignment = Alignment.CenterVertically) {
            val target = if (goal > 0) goal else 1.0
            TorustProgress((s.ratio / target).toFloat(), if (paused && !done) BarKind.PAUSED else BarKind.DONE, Modifier.weight(1f))
            Text(
                buildAnnotatedString {
                    withStyle(SpanStyle(color = TColors.text1)) { append(Fmt.ratio(s.ratio)) }
                    if (goal > 0) append(" / ${"%.1f".format(goal)}")
                },
                style = TType.bodySmall.merge(TType.num).copy(fontWeight = FontWeight.SemiBold),
                color = TColors.text2,
                textAlign = TextAlign.End,
                modifier = Modifier.width(78.dp),
            )
        }
    }
}

fun Color.compositeOver(bg: Color): Color {
    val a = alpha
    return Color(
        red = red * a + bg.red * (1 - a),
        green = green * a + bg.green * (1 - a),
        blue = blue * a + bg.blue * (1 - a),
        alpha = 1f,
    )
}

@Suppress("unused")
private fun Modifier.noSemantics() = clearAndSetSemantics { }
