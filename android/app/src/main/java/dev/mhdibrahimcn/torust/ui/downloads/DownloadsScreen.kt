package dev.mhdibrahimcn.torust.ui.downloads

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.spring
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.mhdibrahimcn.torust.ui.Fmt
import dev.mhdibrahimcn.torust.ui.components.Banner
import dev.mhdibrahimcn.torust.ui.components.CircleIconButton
import dev.mhdibrahimcn.torust.ui.components.EmptyState
import dev.mhdibrahimcn.torust.ui.components.PageTitle
import dev.mhdibrahimcn.torust.ui.components.PillButton
import dev.mhdibrahimcn.torust.ui.components.SegItem
import dev.mhdibrahimcn.torust.ui.components.Segments
import dev.mhdibrahimcn.torust.ui.components.StatTile
import dev.mhdibrahimcn.torust.ui.components.TopRow
import dev.mhdibrahimcn.torust.ui.components.TorustPullToRefresh
import dev.mhdibrahimcn.torust.ui.icons.Lucide
import dev.mhdibrahimcn.torust.ui.theme.TColors
import dev.mhdibrahimcn.torust.ui.theme.TShapes
import dev.mhdibrahimcn.torust.ui.theme.TType
import kotlinx.coroutines.launch

@Composable
fun DownloadsScreen(
    vm: DownloadsViewModel,
    snackbar: SnackbarHostState,
    onSettings: () -> Unit,
    onAdd: (String?) -> Unit,
    onOpen: (String) -> Unit,
    onSearch: () -> Unit,
    isHeld: (String) -> Boolean = { false },
    modifier: Modifier = Modifier,
) {
    val s by vm.state.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    val haptics = LocalHapticFeedback.current
    val selecting = s.selected.isNotEmpty()
    val list = rememberLazyListState()
    BackHandler(enabled = selecting) { vm.clearSelection() }

    // FAB shrinks while scrolling down, expands on scroll up.
    var expanded by remember { mutableStateOf(true) }
    val fabScroll = remember {
        object : NestedScrollConnection {
            override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
                if (available.y < -1f) expanded = false else if (available.y > 1f) expanded = true
                return Offset.Zero
            }
        }
    }

    fun removeWithUndo(id: String) {
        val item = vm.remove(id) ?: return
        scope.launch {
            snackbar.currentSnackbarData?.dismiss()
            val r = snackbar.showSnackbar("Removed ${item.name}", actionLabel = "Undo", duration = SnackbarDuration.Short)
            if (r == SnackbarResult.ActionPerformed) vm.undoRemove(id) else vm.commitRemove(id)
        }
    }

    Box(modifier.fillMaxSize().nestedScroll(fabScroll)) {
        Column(Modifier.fillMaxSize()) {
            if (selecting) {
                Row(
                    Modifier.fillMaxWidth().height(64.dp).padding(horizontal = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    CircleIconButton(Lucide.X, "Clear selection", vm::clearSelection, bg = Color.Transparent)
                    Text("${s.selected.size} selected", style = TType.titleLarge, color = TColors.text1, modifier = Modifier.weight(1f))
                    CircleIconButton(Lucide.Pause, "Pause selected", vm::pauseSelected, bg = Color.Transparent)
                    CircleIconButton(Lucide.Play, "Resume selected", vm::resumeSelected, bg = Color.Transparent)
                    CircleIconButton(Lucide.Trash, "Remove selected", {
                        vm.removeSelected().forEach { item ->
                            scope.launch {
                                val r = snackbar.showSnackbar("Removed ${item.name}", "Undo", duration = SnackbarDuration.Short)
                                if (r == SnackbarResult.ActionPerformed) vm.undoRemove(item.id) else vm.commitRemove(item.id)
                            }
                        }
                    }, bg = Color.Transparent)
                }
            } else {
                TopRow(onSettings)
                PageTitle(
                    "Downloads",
                    buildAnnotatedString {
                        if (s.all.isEmpty()) append("Nothing in the queue") else {
                            append("${s.activeCount} downloading")
                            if (s.activeCount > 0) {
                                append(" at ")
                                withStyle(SpanStyle(color = TColors.orangeText, fontWeight = FontWeight.SemiBold)) { append(Fmt.rate(s.totalRate)) }
                            }
                            if (s.queuedCount > 0) append(" · ${s.queuedCount} queued")
                            if (s.pausedCount > 0) append(" · ${s.pausedCount} paused")
                            if (s.doneCount > 0) append(" · ${s.doneCount} done")
                        }
                    },
                    Modifier.padding(top = 0.dp),
                )
            }
            if (s.all.isEmpty()) {
                EmptyDownloads(onAdd, onSearch)
                return@Column
            }
            val segs = DownloadFilter.entries
                .filter { it.always || s.count(it) > 0 }
                .map { SegItem(it, it.label, s.count(it)) }
            Segments(segs, s.filter, vm::setFilter, Modifier.padding(horizontal = 16.dp))
            Spacer(Modifier.height(10.dp))
            s.reason?.let {
                Banner(it.banner, Lucide.Wifi, "Resume anyway", vm::resumeAnyway, modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp))
            }
            TorustPullToRefresh(s.refreshing, vm::refresh, Modifier.weight(1f)) {
                LazyColumn(
                    Modifier.fillMaxSize().testTag("downloads"),
                    state = list,
                    contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 6.dp, bottom = 104.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (s.items.isEmpty()) {
                        item {
                            Text(
                                "No ${s.filter.label.lowercase()} downloads",
                                style = TType.bodyMedium, color = TColors.text2,
                                modifier = Modifier.fillMaxWidth().padding(top = 40.dp),
                                textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                            )
                        }
                    }
                    items(s.items, key = { it.id }) { d ->
                        SwipeRow(
                            paused = d.status == dev.mhdibrahimcn.torust.DownloadStatus.PAUSED,
                            onToggle = { vm.togglePause(d.id) },
                            onRemove = { removeWithUndo(d.id) },
                            modifier = Modifier.animateItem(),
                            canToggle = d.status != dev.mhdibrahimcn.torust.DownloadStatus.COMPLETED,
                        ) {
                            DownloadCard(
                                d = d,
                                selected = d.id in s.selected,
                                heldByRule = isHeld(d.id),
                                onClick = { if (selecting) vm.toggleSelect(d.id) else onOpen(d.id) },
                                onLongClick = {
                                    haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                    vm.toggleSelect(d.id)
                                },
                                onRetry = { vm.retry(d.id) },
                                onRemove = { removeWithUndo(d.id) },
                            )
                        }
                    }
                }
            }
        }
        AnimatedVisibility(
            // Empty state already has the one orange primary ("Search torrents") and a paste field.
            visible = !selecting && s.all.isNotEmpty(),
            modifier = Modifier.align(Alignment.BottomEnd).padding(16.dp),
            enter = scaleIn(spring(0.8f, 380f)),
            exit = scaleOut(spring(0.8f, 380f)),
        ) {
            ExtendedFloatingActionButton(
                onClick = { onAdd(null) },
                expanded = expanded,
                icon = { Icon(Lucide.Plus, null, modifier = Modifier.size(22.dp)) },
                text = { Text("Add", style = TType.titleMedium.copy(fontWeight = FontWeight.Bold)) },
                shape = TShapes.fab,
                containerColor = TColors.orange,
                contentColor = Color.White,
                modifier = Modifier
                    .height(64.dp)
                    .shadow(18.dp, TShapes.fab, ambientColor = TColors.orange, spotColor = TColors.orange)
                    .testTag("fabAdd"),
            )
        }
    }
}

