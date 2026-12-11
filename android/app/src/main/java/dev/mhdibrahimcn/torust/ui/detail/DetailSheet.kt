package dev.mhdibrahimcn.torust.ui.detail

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.mhdibrahimcn.torust.DownloadItem
import dev.mhdibrahimcn.torust.DownloadStatus
import dev.mhdibrahimcn.torust.SeedItem
import dev.mhdibrahimcn.torust.SeedStatus
import dev.mhdibrahimcn.torust.data.RateSampler
import dev.mhdibrahimcn.torust.ui.Fmt
import dev.mhdibrahimcn.torust.ui.components.BarKind
import dev.mhdibrahimcn.torust.ui.components.ChipKind
import dev.mhdibrahimcn.torust.ui.components.CircleIconButton
import dev.mhdibrahimcn.torust.ui.components.HealthBars
import dev.mhdibrahimcn.torust.ui.components.PillButton
import dev.mhdibrahimcn.torust.ui.components.PillStyle
import dev.mhdibrahimcn.torust.ui.components.SegItem
import dev.mhdibrahimcn.torust.ui.components.Segments
import dev.mhdibrahimcn.torust.ui.components.StatTile
import dev.mhdibrahimcn.torust.ui.components.StatusChip
import dev.mhdibrahimcn.torust.ui.components.TorustProgress
import dev.mhdibrahimcn.torust.ui.components.WavyProgress
import dev.mhdibrahimcn.torust.ui.components.healthFor
import dev.mhdibrahimcn.torust.ui.downloads.barKind
import dev.mhdibrahimcn.torust.ui.downloads.metadataPending
import dev.mhdibrahimcn.torust.ui.icons.Lucide
import dev.mhdibrahimcn.torust.ui.theme.TColors
import dev.mhdibrahimcn.torust.ui.theme.TType

/** What the sheet shows: a download, or a finished item that's seeding. */
sealed interface DetailItem {
    val id: String
    val name: String

    data class Download(val d: DownloadItem) : DetailItem {
        override val id get() = d.id
        override val name get() = d.name
    }

    data class Seed(val s: SeedItem, val goal: Double) : DetailItem {
        override val id get() = s.id
        override val name get() = s.name
    }
}

data class DetailActions(
    val togglePause: () -> Unit = {},
    val retry: () -> Unit = {},
    val remove: (deleteFiles: Boolean) -> Unit = {},
    val copyMagnet: () -> Unit = {},
    val shareMagnet: () -> Unit = {},
    val export: () -> Unit = {},
    /** Direct downloads: copy the link / open the finished file. */
    val copyLink: () -> Unit = {},
    val open: () -> Unit = {},
)

enum class DetailTab(val label: String) { FILES("Files"), PEERS("Peers"), TRACKERS("Trackers"), SPEED("Speed") }

