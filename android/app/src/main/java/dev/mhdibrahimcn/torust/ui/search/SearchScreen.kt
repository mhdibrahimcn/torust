package dev.mhdibrahimcn.torust.ui.search

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.spring
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.FlowRow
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.mhdibrahimcn.torust.data.InputKind
import dev.mhdibrahimcn.torust.ui.Fmt
import dev.mhdibrahimcn.torust.ui.components.CircleIconButton
import dev.mhdibrahimcn.torust.ui.components.EmptyState
import dev.mhdibrahimcn.torust.ui.components.PillButton
import dev.mhdibrahimcn.torust.ui.components.PillStyle
import dev.mhdibrahimcn.torust.ui.components.SegItem
import dev.mhdibrahimcn.torust.ui.components.Segments
import dev.mhdibrahimcn.torust.ui.components.SourceBadge
import dev.mhdibrahimcn.torust.ui.components.StatusChip
import dev.mhdibrahimcn.torust.ui.components.ChipKind
import dev.mhdibrahimcn.torust.ui.components.TopRow
import dev.mhdibrahimcn.torust.ui.components.TorustCheckbox
import dev.mhdibrahimcn.torust.ui.components.TorustPullToRefresh
import dev.mhdibrahimcn.torust.ui.components.Wordmark
import dev.mhdibrahimcn.torust.ui.components.seederColor
import dev.mhdibrahimcn.torust.ui.icons.Lucide
import dev.mhdibrahimcn.torust.ui.theme.TColors
import dev.mhdibrahimcn.torust.ui.theme.TShapes
import dev.mhdibrahimcn.torust.ui.theme.TType
import androidx.lifecycle.compose.collectAsStateWithLifecycle

@Composable
fun SearchScreen(
    vm: SearchViewModel,
    onSettings: () -> Unit,
    onOpenAdd: (String) -> Unit,
    modifier: Modifier = Modifier,
    nowSeconds: Long = System.currentTimeMillis() / 1000,
) {
    val s by vm.state.collectAsStateWithLifecycle()
    val selecting = s.selected.isNotEmpty()
    val focus = LocalFocusManager.current
    val haptics = LocalHapticFeedback.current
    BackHandler(enabled = selecting) { vm.clearSelection() }

    Box(modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            // Short windows (landscape phones): no wordmark row, and the filters scroll away with the results.
            val compact = LocalConfiguration.current.screenHeightDp < 480
            val inResults = !s.isLink && s.submitted.isNotEmpty() && !(s.finished && s.results.isEmpty())
            val filtersInList = compact && inResults
            if (compact) Spacer(Modifier.height(8.dp)) else TopRow(onSettings, height = 64) { Wordmark() }
            SearchField(
                value = s.query,
                onChange = vm::onQueryChange,
                onSearch = { focus.clearFocus(); vm.submit() },
                onClear = vm::clearQuery,
                onSettings = if (compact) onSettings else null,
            )
            val filters: @Composable () -> Unit = {
                Column {
                    Spacer(Modifier.height(if (compact) 8.dp else 14.dp))
                    val cats = listOf(SegItem<Any?>(null, "All", if (s.submitted.isEmpty()) null else s.allCount)) +
                        s.categories.map { SegItem<Any?>(it, it.label, s.countFor(it)) }
                    Segments(cats, s.category, { vm.setCategory(it as dev.mhdibrahimcn.torust.Category?) }, Modifier.padding(horizontal = 16.dp))
                    // The chips' 48dp hit boxes add 8dp above; keep the visual gap at 12dp.
                    Spacer(Modifier.height(4.dp))
                    SourceChips(s, vm)
                }
            }
            if (!filtersInList) filters()

            when {
                s.isLink -> LinkRow(s.detected) { onOpenAdd(s.query.trim()) }
                s.noSources -> NoSources()
                s.submitted.isEmpty() -> RecentSearches(s, onPick = { vm.onQueryChange(it); vm.submit(it) }, onClear = vm::clearRecent)
                s.finished && s.results.isEmpty() -> NoResults(s, onRetry = { vm.refresh() }, onPick = { vm.onQueryChange(it); vm.submit(it) }, onClear = vm::clearRecent)
                else -> TorustPullToRefresh(s.refreshing, vm::refresh, Modifier.weight(1f)) {
                    LazyColumn(
                        Modifier.fillMaxSize().testTag("results"),
                        contentPadding = PaddingValues(start = 6.dp, end = 6.dp, bottom = if (selecting) 96.dp else 16.dp),
                    ) {
                        if (filtersInList) item(key = "filters") { filters() }
                        item(key = "header") { ResultsHeader(s, vm::setSort) }
                        if (s.results.isEmpty() && s.loading) {
                            items(5) { SkeletonRow() }
                        }
                        items(s.results, key = { it.key }) { r ->
                            ResultRow(
                                r = r,
                                terms = s.submitted,
                                selecting = selecting,
                                selected = r.key in s.selected,
                                nowSeconds = nowSeconds,
                                onClick = {
                                    if (selecting) {
                                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                        vm.toggleSelect(r.key)
                                    } else onOpenAdd(r.primary.magnet)
                                },
                                onLongClick = {
                                    haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                    vm.toggleSelect(r.key)
                                },
                                onDownload = { haptics.performHapticFeedback(HapticFeedbackType.Confirm); vm.download(r) },
                                modifier = Modifier.animateItem(),
                            )
                        }
                    }
                }
            }
        }
        AnimatedVisibility(
            visible = selecting,
            modifier = Modifier.align(Alignment.BottomCenter),
            enter = slideInVertically(spring(0.8f, 380f)) { it } + fadeIn(),
            exit = slideOutVertically(spring(0.8f, 380f)) { it } + fadeOut(),
        ) {
            BatchBar(s, onClose = vm::clearSelection, onDownload = vm::downloadSelected)
        }
    }
}