@Composable
private fun EmptyDownloads(onAdd: (String?) -> Unit, onSearch: () -> Unit) {
    val clipboard = LocalClipboardManager.current
    EmptyState(
        Lucide.Magnet,
        "Nothing downloading",
        "Paste a magnet, share a .torrent to torust, or find something in Search.",
        dashed = true,
        modifier = Modifier.padding(top = 32.dp),
    ) {
        Row(
            Modifier
                .fillMaxWidth()
                .height(56.dp)
                .clip(RoundedCornerShape(20.dp))
                .background(TColors.surface2)
                .clickable { onAdd(clipboard.getText()?.text) }
                .padding(horizontal = 18.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Lucide.Link, null, tint = TColors.text2, modifier = Modifier.size(20.dp))
            Spacer(Modifier.width(12.dp))
            Text("Paste a link or magnet", style = TType.bodyLarge, color = TColors.text2, modifier = Modifier.weight(1f))
            Icon(Lucide.Clipboard, null, tint = TColors.orangeText, modifier = Modifier.size(20.dp))
        }
        Spacer(Modifier.height(20.dp))
        PillButton("Search torrents", onSearch, icon = Lucide.Search)
    }
}

@Composable
fun SeedingScreen(
    vm: SeedingViewModel,
    snackbar: SnackbarHostState,
    onSettings: () -> Unit,
    onOpen: (String) -> Unit,
    isHeld: (String) -> Boolean = { false },
    modifier: Modifier = Modifier,
) {
    val s by vm.state.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()

    Column(modifier.fillMaxSize()) {
        TopRow(onSettings)
        PageTitle(
            "Seeding",
            buildAnnotatedString {
                append("${s.seedingCount} seeding · ")
                withStyle(SpanStyle(color = TColors.tan, fontWeight = FontWeight.SemiBold)) { append("${Fmt.rate(s.upRate)} up") }
                if (s.goal > 0) append(" · goal ratio ${"%.1f".format(s.goal)}")
            },
        )
        if (s.items.isEmpty()) {
            EmptyState(Lucide.UploadLine, "Nothing seeding yet", "Finished downloads land here.")
            return@Column
        }
        LazyColumn(
            Modifier.fillMaxSize().testTag("seeds"),
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            item(key = "tiles") {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(bottom = 4.dp)) {
                    StatTile("Uploaded in total", Fmt.bytes(s.uploadedTotal), Lucide.UploadLine, TColors.tan, Modifier.weight(1f))
                    StatTile("Overall ratio", Fmt.ratio(s.overallRatio), Lucide.TrendingUp, TColors.gold, Modifier.weight(1f))
                }
            }
            items(s.items, key = { it.id }) { item ->
                SwipeRow(
                    paused = item.status != dev.mhdibrahimcn.torust.SeedStatus.SEEDING,
                    onToggle = { vm.togglePause(item.id) },
                    onRemove = {
                        val removed = vm.remove(item.id) ?: return@SwipeRow
                        scope.launch {
                            snackbar.currentSnackbarData?.dismiss()
                            val r = snackbar.showSnackbar("Removed ${removed.name}", "Undo", duration = SnackbarDuration.Short)
                            if (r == SnackbarResult.ActionPerformed) vm.undoRemove(removed.id) else vm.commitRemove(removed.id)
                        }
                    },
                    modifier = Modifier.animateItem(),
                ) {
                    SeedCard(item, s.goal, isHeld(item.id), onClick = { onOpen(item.id) })
                }
            }
        }
    }
}