@Composable
fun DetailSheetContent(
    item: DetailItem,
    samples: List<RateSampler.Sample>,
    trackers: List<String>,
    actions: DetailActions,
    modifier: Modifier = Modifier,
) {
    var tab by remember { mutableStateOf(DetailTab.SPEED) }
    var menu by remember { mutableStateOf(false) }
    var confirmDelete by remember { mutableStateOf(false) }
    val download = (item as? DetailItem.Download)?.d
    val seed = (item as? DetailItem.Seed)?.s
    val isLink = download?.isLink == true
    val finished = seed != null
    if (download != null && download.http != null) {
        HttpDetailContent(download, samples, actions, modifier)
        return
    }

    Column(
        modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            StatusFor(item)
            Spacer(Modifier.weight(1f))
            if (!isLink) CircleIconButton(Lucide.Copy, "Copy magnet", actions.copyMagnet, iconSize = 18.dp)
            Box {
                CircleIconButton(Lucide.MoreVertical, "More", { menu = true }, iconSize = 18.dp)
                DropdownMenu(menu, { menu = false }, containerColor = TColors.surface2) {
                    if (finished) DropdownMenuItem(text = { Text("Export to Downloads") }, leadingIcon = { Icon(Lucide.Export, null) }, onClick = { menu = false; actions.export() })
                    if (!isLink) DropdownMenuItem(text = { Text("Share magnet") }, leadingIcon = { Icon(Lucide.Share, null) }, onClick = { menu = false; actions.shareMagnet() })
                    DropdownMenuItem(
                        text = { Text("Remove and delete files", color = TColors.red) },
                        leadingIcon = { Icon(Lucide.Trash, null, tint = TColors.red) },
                        onClick = { menu = false; confirmDelete = true },
                    )
                }
            }
        }
        Text(item.name, style = TType.titleLarge, color = TColors.text1, maxLines = 2, overflow = TextOverflow.Ellipsis)

        // Big number
        when {
            download?.metadataPending == true -> {
                Text("Fetching metadata", style = TType.headlineMedium, color = TColors.text1)
                WavyProgress(Modifier.height(12.dp))
            }
            download != null -> {
                Row(verticalAlignment = Alignment.Bottom) {
                    Text(
                        buildAnnotatedString {
                            append("${(download.progress * 100).toInt()}")
                            withStyle(SpanStyle(fontSize = 28.sp, fontWeight = FontWeight.SemiBold)) { append("%") }
                        },
                        style = TType.display, color = TColors.text1,
                    )
                    Spacer(Modifier.width(10.dp))
                    Text(
                        Fmt.bytesOf(download.downloadedBytes, download.totalBytes) +
                            (download.etaSeconds?.takeIf { download.status == DownloadStatus.DOWNLOADING }?.let { " · ${Fmt.eta(it)} left" } ?: ""),
                        style = TType.bodyMedium.merge(TType.num), color = TColors.text2, modifier = Modifier.padding(bottom = 10.dp),
                    )
                }
                TorustProgress(download.progress.toFloat(), download.barKind(), height = 12.dp)
            }
            seed != null -> {
                val goal = (item as DetailItem.Seed).goal
                Row(verticalAlignment = Alignment.Bottom) {
                    Text(Fmt.ratio(seed.ratio), style = TType.display, color = TColors.gold)
                    Spacer(Modifier.width(10.dp))
                    Text(
                        "ratio · ${Fmt.bytes(seed.uploadedBytes)} sent" + if (goal > 0) " · goal ${"%.1f".format(goal)}" else "",
                        style = TType.bodyMedium.merge(TType.num), color = TColors.text2, modifier = Modifier.padding(bottom = 10.dp),
                    )
                }
                TorustProgress((seed.ratio / if (goal > 0) goal else 1.0).toFloat(), if (seed.status == SeedStatus.SEEDING) BarKind.DONE else BarKind.PAUSED, height = 12.dp)
            }
        }

        if (download?.status == DownloadStatus.FAILED) {
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(TColors.redContainer).padding(16.dp)) {
                Text(download.error ?: "Failed", style = TType.bodyMedium.copy(fontWeight = FontWeight.SemiBold), color = TColors.red)
                Spacer(Modifier.height(10.dp))
                PillButton("Retry", actions.retry, icon = Lucide.RotateCcw, height = 44.dp)
            }
        }

        // Actions
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            val paused = download?.status == DownloadStatus.PAUSED || seed != null && seed.status != SeedStatus.SEEDING
            if (download?.status != DownloadStatus.FAILED) {
                PillButton(if (paused) "Resume" else "Pause", actions.togglePause, style = PillStyle.TONAL,
                    icon = if (paused) Lucide.Play else Lucide.Pause, height = 44.dp, modifier = Modifier.weight(1f))
            }
            if (!isLink) PillButton("Magnet", actions.shareMagnet, style = PillStyle.TONAL, icon = Lucide.Magnet, height = 44.dp, modifier = Modifier.weight(1f))
            PillButton("Remove", { actions.remove(false) }, style = PillStyle.DESTRUCTIVE, icon = Lucide.Trash, height = 44.dp, modifier = Modifier.weight(1f))
        }

        // Tiles
        val down = download?.speedBps ?: 0
        val up = download?.uploadBps ?: seed?.uploadBps ?: 0
        val peers = download?.peers ?: seed?.peers ?: 0
        val ratio = seed?.ratio ?: download?.let { if (it.downloadedBytes > 0) 0.0 else 0.0 } ?: 0.0
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            StatTile("Download", Fmt.rate(down), Lucide.ArrowDown, TColors.orangeText, Modifier.weight(1f))
            StatTile("Upload", Fmt.rate(up), Lucide.ArrowUp, TColors.tan, Modifier.weight(1f))
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            StatTile("Peers", "$peers", null, TColors.text1, Modifier.weight(1f), leading = { HealthBars(healthFor(peers)) })
            StatTile("Ratio", Fmt.ratio(ratio), null, if (finished) TColors.gold else TColors.text1, Modifier.weight(1f))
        }

        val tabs = if (isLink) listOf(DetailTab.SPEED) else DetailTab.entries
        val counts = mapOf(DetailTab.FILES to 1, DetailTab.PEERS to peers, DetailTab.TRACKERS to trackers.size)
        Segments(tabs.map { SegItem(it, it.label, counts[it]) }, tab, { tab = it }, fill = true)

        when (tab) {
            DetailTab.FILES -> FilesTab(item, download, seed)
            DetailTab.PEERS -> InfoList(
                listOf("Connected" to "$peers peers", "Down" to Fmt.rate(down), "Up" to Fmt.rate(up)),
                note = "Per-peer detail arrives when the engine reports it.",
            )
            DetailTab.TRACKERS -> InfoList(
                trackers.map { it.removePrefix("udp://").removePrefix("https://").substringBefore("/announce") to "OK" } +
                    listOf("DHT" to "on", "PeX" to "on", "LSD" to "on"),
            )
            DetailTab.SPEED -> SpeedCard(samples, showDown = !finished)
        }
    }

    if (confirmDelete) {
        AlertDialog(
            onDismissRequest = { confirmDelete = false },
            containerColor = TColors.surface1,
            title = { Text("Remove and delete files?") },
            text = { Text("${item.name} and its files will be gone from this phone.", color = TColors.text2) },
            confirmButton = { TextButton({ confirmDelete = false; actions.remove(true) }) { Text("Delete", color = TColors.red) } },
            dismissButton = { TextButton({ confirmDelete = false }) { Text("Cancel", color = TColors.text2) } },
        )
    }
}