@Composable
private fun SearchField(value: String, onChange: (String) -> Unit, onSearch: () -> Unit, onClear: () -> Unit, onSettings: (() -> Unit)? = null) {
    Row(Modifier.padding(end = if (onSettings != null) 8.dp else 0.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.weight(1f)) { SearchPill(value, onChange, onSearch, onClear) }
        if (onSettings != null) CircleIconButton(Lucide.Settings, "Settings", onSettings, bg = Color.Transparent, tint = TColors.text2)
    }
}

@Composable
private fun SearchPill(value: String, onChange: (String) -> Unit, onSearch: () -> Unit, onClear: () -> Unit) {
    Row(
        Modifier
            .padding(horizontal = 16.dp)
            .fillMaxWidth()
            .height(56.dp)
            .clip(TShapes.pill)
            .background(TColors.surface2)
            .padding(start = 18.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Lucide.Search, null, tint = TColors.text2, modifier = Modifier.size(22.dp))
        Spacer(Modifier.width(12.dp))
        Box(Modifier.weight(1f)) {
            if (value.isEmpty()) Text("Search torrents", style = TType.titleMedium, color = TColors.text3)
            BasicTextField(
                value = value,
                onValueChange = onChange,
                singleLine = true,
                textStyle = TType.titleMedium.copy(color = TColors.text1),
                cursorBrush = SolidColor(TColors.orange),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { onSearch() }),
                modifier = Modifier.fillMaxWidth().testTag("searchField"),
            )
        }
        if (value.isNotEmpty()) {
            CircleIconButton(Lucide.X, "Clear search", onClear, bg = Color.Transparent, tint = TColors.text2)
        }
    }
}

@Composable
private fun SourceChips(s: SearchUiState, vm: SearchViewModel) {
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        s.sources.forEach { c -> SourceChipView(c, showCount = s.submitted.isNotEmpty()) {
            if (c.status == SourceStatus.FAILED) vm.retrySource(c.id) else vm.toggleSourceFilter(c.id)
        } }
    }
}

