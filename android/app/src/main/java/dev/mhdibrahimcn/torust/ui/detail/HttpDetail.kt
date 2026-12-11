package dev.mhdibrahimcn.torust.ui.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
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
import dev.mhdibrahimcn.torust.data.RateSampler
import dev.mhdibrahimcn.torust.ui.Fmt
import dev.mhdibrahimcn.torust.ui.components.CircleIconButton
import dev.mhdibrahimcn.torust.ui.components.PillButton
import dev.mhdibrahimcn.torust.ui.components.PillStyle
import dev.mhdibrahimcn.torust.ui.components.SourceBadge
import dev.mhdibrahimcn.torust.ui.components.StatTile
import dev.mhdibrahimcn.torust.ui.components.TorustProgress
import dev.mhdibrahimcn.torust.ui.components.WavyProgress
import dev.mhdibrahimcn.torust.ui.downloads.barKind
import dev.mhdibrahimcn.torust.ui.downloads.originTag
import dev.mhdibrahimcn.torust.ui.downloads.sizeUnknown
import dev.mhdibrahimcn.torust.ui.icons.Lucide
import dev.mhdibrahimcn.torust.ui.theme.TColors
import dev.mhdibrahimcn.torust.ui.theme.TType

/**
 * Detail sheet of a direct HTTP download: progress, speed graph, live connections, host,
 * resumability, where it is saved, and Copy link / Open / Export.
 */
