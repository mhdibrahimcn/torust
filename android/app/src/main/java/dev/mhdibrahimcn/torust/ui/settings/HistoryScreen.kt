package dev.mhdibrahimcn.torust.ui.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.mhdibrahimcn.torust.HistoryItem
import dev.mhdibrahimcn.torust.ui.Fmt
import dev.mhdibrahimcn.torust.ui.components.EmptyState
import dev.mhdibrahimcn.torust.ui.components.PageTitle
import dev.mhdibrahimcn.torust.ui.components.PillButton
import dev.mhdibrahimcn.torust.ui.components.PillStyle
import dev.mhdibrahimcn.torust.ui.components.TopRow
import dev.mhdibrahimcn.torust.ui.icons.Lucide
import dev.mhdibrahimcn.torust.ui.theme.TColors
import dev.mhdibrahimcn.torust.ui.theme.TShapes
import dev.mhdibrahimcn.torust.ui.theme.TType

@Composable
fun HistoryScreen(
    vm: HistoryViewModel,
    onSettings: () -> Unit,
    onRerun: (String) -> Unit,
    onOpenFinished: (HistoryItem) -> Unit,
    modifier: Modifier = Modifier,
) {
    val groups by vm.groups.collectAsStateWithLifecycle()
    Column(modifier.fillMaxSize()) {
        TopRow(onSettings)
        PageTitle("History", androidx.compose.ui.text.AnnotatedString("Finished downloads and past searches"))
        if (groups.isEmpty()) {
            EmptyState(Lucide.History, "Nothing here yet.", "Finished downloads and searches show up here.")
            return@Column
        }
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 32.dp)) {
            groups.forEach { g ->
                item(key = "h:" + g.label) {
                    Text(
                        g.label.uppercase(),
                        style = TType.labelSmall.copy(fontWeight = FontWeight.SemiBold),
                        color = TColors.text2,
                        modifier = Modifier.padding(start = 12.dp, top = 18.dp, bottom = 6.dp),
                    )
                }
                item(key = "g:" + g.label) {
                    Column(Modifier.clip(TShapes.card).background(TColors.surface1)) {
                        g.rows.forEachIndexed { i, row ->
                            if (i > 0) HorizontalDivider(color = TColors.divider, modifier = Modifier.padding(horizontal = 16.dp))
                            HistoryRowView(row, onClick = {
                                when (row) {
                                    is HistoryRow.Finished -> onOpenFinished(row.item)
                                    is HistoryRow.Search -> onRerun(row.search.query)
                                }
                            }, onRemove = { vm.remove(row.key) })
                        }
                    }
                }
            }
            item(key = "clear") {
                Box(Modifier.fillMaxWidth().padding(top = 20.dp), contentAlignment = Alignment.Center) {
                    PillButton("Clear history", vm::clear, style = PillStyle.TONAL, icon = Lucide.Trash, height = 44.dp)
                }
            }
        }
    }
}

@Composable
private fun HistoryRowView(row: HistoryRow, onClick: () -> Unit, onRemove: () -> Unit) {
    val state = rememberSwipeToDismissBoxState()
    SwipeToDismissBox(
        state,
        enableDismissFromStartToEnd = false,
        onDismiss = { if (it == SwipeToDismissBoxValue.EndToStart) onRemove() },
        backgroundContent = {
            Box(Modifier.fillMaxSize().background(TColors.redBrand).padding(end = 20.dp), contentAlignment = Alignment.CenterEnd) {
                Text("Remove", style = TType.bodySmall.copy(fontWeight = FontWeight.Bold), color = androidx.compose.ui.graphics.Color.White)
            }
        },
    ) {
        Row(
            Modifier.fillMaxWidth().background(TColors.surface1).clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            when (row) {
                is HistoryRow.Finished -> {
                    Text(row.item.name, style = TType.bodyLarge, color = TColors.text1, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                    Spacer(Modifier.width(12.dp))
                    Text("Finished ${Fmt.bytes(row.item.sizeBytes)}", style = TType.bodySmall.merge(TType.num), color = TColors.gold, maxLines = 1, softWrap = false)
                }
                is HistoryRow.Search -> {
                    Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            row.search.query, style = TType.bodyLarge, color = TColors.text1, maxLines = 1,
                            overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                        )
                        Spacer(Modifier.width(6.dp))
                        Text("search", style = TType.bodyMedium, color = TColors.text3, maxLines = 1, softWrap = false)
                    }
                    Spacer(Modifier.width(12.dp))
                    Text("${row.search.results} results", style = TType.bodySmall.merge(TType.num), color = TColors.text2, maxLines = 1, softWrap = false)
                }
            }
        }
    }
}

@Suppress("unused")
private val spacer = Modifier.height(0.dp)
