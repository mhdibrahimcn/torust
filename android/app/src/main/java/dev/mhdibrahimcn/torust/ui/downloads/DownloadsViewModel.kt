package dev.mhdibrahimcn.torust.ui.downloads

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.mhdibrahimcn.torust.DownloadItem
import dev.mhdibrahimcn.torust.DownloadStatus
import dev.mhdibrahimcn.torust.SeedItem
import dev.mhdibrahimcn.torust.SeedStatus
import dev.mhdibrahimcn.torust.TorustRepository
import dev.mhdibrahimcn.torust.data.AppPrefs
import dev.mhdibrahimcn.torust.data.RuleReason
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** [always] false: the segment shows only while something matches (Failed, Done). */
enum class DownloadFilter(val label: String, val always: Boolean = true) {
    ALL("All"), ACTIVE("Active"), QUEUED("Queued"), PAUSED("Paused"), DONE("Done", false), FAILED("Failed", false)
}

data class DownloadsUiState(
    val items: List<DownloadItem> = emptyList(),
    val all: List<DownloadItem> = emptyList(),
    val filter: DownloadFilter = DownloadFilter.ALL,
    val selected: Set<String> = emptySet(),
    val reason: RuleReason? = null,
    val refreshing: Boolean = false,
) {
    fun count(f: DownloadFilter) = all.count { matches(it, f) }
    val activeCount get() = all.count { it.status == DownloadStatus.DOWNLOADING }
    val queuedCount get() = count(DownloadFilter.QUEUED)
    val pausedCount get() = count(DownloadFilter.PAUSED)
    /** Finished direct downloads (torrents move to Seeding instead). */
    val doneCount get() = count(DownloadFilter.DONE)
    val totalRate get() = all.filter { it.status == DownloadStatus.DOWNLOADING }.sumOf { it.speedBps }
    /** Nav badge: active + queued. */
    val badge get() = all.count { it.status == DownloadStatus.DOWNLOADING || it.status == DownloadStatus.QUEUED }

    companion object {
        fun matches(d: DownloadItem, f: DownloadFilter) = when (f) {
            DownloadFilter.ALL -> true
            DownloadFilter.ACTIVE -> d.status == DownloadStatus.DOWNLOADING
            DownloadFilter.QUEUED -> d.status == DownloadStatus.QUEUED
            DownloadFilter.PAUSED -> d.status == DownloadStatus.PAUSED
            DownloadFilter.DONE -> d.status == DownloadStatus.COMPLETED
            DownloadFilter.FAILED -> d.status == DownloadStatus.FAILED
        }

        private fun rank(s: DownloadStatus) = when (s) {
            DownloadStatus.DOWNLOADING -> 0
            DownloadStatus.QUEUED -> 1
            DownloadStatus.PAUSED -> 2
            DownloadStatus.FAILED -> 3
            DownloadStatus.COMPLETED -> 4
        }

        /** Active first, then queued (queue order), paused, failed. Stable within groups. */
        fun order(list: List<DownloadItem>) = list.withIndex().sortedWith(compareBy({ rank(it.value.status) }, { it.index })).map { it.value }
    }
}