@Composable
internal fun StatusFor(item: DetailItem) {
    when (item) {
        is DetailItem.Download -> when (item.d.status) {
            DownloadStatus.DOWNLOADING -> if (item.d.metadataPending) StatusChip("Checking", ChipKind.NEUTRAL) else StatusChip("Downloading", ChipKind.ORANGE, Lucide.ArrowDown)
            DownloadStatus.QUEUED -> StatusChip("Queued", ChipKind.NEUTRAL)
            DownloadStatus.PAUSED -> StatusChip("Paused", ChipKind.TAN, Lucide.Pause)
            DownloadStatus.FAILED -> StatusChip("Failed", ChipKind.RED, Lucide.Alert)
            DownloadStatus.COMPLETED -> StatusChip("Done", ChipKind.GOLD, Lucide.Check)
        }
        is DetailItem.Seed -> if (item.s.status == SeedStatus.SEEDING) StatusChip("Seeding", ChipKind.GOLD, Lucide.ArrowUp)
        else StatusChip("Paused", ChipKind.TAN, Lucide.Pause)
    }
}

@Composable
private fun FilesTab(item: DetailItem, d: DownloadItem?, s: SeedItem?) {
    val size = d?.totalBytes ?: s?.sizeBytes ?: 0
    val p = d?.progress ?: 1.0
    InfoList(
        listOf(item.name to (Fmt.bytes(size) + " · " + if (p >= 1.0) "done" else Fmt.percent(p))),
        note = "Per-file priority (skip, normal, high) arrives with the engine.",
        valueColor = if (p >= 1.0) TColors.gold else TColors.orangeText,
    )
}

@Composable
internal fun InfoList(rows: List<Pair<String, String>>, note: String? = null, valueColor: Color = TColors.text2) {
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp)).background(TColors.surface2)) {
        rows.forEachIndexed { i, (k, v) ->
            if (i > 0) HorizontalDivider(color = TColors.divider)
            Row(Modifier.padding(horizontal = 16.dp, vertical = 12.dp)) {
                Text(k, style = TType.bodyMedium, color = TColors.text1, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                Spacer(Modifier.width(8.dp))
                Text(v, style = TType.bodySmall.merge(TType.num).copy(fontWeight = FontWeight.SemiBold), color = valueColor)
            }
        }
        if (note != null) Text(note, style = TType.bodySmall, color = TColors.text3, modifier = Modifier.padding(16.dp))
    }
}