@Composable
private fun SourceChipView(c: SourceChip, showCount: Boolean, onClick: () -> Unit) {
    val failed = c.status == SourceStatus.FAILED
    val shape = TShapes.pill
    // Spec: label plus "offline" or "timeout"; the raw engine error stays in the semantics.
    val reason = if (c.error?.contains("timeout", ignoreCase = true) == true || c.error?.contains("timed out", ignoreCase = true) == true) "timeout" else "offline"
    // 48dp touch target around the 32dp visual chip.
    Box(
        Modifier.heightIn(min = 48.dp).clip(TShapes.pill).clickable(role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) { contentDescription = "${c.label} ${if (failed) c.error ?: reason else "${c.count} results"}" },
        contentAlignment = Alignment.Center,
    ) {
    Row(
        Modifier
            .height(32.dp)
            .clip(shape)
            .background(
                when {
                    failed -> TColors.redContainer
                    c.hidden -> Color.Transparent
                    else -> TColors.surface1
                },
            )
            .border(1.dp, if (failed) TColors.red.copy(alpha = 0.55f) else TColors.outline, shape)
            .padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        when {
            failed -> Icon(Lucide.Refresh, null, tint = TColors.red, modifier = Modifier.size(13.dp))
            c.status == SourceStatus.LOADING -> CircularProgressIndicator(Modifier.size(12.dp), color = TColors.orange, strokeWidth = 2.dp, trackColor = Color.Transparent)
            else -> Box(Modifier.size(6.dp).clip(CircleShape).background(if (c.hidden) TColors.text3 else TColors.tan))
        }
        Spacer(Modifier.width(7.dp))
        Text(
            if (failed) "${c.label} $reason" else c.label,
            style = TType.bodySmall.copy(fontWeight = FontWeight.SemiBold),
            color = when {
                failed -> TColors.red
                c.hidden -> TColors.text2
                else -> TColors.text1
            },
        )
        if (!failed && showCount && c.status == SourceStatus.DONE) {
            Spacer(Modifier.width(6.dp))
            Text("${c.count}", style = TType.bodySmall.merge(TType.num), color = if (c.count == 0) TColors.text3 else TColors.text2)
        }
    }
    }
}

@Composable
private fun ResultsHeader(s: SearchUiState, onSort: (SortBy) -> Unit) {
    var menu by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().padding(start = 10.dp, end = 4.dp, top = 8.dp, bottom = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            buildAnnotatedString {
                withStyle(SpanStyle(fontWeight = FontWeight.SemiBold, color = TColors.text1)) {
                    append(if (s.loading && s.results.isEmpty()) "Searching" else "${s.results.size} results")
                }
                if (s.results.isNotEmpty()) append(" · duplicates merged")
            },
            style = TType.bodySmall.merge(TType.num),
            color = TColors.text2,
            modifier = Modifier.weight(1f),
        )
        Box {
            Row(
                Modifier.clip(TShapes.pill).clickable { menu = true }.padding(horizontal = 8.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Lucide.Sort, null, tint = TColors.text2, modifier = Modifier.size(15.dp))
                Spacer(Modifier.width(6.dp))
                Text(s.sort.label, style = TType.bodySmall, color = TColors.text2)
            }
            DropdownMenu(menu, { menu = false }, containerColor = TColors.surface2) {
                SortBy.entries.forEach {
                    DropdownMenuItem(text = { Text(it.label) }, onClick = { onSort(it); menu = false })
                }
            }
        }
    }
}