@Composable
fun HttpDetailContent(
    d: DownloadItem,
    samples: List<RateSampler.Sample>,
    actions: DetailActions,
    modifier: Modifier = Modifier,
) {
    val http = d.http ?: return
    var menu by remember { mutableStateOf(false) }
    var confirmDelete by remember { mutableStateOf(false) }
    val done = d.status == DownloadStatus.COMPLETED
    val running = d.status == DownloadStatus.DOWNLOADING

    Column(
        modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 24.dp).testTag("httpDetail"),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            StatusFor(DetailItem.Download(d))
            d.originTag?.let {
                Spacer(Modifier.width(8.dp))
                SourceBadge(it)
            }
            Spacer(Modifier.weight(1f))
            CircleIconButton(Lucide.Copy, "Copy link", actions.copyLink, iconSize = 18.dp)
            Box {
                CircleIconButton(Lucide.MoreVertical, "More", { menu = true }, iconSize = 18.dp)
                DropdownMenu(menu, { menu = false }, containerColor = TColors.surface2) {
                    if (done) {
                        DropdownMenuItem(text = { Text("Open") }, leadingIcon = { Icon(Lucide.File, null) }, onClick = { menu = false; actions.open() })
                        DropdownMenuItem(text = { Text("Export to Downloads") }, leadingIcon = { Icon(Lucide.Export, null) }, onClick = { menu = false; actions.export() })
                    }
                    DropdownMenuItem(text = { Text("Copy link") }, leadingIcon = { Icon(Lucide.Link, null) }, onClick = { menu = false; actions.copyLink() })
                    // Unfinished: plain Remove already drops the partial data (DownloadItem.removeDeletes).
                    if (done) {
                        DropdownMenuItem(
                            text = { Text("Remove and delete file", color = TColors.red) },
                            leadingIcon = { Icon(Lucide.Trash, null, tint = TColors.red) },
                            onClick = { menu = false; confirmDelete = true },
                        )
                    }
                }
            }
        }
        Text(d.name, style = TType.titleLarge, color = TColors.text1, maxLines = 2, overflow = TextOverflow.Ellipsis)

        // Big number: percent when the size is known, bytes so far otherwise.
        if (d.sizeUnknown && !done) {
            // Bytes so far can be wide ("123.4 MB" at display size): the caption goes underneath.
            Column {
                Text(Fmt.bytes(d.downloadedBytes), style = TType.display.merge(TType.num), color = TColors.text1, maxLines = 1, softWrap = false)
                Text(
                    "so far · size not known yet" + (d.etaSeconds?.takeIf { running }?.let { " · ${Fmt.eta(it)} left" } ?: ""),
                    style = TType.bodyMedium, color = TColors.text2, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.testTag("httpSoFar"),
                )
            }
        } else Row(verticalAlignment = Alignment.Bottom) {
            Text(
                buildAnnotatedString {
                    append("${(if (done) 100 else (d.progress * 100).toInt())}")
                    withStyle(SpanStyle(fontSize = 28.sp, fontWeight = FontWeight.SemiBold)) { append("%") }
                },
                style = TType.display, color = TColors.text1,
            )
            Spacer(Modifier.width(10.dp))
            Text(
                (if (done) Fmt.bytes(d.downloadedBytes) else Fmt.bytesOf(d.downloadedBytes, d.totalBytes)) +
                    (d.etaSeconds?.takeIf { running }?.let { " · ${Fmt.eta(it)} left" } ?: ""),
                style = TType.bodyMedium.merge(TType.num), color = TColors.text2, maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(bottom = 10.dp),
            )
        }
        if (d.sizeUnknown && running) WavyProgress(Modifier.height(12.dp))
        else TorustProgress(if (done) 1f else d.progress.toFloat(), d.barKind(), height = 12.dp)

        if (d.status == DownloadStatus.FAILED) {
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(TColors.redContainer).padding(16.dp)) {
                Text(d.error ?: "Failed", style = TType.bodyMedium.copy(fontWeight = FontWeight.SemiBold), color = TColors.red, maxLines = 4, overflow = TextOverflow.Ellipsis)
                Spacer(Modifier.height(10.dp))
                PillButton("Retry", actions.retry, icon = Lucide.RotateCcw, height = 44.dp)
            }
        }

        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            when {
                done -> {
                    PillButton("Open", actions.open, icon = Lucide.File, height = 44.dp, modifier = Modifier.weight(1f).testTag("httpOpen"))
                    PillButton("Export", actions.export, style = PillStyle.TONAL, icon = Lucide.Export, height = 44.dp, modifier = Modifier.weight(1f).testTag("httpExport"))
                }
                d.status != DownloadStatus.FAILED -> {
                    val paused = d.status == DownloadStatus.PAUSED
                    PillButton(
                        if (paused) "Resume" else "Pause", actions.togglePause, style = PillStyle.TONAL,
                        icon = if (paused) Lucide.Play else Lucide.Pause, height = 44.dp, modifier = Modifier.weight(1f).testTag("httpToggle"),
                    )
                }
            }
            PillButton("Remove", { actions.remove(false) }, style = PillStyle.DESTRUCTIVE, icon = Lucide.Trash, height = 44.dp, modifier = Modifier.weight(1f))
        }

        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            // Orange only while bytes move (spec 1.1); a finished file shows its average instead.
            val avg = if (done) averageRate(samples) else null
            when {
                running -> StatTile("Download", Fmt.rate(d.speedBps), Lucide.ArrowDown, TColors.orangeText, Modifier.weight(1f))
                done -> StatTile("Average", avg?.let { Fmt.rate(it) } ?: "–", Lucide.ArrowDown, if (avg != null) TColors.text1 else TColors.text3, Modifier.weight(1f))
                else -> StatTile("Download", "–", Lucide.ArrowDown, TColors.text3, Modifier.weight(1f))
            }
            StatTile(
                "Connections",
                when (d.status) {
                    DownloadStatus.DOWNLOADING -> "${http.connections}"
                    DownloadStatus.PAUSED -> "paused"
                    DownloadStatus.COMPLETED -> "done"
                    DownloadStatus.QUEUED -> "waiting"
                    DownloadStatus.FAILED -> "none"
                },
                Lucide.Link, if (running) TColors.text1 else TColors.text2, Modifier.weight(1f),
                suffix = if (running) "open" else null,
            )
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            StatTile("Size", if (http.sizeKnown || done) Fmt.bytes(if (done) d.downloadedBytes else d.totalBytes) else "unknown", null, TColors.text1, Modifier.weight(1f))
            StatTile(
                "Resumable",
                when {
                    http.resumable -> "Yes"
                    d.downloadedBytes == 0L && !done -> "checking"
                    else -> "No"
                },
                null, TColors.text1, Modifier.weight(1f),
            )
        }

        SpeedCard(samples, showDown = true, showUp = false)

        LinkFacts(
            listOf(
                "Host" to http.host.ifBlank { "unknown" },
                "Saved to" to (http.savedPath ?: d.dir?.let { "$it/" } ?: "Download folder").let(::shortPath),
                "Link" to http.url,
            ),
        )
        if (!http.resumable && !done && d.downloadedBytes > 0) {
            Text(
                "This server doesn't take ranges: pausing starts the file over.",
                style = TType.bodySmall, color = TColors.text3, modifier = Modifier.padding(horizontal = 4.dp),
            )
        }
    }

    if (confirmDelete) {
        AlertDialog(
            onDismissRequest = { confirmDelete = false },
            containerColor = TColors.surface1,
            title = { Text("Remove and delete the file?") },
            text = { Text("${d.name} will be gone from this phone.", color = TColors.text2, maxLines = 3, overflow = TextOverflow.Ellipsis) },
            confirmButton = { TextButton({ confirmDelete = false; actions.remove(true) }) { Text("Delete", color = TColors.red) } },
            dismissButton = { TextButton({ confirmDelete = false }) { Text("Cancel", color = TColors.text2) } },
        )
    }
}

/** Mean of the non-zero download samples (the time bytes moved), or null when none were kept. */
internal fun averageRate(samples: List<RateSampler.Sample>): Long? =
    samples.map { it.down }.filter { it > 0 }.takeIf { it.isNotEmpty() }?.average()?.toLong()

/** App-storage paths without the long Android prefix: "Download/torust/file.bin". */
internal fun shortPath(p: String): String = p.substringAfter("/files/", p)

/** Label above, value below (long links and paths ellipsize instead of squeezing the label). */
@Composable
private fun LinkFacts(rows: List<Pair<String, String>>) {
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp)).background(TColors.surface2)) {
        rows.forEachIndexed { i, (k, v) ->
            if (i > 0) HorizontalDivider(color = TColors.divider)
            Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp)) {
                Text(k, style = TType.labelSmall, color = TColors.text2)
                Spacer(Modifier.height(2.dp))
                Text(
                    v, style = TType.bodySmall.merge(TType.num).copy(fontWeight = FontWeight.SemiBold), color = TColors.text1,
                    maxLines = 2, overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}
