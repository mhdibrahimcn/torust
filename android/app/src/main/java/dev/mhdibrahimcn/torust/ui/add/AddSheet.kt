package dev.mhdibrahimcn.torust.ui.add

import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.mhdibrahimcn.torust.data.InputKind
import dev.mhdibrahimcn.torust.data.InputParser
import dev.mhdibrahimcn.torust.ui.Fmt
import dev.mhdibrahimcn.torust.ui.components.ChipKind
import dev.mhdibrahimcn.torust.ui.components.CircleIconButton
import dev.mhdibrahimcn.torust.ui.components.PillButton
import dev.mhdibrahimcn.torust.ui.components.PillStyle
import dev.mhdibrahimcn.torust.ui.components.RowTile
import dev.mhdibrahimcn.torust.ui.components.StatusChip
import dev.mhdibrahimcn.torust.ui.components.WavyProgress
import dev.mhdibrahimcn.torust.ui.icons.Lucide
import dev.mhdibrahimcn.torust.ui.theme.TColors
import dev.mhdibrahimcn.torust.ui.theme.TType
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
fun AddSheetContent(vm: AddViewModel, modifier: Modifier = Modifier) {
    val s by vm.state.collectAsStateWithLifecycle()
    val clipboard = LocalClipboardManager.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    // Only peek at the clip description (no "pasted from your clipboard" toast); read the text on tap.
    var clipHasText by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { clipHasText = clipHasPlainText(context) }

    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        if (uri != null) scope.launch {
            val (name, bytes) = withContext(Dispatchers.IO) { readTorrent(context, uri) }
            if (bytes != null) vm.setTorrentFile(name, bytes)
        }
    }

    Column(
        modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .imePadding()
            .padding(horizontal = 20.dp)
            .padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("Add", style = TType.headlineMedium, color = TColors.text1)
        InputField(s, onChange = vm::setText, onClear = { vm.setText("") })
        Text(
            s.error ?: "Magnet links, .torrent files and http(s) links. Direct links download in parallel pieces.",
            style = TType.bodySmall,
            color = if (s.error != null) TColors.red else TColors.text2,
            modifier = Modifier.padding(horizontal = 4.dp).testTag("addHelper"),
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            PillButton("Paste", { vm.paste(clipboard.getText()?.text.orEmpty()) }, style = PillStyle.TONAL, icon = Lucide.Clipboard, height = 44.dp, highlighted = clipHasText && s.isEmpty, enabled = clipHasText)
            PillButton("Open .torrent", { picker.launch(arrayOf("application/x-bittorrent", "application/octet-stream")) }, style = PillStyle.TONAL, icon = Lucide.File, height = 44.dp)
        }
        if (s.isHttp) LinkCard(s) else MetaCard(s)
        s.duplicate?.let { d ->
            Row(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(TColors.tanContainer).padding(16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Lucide.Info, null, tint = TColors.tan, modifier = Modifier.size(20.dp))
                Spacer(Modifier.width(10.dp))
                Text("Already in Downloads (${Fmt.percent(d.progress)})", style = TType.bodyMedium, color = TColors.text1)
            }
        }
        SaveRow(s)
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp), modifier = Modifier.padding(top = 4.dp)) {
            PillButton(
                "Add paused", { vm.submit(paused = true) }, style = PillStyle.TONAL, height = 56.dp,
                enabled = s.canSubmit, modifier = Modifier.weight(1f).testTag("addPaused"),
            )
            if (s.duplicate != null) {
                PillButton("Open", vm::openDuplicate, height = 56.dp, modifier = Modifier.weight(1.4f))
            } else {
                val label = when {
                    s.notEnoughSpace -> "Not enough space"
                    s.parsed.kind == InputKind.MAGNET && !s.hasFile -> "Download all"
                    else -> "Download"
                }
                PillButton(
                    label, { vm.submit(paused = false) }, icon = Lucide.DownloadLine, height = 56.dp,
                    enabled = s.canSubmit, modifier = Modifier.weight(1.4f).testTag("addDownload"),
                )
            }
        }
    }
}