fun highlight(name: String, query: String): AnnotatedString {
    val terms = query.lowercase().split(Regex("\\s+")).filter { it.length > 1 }
    val lower = name.lowercase()
    val marks = BooleanArray(name.length)
    terms.forEach { t ->
        var i = lower.indexOf(t)
        while (i >= 0) {
            for (k in i until (i + t.length).coerceAtMost(name.length)) marks[k] = true
            i = lower.indexOf(t, i + t.length)
        }
    }
    return buildAnnotatedString {
        name.forEachIndexed { i, ch ->
            if (marks[i]) withStyle(SpanStyle(color = TColors.gold)) { append(ch) } else append(ch)
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ResultRow(
    r: MergedResult,
    terms: String,
    selecting: Boolean,
    selected: Boolean,
    nowSeconds: Long,
    onClick: () -> Unit,
    onLongClick: () -> Unit,
    onDownload: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val p = r.primary
    Row(
        modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(20.dp))
            .background(if (selected) TColors.orangeContainer else Color.Transparent)
            .combinedClickable(onClick = onClick, onLongClick = onLongClick)
            .padding(horizontal = 10.dp, vertical = 9.dp)
            .semantics { this.selected = selected }
            .testTag("result:${p.name}"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (selecting) {
            TorustCheckbox(selected)
            Spacer(Modifier.width(14.dp))
        }
        Column(Modifier.weight(1f)) {
            Text(highlight(p.name, terms), style = TType.bodyLarge, color = TColors.text1, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Spacer(Modifier.height(3.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                SourceBadge(p.source)
                if (r.sources.size > 1) {
                    Spacer(Modifier.width(5.dp))
                    Text("+${r.sources.size - 1}", style = TType.labelSmall.copy(fontWeight = FontWeight.SemiBold), color = TColors.orangeText)
                }
                Spacer(Modifier.width(6.dp))
                // FitGirl and SubsPlease publish no peer counts (same rule as desktop):
                // their 0 / 0 means "unknown", not "dead", and a 0 size means unknown too.
                val reports = p.source.lowercase() !in NO_PEER_COUNTS
                val sizeText = if (p.sizeBytes > 0) Fmt.bytes(p.sizeBytes) else "—"
                Text("$sizeText · ", style = TType.bodySmall.merge(TType.num), color = TColors.text2, maxLines = 1)
                if (reports) {
                    val sc = seederColor(p.seeders)
                    Box(Modifier.size(6.dp).clip(CircleShape).background(sc))
                    Spacer(Modifier.width(4.dp))
                    Text(Fmt.count(p.seeders), style = TType.bodySmall.merge(TType.num).copy(fontWeight = FontWeight.SemiBold), color = sc)
                    Text(" · ${Fmt.count(p.leechers)} · ", style = TType.bodySmall.merge(TType.num), color = TColors.text2, maxLines = 1)
                }
                Text(Fmt.age(p.added, nowSeconds), style = TType.bodySmall.merge(TType.num), color = TColors.text2, maxLines = 1)
                if (reports && p.seeders == 0) {
                    Spacer(Modifier.width(6.dp))
                    StatusChip("No seeders", ChipKind.RED)
                }
            }
        }
        Spacer(Modifier.width(10.dp))
        CircleIconButton(Lucide.DownloadLine, "Download ${p.name}", onDownload, iconSize = 18.dp)
    }
}

@Composable
private fun SkeletonRow() {
    Column(Modifier.padding(horizontal = 10.dp, vertical = 12.dp)) {
        Box(Modifier.fillMaxWidth(0.7f).height(14.dp).clip(TShapes.pill).background(TColors.surface1))
        Spacer(Modifier.height(8.dp))
        Box(Modifier.fillMaxWidth(0.45f).height(10.dp).clip(TShapes.pill).background(TColors.surface1))
    }
}

@Composable
private fun BatchBar(s: SearchUiState, onClose: () -> Unit, onDownload: () -> Unit) {
    Row(
        Modifier
            .padding(horizontal = 12.dp, vertical = 12.dp)
            .fillMaxWidth()
            .height(68.dp)
            .shadow(16.dp, RoundedCornerShape(28.dp))
            .clip(RoundedCornerShape(28.dp))
            .background(TColors.surface3)
            .padding(start = 4.dp, end = 8.dp)
            .testTag("batchBar"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        CircleIconButton(Lucide.X, "Clear selection", onClose, bg = Color.Transparent)
        Column(Modifier.weight(1f)) {
            Text("${s.selected.size} selected", style = TType.bodyLarge.copy(fontWeight = FontWeight.Bold), color = TColors.text1)
            if (s.notEnoughSpace) {
                Text("Needs ${Fmt.bytes(s.selectedBytes - s.freeBytes)} more", style = TType.bodySmall, color = TColors.red)
            } else {
                Text(
                    Fmt.bytes(s.selectedBytes) + if (s.freeBytes != Long.MAX_VALUE) " · ${Fmt.bytes(s.freeBytes)} free" else "",
                    style = TType.bodySmall.merge(TType.num), color = TColors.text2,
                )
            }
        }
        PillButton(
            "Download ${s.selected.size}", onDownload, icon = Lucide.DownloadLine, enabled = !s.notEnoughSpace,
            modifier = Modifier.testTag("batchDownload"),
        )
    }
}

@Composable
private fun LinkRow(kind: InputKind, onClick: () -> Unit) {
    Row(
        Modifier.padding(16.dp).fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(TColors.surface1)
            .clickable(onClick = onClick).padding(14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(if (kind == InputKind.MAGNET || kind == InputKind.INFO_HASH) Lucide.Magnet else Lucide.Link, null, tint = TColors.orangeText, modifier = Modifier.size(20.dp))
        Spacer(Modifier.width(12.dp))
        Text(
            when (kind) {
                InputKind.MAGNET, InputKind.INFO_HASH -> "Add this magnet"
                InputKind.TORRENT_URL -> "Add this .torrent link"
                else -> "Download this link"
            },
            style = TType.bodyLarge.copy(fontWeight = FontWeight.SemiBold), color = TColors.orangeText,
        )
    }
}

@Composable
private fun RecentChips(s: SearchUiState, onPick: (String) -> Unit, onClear: () -> Unit) {
    if (s.recent.isEmpty()) return
    Column(Modifier.padding(horizontal = 16.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text("Recent searches", style = TType.bodySmall.copy(fontWeight = FontWeight.SemiBold), color = TColors.text2, modifier = Modifier.weight(1f))
            Text("Clear", style = TType.bodyMedium.copy(fontWeight = FontWeight.SemiBold), color = TColors.orangeText,
                modifier = Modifier.clip(TShapes.pill).clickable(onClick = onClear).padding(8.dp))
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            s.recent.take(8).forEach { r ->
                Surface(onClick = { onPick(r.query) }, shape = TShapes.pill, color = TColors.surface2) {
                    Text(r.query, style = TType.bodySmall.copy(fontWeight = FontWeight.SemiBold), color = TColors.text1,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp))
                }
            }
        }
    }
}

@Composable
private fun RecentSearches(s: SearchUiState, onPick: (String) -> Unit, onClear: () -> Unit) {
    Spacer(Modifier.height(20.dp))
    RecentChips(s, onPick, onClear)
}

/** Shown in place of results when no search sources are set up. */
internal const val NO_SOURCES_TITLE = "No search sources set up"
internal const val NO_SOURCES_BODY = "Search uses indexers you add yourself: \"indexers\" in config.json, see torust help config. " +
    "Or turn the old built-in list back on with \"builtinIndexers\": true. Magnets, .torrent files and links still work."

@Composable
private fun NoSources() {
    EmptyState(Lucide.Search, NO_SOURCES_TITLE, NO_SOURCES_BODY)
}

@Composable
private fun NoResults(s: SearchUiState, onRetry: () -> Unit, onPick: (String) -> Unit, onClear: () -> Unit) {
    val allFailed = s.sources.isNotEmpty() && s.sources.all { it.status == SourceStatus.FAILED }
    if (allFailed) {
        EmptyState(Lucide.WifiOff, "You're offline", "No source answered. Check your connection and try again.") {
            PillButton("Retry", onRetry, icon = Lucide.Refresh, height = 48.dp)
        }
    } else {
        val failed = s.failedSources.size
        EmptyState(
            Lucide.Search,
            "No results for \"${s.submitted}\"",
            if (failed > 0) "$failed source${if (failed > 1) "s" else ""} did not answer. Tap a red chip to retry it." else "Try fewer words or another category.",
        )
    }
    RecentChips(s, onPick, onClear)
}

/** Sources that publish no seeder/leecher counts (their zeros mean unknown). */
private val NO_PEER_COUNTS = setOf("fitgirl", "subsplease")