class DownloadsViewModel(
    private val repo: TorustRepository,
    reason: StateFlow<RuleReason?> = MutableStateFlow(null),
    private val onResumeAnyway: () -> Unit = {},
) : ViewModel() {
    private val filter = MutableStateFlow(DownloadFilter.ALL)
    private val selected = MutableStateFlow<Set<String>>(emptySet())
    private val hidden = MutableStateFlow<Set<String>>(emptySet())
    private val refreshing = MutableStateFlow(false)

    val state: StateFlow<DownloadsUiState> = combine(
        repo.downloads, combine(filter, selected, hidden, ::Triple), reason, refreshing,
    ) { list, (f, sel, hid), r, refresh ->
        val all = DownloadsUiState.order(list.filterNot { it.id in hid })
        DownloadsUiState(
            items = all.filter { DownloadsUiState.matches(it, f) },
            all = all,
            filter = f,
            selected = sel.filter { id -> all.any { it.id == id } }.toSet(),
            reason = r,
            refreshing = refresh,
        )
    }.stateIn(viewModelScope, SharingStarted.Eagerly, DownloadsUiState())

    fun setFilter(f: DownloadFilter) = filter.update { f }

    fun togglePause(id: String) {
        val item = repo.downloads.value.firstOrNull { it.id == id } ?: return
        viewModelScope.launch {
            when (item.status) {
                DownloadStatus.PAUSED -> repo.resume(id)
                DownloadStatus.FAILED -> repo.retry(id)
                DownloadStatus.DOWNLOADING, DownloadStatus.QUEUED -> repo.pause(id)
                DownloadStatus.COMPLETED -> Unit
            }
        }
    }

    fun retry(id: String) = viewModelScope.launch { repo.retry(id) }

    /** Hides the row now; [commitRemove] or [undoRemove] after the snackbar. */
    fun remove(id: String): DownloadItem? {
        val item = repo.downloads.value.firstOrNull { it.id == id } ?: return null
        hidden.update { it + id }
        selected.update { it - id }
        return item
    }

    fun undoRemove(id: String) = hidden.update { it - id }

    fun commitRemove(id: String, deleteFiles: Boolean = false) {
        viewModelScope.launch {
            val item = repo.downloads.value.firstOrNull { it.id == id }
            repo.remove(id, item?.removeDeletes(deleteFiles) ?: deleteFiles)
            hidden.update { it - id }
        }
    }

    fun toggleSelect(id: String) = selected.update { if (id in it) it - id else it + id }
    fun clearSelection() = selected.update { emptySet() }

    fun pauseSelected() = forSelected { repo.pause(it) }
    fun resumeSelected() = forSelected { repo.resume(it) }
    fun removeSelected(): List<DownloadItem> {
        val ids = selected.value
        clearSelection()
        return ids.mapNotNull { remove(it) }
    }

    private fun forSelected(block: suspend (String) -> Unit) {
        val ids = selected.value
        clearSelection()
        viewModelScope.launch { ids.forEach { block(it) } }
    }

    /** Pull to refresh: re-announce to trackers. The fake just waits a moment. */
    fun refresh() {
        viewModelScope.launch {
            refreshing.value = true
            delay(900)
            refreshing.value = false
        }
    }

    fun resumeAnyway() = onResumeAnyway()
}

data class SeedingUiState(
    val items: List<SeedItem> = emptyList(),
    val goal: Double = 2.0,
    val reason: RuleReason? = null,
) {
    val seedingCount get() = items.count { it.status == SeedStatus.SEEDING }
    val upRate get() = items.sumOf { it.uploadBps }
    val uploadedTotal get() = items.sumOf { it.uploadedBytes }
    val overallRatio get() = items.sumOf { it.sizeBytes }.let { if (it > 0) uploadedTotal.toDouble() / it else 0.0 }
    fun isDone(s: SeedItem) = goal > 0 && s.ratio >= goal
}

class SeedingViewModel(
    private val repo: TorustRepository,
    prefs: AppPrefs,
    reason: StateFlow<RuleReason?> = MutableStateFlow(null),
) : ViewModel() {
    private val hidden = MutableStateFlow<Set<String>>(emptySet())

    val state: StateFlow<SeedingUiState> = combine(repo.seeds, hidden, prefs.state, reason) { seeds, hid, p, r ->
        SeedingUiState(seeds.filterNot { it.id in hid }, p.stopAtRatio, r)
    }.stateIn(viewModelScope, SharingStarted.Eagerly, SeedingUiState())

    fun togglePause(id: String) {
        val s = repo.seeds.value.firstOrNull { it.id == id } ?: return
        viewModelScope.launch { if (s.status == SeedStatus.SEEDING) repo.pause(id) else repo.resume(id) }
    }

    fun remove(id: String): SeedItem? {
        val s = repo.seeds.value.firstOrNull { it.id == id } ?: return null
        hidden.update { it + id }
        return s
    }

    fun undoRemove(id: String) = hidden.update { it - id }

    fun commitRemove(id: String) {
        viewModelScope.launch {
            repo.stopSeeding(id)
            hidden.update { it - id }
        }
    }
}