@Composable
private fun InputField(s: AddUiState, onChange: (String) -> Unit, onClear: () -> Unit) {
    var focused by remember { mutableStateOf(false) }
    val border by animateColorAsState(
        when {
            s.error != null -> TColors.red
            focused -> TColors.orange
            else -> TColors.outline
        },
        label = "border",
    )
    val shape = RoundedCornerShape(20.dp)
    val kind = if (s.hasFile) InputKind.TORRENT_URL else s.parsed.kind
    Row(
        Modifier
            .fillMaxWidth()
            .clip(shape)
            .background(TColors.surface2)
            .border(if (focused || s.error != null) 2.dp else 1.dp, border, shape)
            .padding(start = 16.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            when {
                s.hasFile -> Lucide.File
                kind == InputKind.HTTP_URL || kind == InputKind.TORRENT_URL -> Lucide.Link
                else -> Lucide.Magnet
            },
            null,
            tint = if (focused) TColors.orangeText else TColors.text2,
            modifier = Modifier.size(20.dp),
        )
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(
                "Paste a link or magnet",
                style = TType.labelSmall.copy(fontWeight = FontWeight.SemiBold),
                color = if (s.error != null) TColors.red else if (focused) TColors.orangeText else TColors.text2,
            )
            if (s.hasFile) {
                Text(s.torrentName ?: "file.torrent", style = TType.mono, color = TColors.text1, maxLines = 1, overflow = TextOverflow.Ellipsis)
            } else {
                BasicTextField(
                    value = s.text,
                    onValueChange = onChange,
                    singleLine = true,
                    textStyle = TType.mono.copy(color = TColors.text1),
                    cursorBrush = SolidColor(TColors.orange),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Done),
                    modifier = Modifier.fillMaxWidth().onFocusChanged { focused = it.isFocused }.testTag("addInput"),
                )
            }
        }
        if (!s.isEmpty) CircleIconButton(Lucide.X, "Clear", onClear, bg = Color.Transparent, tint = TColors.text2)
        else Spacer(Modifier.height(48.dp))
    }
}

/** Direct http(s) link: file name from the link, host, and how it will download. */
@Composable
private fun LinkCard(s: AddUiState) {
    val p = s.parsed
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp)).background(TColors.surface2).testTag("linkCard"),
    ) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            RowTile(Lucide.Link, TColors.surface3, TColors.tan, size = 40.dp)
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text(
                    s.linkTitle,
                    style = TType.bodyLarge.copy(fontWeight = FontWeight.Bold),
                    color = TColors.text1, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
                Text(
                    p.host.orEmpty(),
                    style = TType.bodySmall, color = TColors.text2, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
            if (s.origin == dev.mhdibrahimcn.torust.LinkOrigin.SHARED) {
                Spacer(Modifier.width(8.dp))
                dev.mhdibrahimcn.torust.ui.components.SourceBadge("Shared")
            }
        }
        HorizontalDivider(color = TColors.divider)
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Lucide.Zap, null, tint = TColors.tan, modifier = Modifier.size(18.dp))
            Spacer(Modifier.width(10.dp))
            Text(
                "Direct download · ${s.connections} connection${if (s.connections == 1) "" else "s"}",
                style = TType.bodyMedium.copy(fontWeight = FontWeight.SemiBold), color = TColors.text1,
                maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.testTag("linkPreview"),
            )
        }
        // What the server said (spec 3.4 state 7): size, resumable, room on the phone.
        val probe = s.linkProbe
        Row(
            Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 14.dp).testTag("linkProbe"),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            when {
                probe == null -> {
                    WavyProgress(Modifier.width(48.dp))
                    Spacer(Modifier.width(10.dp))
                    Text("Checking the size…", style = TType.bodySmall, color = TColors.text2, maxLines = 1)
                }
                probe.error != null -> Text(
                    "Size unknown: the server will tell when it starts",
                    style = TType.bodySmall, color = TColors.text2, maxLines = 2, overflow = TextOverflow.Ellipsis,
                )
                else -> {
                    Text(
                        probe.size?.let { Fmt.bytes(it) } ?: "Size unknown",
                        style = TType.bodyMedium.merge(TType.num).copy(fontWeight = FontWeight.SemiBold),
                        color = if (s.notEnoughSpace) TColors.red else if (probe.size != null) TColors.text1 else TColors.text2,
                        maxLines = 1, softWrap = false,
                    )
                    Text(" · ", style = TType.bodySmall, color = TColors.text2)
                    Text(
                        if (probe.resumable) "Resumable" else "Not resumable: pausing starts over",
                        style = TType.bodySmall.copy(fontWeight = FontWeight.SemiBold),
                        color = if (probe.resumable) TColors.tan else TColors.text2,
                        maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                    )
                }
            }
        }
    }
}