@Composable
internal fun SpeedCard(samples: List<RateSampler.Sample>, showDown: Boolean, showUp: Boolean = true) {
    var range by remember { mutableStateOf(600) }
    val window = samples.takeLast(range)
    val peak = window.maxOfOrNull { if (showDown) it.down else it.up } ?: 0
    val avg = if (window.isEmpty()) 0 else window.sumOf { if (showDown) it.down else it.up } / window.size
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp)).background(TColors.surface2).padding(16.dp).testTag("speedCard"),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Legend(TColors.orange, "Down")
            if (showUp) {
                Spacer(Modifier.width(12.dp))
                Legend(TColors.tan, "Up")
            }
            Spacer(Modifier.weight(1f))
            Segments(listOf(SegItem(60, "1m", null), SegItem(600, "10m", null), SegItem(3600, "1h", null)), range, { range = it })
        }
        Graph(window, showDown, showUp, Modifier.fillMaxWidth().height(120.dp))
        Row {
            Text(if (range >= 3600) "1 h ago" else if (range >= 600) "10 min ago" else "1 min ago", style = TType.labelSmall, color = TColors.text3)
            Spacer(Modifier.weight(1f))
            Text("peak ${Fmt.rate(peak)}", style = TType.labelSmall.merge(TType.num), color = TColors.text3)
            Spacer(Modifier.weight(1f))
            Text("now", style = TType.labelSmall, color = TColors.text3)
        }
    }
    Column {
        KeyValue(if (showDown) "Average down" else "Average up", Fmt.rate(avg))
        KeyValue("Peak", Fmt.rate(peak))
    }
}

@Composable
private fun KeyValue(k: String, v: String) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 8.dp)) {
        Text(k, style = TType.bodyMedium, color = TColors.text2, modifier = Modifier.weight(1f))
        Text(v, style = TType.bodyMedium.merge(TType.num).copy(fontWeight = FontWeight.Bold), color = TColors.text1)
    }
}

@Composable
private fun Legend(color: Color, label: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(width = 10.dp, height = 3.dp).clip(RoundedCornerShape(2.dp)).background(color))
        Spacer(Modifier.width(6.dp))
        Text(label, style = TType.labelSmall, color = TColors.text2)
    }
}

/** Orange 2.5 down line with a 35%->0 gradient area, tan 2 up line, 3 faint grid lines, end dot. */
@Composable
private fun Graph(samples: List<RateSampler.Sample>, showDown: Boolean, showUp: Boolean, modifier: Modifier) {
    Canvas(modifier) {
        val grid = Color.White.copy(alpha = 0.05f)
        for (i in 1..3) {
            val y = size.height * i / 4f
            drawLine(grid, Offset(0f, y), Offset(size.width, y), strokeWidth = 1.dp.toPx())
        }
        if (samples.size < 2) return@Canvas
        val max = samples.maxOf { if (showUp) maxOf(it.down, it.up) else it.down }.coerceAtLeast(1).toFloat() * 1.15f
        val dx = size.width / (samples.size - 1)
        fun line(values: List<Long>): Path = Path().apply {
            values.forEachIndexed { i, v ->
                val x = i * dx
                val y = size.height - v / max * size.height
                if (i == 0) moveTo(x, y) else lineTo(x, y)
            }
        }
        if (showDown) {
            val downs = samples.map { it.down }
            val p = line(downs)
            val area = Path().apply { addPath(p); lineTo(size.width, size.height); lineTo(0f, size.height); close() }
            drawPath(area, Brush.verticalGradient(listOf(TColors.orange.copy(alpha = 0.35f), TColors.orange.copy(alpha = 0f))))
            drawPath(p, TColors.orange, style = Stroke(2.5.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
            val last = downs.last()
            drawCircle(TColors.orangeText, 3.5.dp.toPx(), Offset(size.width, size.height - last / max * size.height))
        }
        if (showUp) drawPath(line(samples.map { it.up }), TColors.tan, style = Stroke(2.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
    }
}