@Composable
private fun MetaCard(s: AddUiState) {
    val info = s.torrentInfo
    val name = s.displayName
    val showMagnet = !s.hasFile && (s.parsed.kind == InputKind.MAGNET || s.parsed.kind == InputKind.INFO_HASH || s.parsed.kind == InputKind.TORRENT_URL)
    if (info == null && !showMagnet) return
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp)).background(TColors.surface2)) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    name ?: "Unnamed torrent",
                    style = TType.bodyLarge.copy(fontWeight = FontWeight.Bold),
                    color = TColors.text1, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                if (info != null) Text(" · ${info.files.size} file${if (info.files.size == 1) "" else "s"}", style = TType.bodyMedium, color = TColors.text2, maxLines = 1, softWrap = false)
            }
            if (info != null) {
                Spacer(Modifier.width(8.dp))
                StatusChip("Metadata ready", ChipKind.GOLD, Lucide.Check)
            }
        }
        if (info != null) {
            info.files.take(8).forEach { f ->
                Row(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Icon(fileIcon(f.path), null, tint = TColors.text2, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(10.dp))
                    Text(f.path.substringAfterLast('/'), style = TType.bodyMedium, color = TColors.text1, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                    Text(Fmt.bytes(f.size), style = TType.bodySmall.merge(TType.num), color = TColors.text2)
                }
            }
            if (info.files.size > 8) Text("+${info.files.size - 8} more", style = TType.bodySmall, color = TColors.text2, modifier = Modifier.padding(horizontal = 16.dp))
            HorizontalDivider(color = TColors.divider, modifier = Modifier.padding(top = 6.dp))
            Row(Modifier.padding(horizontal = 16.dp, vertical = 12.dp)) {
                Text("${info.files.size} file${if (info.files.size == 1) "" else "s"}", style = TType.bodySmall, color = TColors.text2, modifier = Modifier.weight(1f))
                Text(Fmt.bytes(info.totalBytes), style = TType.bodySmall.merge(TType.num).copy(fontWeight = FontWeight.Bold), color = TColors.text1)
            }
        } else {
            Column(Modifier.padding(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
                s.parsed.infoHash?.let {
                    Text("btih ${it.take(12)}…" + if (s.parsed.trackers > 0) " · ${s.parsed.trackers} tracker${if (s.parsed.trackers > 1) "s" else ""}" else "",
                        style = TType.mono.copy(fontSize = TType.labelSmall.fontSize), color = TColors.text2)
                    Spacer(Modifier.height(10.dp))
                }
                WavyProgress()
                Spacer(Modifier.height(8.dp))
                Text("The file list arrives from peers after you start. Everything downloads by default.", style = TType.bodySmall, color = TColors.text2)
            }
        }
    }
}

private fun fileIcon(path: String) = when (path.substringAfterLast('.').lowercase()) {
    "mkv", "mp4", "avi", "webm", "mov" -> Lucide.Film
    "jpg", "jpeg", "png", "webp" -> Lucide.Image
    "iso", "img" -> Lucide.Disc
    else -> Lucide.File
}

@Composable
private fun SaveRow(s: AddUiState) {
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp)).background(TColors.surface2).padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RowTile(Lucide.Folder, TColors.surface3, TColors.tan, size = 40.dp)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(
                s.dir.substringAfter("/files/").ifBlank { "Download/torust" },
                style = TType.bodyLarge.copy(fontWeight = FontWeight.SemiBold), color = TColors.text1, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
            Text(
                if (s.freeBytes == Long.MAX_VALUE) "On this phone" else "${Fmt.bytes(s.freeBytes)} free on this phone",
                style = TType.bodySmall, color = if (s.notEnoughSpace) TColors.red else TColors.text2,
            )
        }
        Icon(Lucide.ChevronRight, null, tint = TColors.text2, modifier = Modifier.size(20.dp))
    }
}

private fun readTorrent(context: android.content.Context, uri: Uri): Pair<String?, ByteArray?> {
    val name = runCatching {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }
    }.getOrNull()
    val bytes = runCatching {
        context.contentResolver.openInputStream(uri)?.use { input ->
            val out = java.io.ByteArrayOutputStream()
            val buf = ByteArray(16 * 1024)
            var total = 0
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                total += n
                require(total <= MAX_TORRENT_BYTES) { "too big" }
                out.write(buf, 0, n)
            }
            out.toByteArray()
        }
    }.getOrNull()
    return name to bytes
}

const val MAX_TORRENT_BYTES = 10 * 1024 * 1024

/** Shared with MainActivity for VIEW intents on content:// .torrent files. */
fun readTorrentUri(context: android.content.Context, uri: Uri) = readTorrent(context, uri)

@Suppress("unused")
private val keepBox: @Composable () -> Unit = { Box(Modifier) }

/** True when the clipboard holds text. Reads only the description, which does not trigger the Android 12+ paste toast. */
internal fun clipHasPlainText(context: android.content.Context): Boolean = runCatching {
    val cm = context.getSystemService(android.content.ClipboardManager::class.java) ?: return false
    cm.hasPrimaryClip() && cm.primaryClipDescription?.let {
        it.hasMimeType(android.content.ClipDescription.MIMETYPE_TEXT_PLAIN) || it.hasMimeType(android.content.ClipDescription.MIMETYPE_TEXT_HTML)
    } == true
}.getOrDefault(false)
