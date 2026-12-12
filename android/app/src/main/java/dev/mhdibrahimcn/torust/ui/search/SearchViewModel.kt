package dev.mhdibrahimcn.torust.ui.search

import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.mhdibrahimcn.torust.AddResult
import dev.mhdibrahimcn.torust.Category
import dev.mhdibrahimcn.torust.SearchEvent
import dev.mhdibrahimcn.torust.SearchResult
import dev.mhdibrahimcn.torust.SourceInfo
import dev.mhdibrahimcn.torust.TorustRepository
import dev.mhdibrahimcn.torust.data.AppPrefs
import dev.mhdibrahimcn.torust.data.InputKind
import dev.mhdibrahimcn.torust.data.InputParser
import dev.mhdibrahimcn.torust.data.RecentSearch
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

enum class SourceStatus { IDLE, LOADING, DONE, FAILED }

data class SourceChip(
    val id: String,
    val label: String,
    val status: SourceStatus = SourceStatus.IDLE,
    val count: Int = 0,
    val error: String? = null,
    val hidden: Boolean = false,
)

/** One row after merging duplicates by info hash. */
data class MergedResult(val primary: SearchResult, val sources: List<String>) {
    val key: String get() = primary.infoHash
}

enum class SortBy(val label: String) { SEEDERS("Seeders"), SIZE("Size"), AGE("Age"), NAME("Name") }

data class SearchUiState(
    val query: String = "",
    val submitted: String = "",
    val category: Category? = null,
    val categories: List<Category> = emptyList(),
    val sources: List<SourceChip> = emptyList(),
    val raw: Map<String, List<SearchResult>> = emptyMap(),
    val sort: SortBy = SortBy.SEEDERS,
    val selected: Set<String> = emptySet(),
    val loading: Boolean = false,
    val refreshing: Boolean = false,
    val recent: List<RecentSearch> = emptyList(),
    val freeBytes: Long = Long.MAX_VALUE,
    /** No search sources are set up (no indexers, no builtinIndexers): search explains instead. */
    val noSources: Boolean = false,
) {
    val detected: InputKind = InputParser.parse(query).kind
    val isLink: Boolean
        get() = detected == InputKind.MAGNET || detected == InputKind.INFO_HASH ||
            detected == InputKind.TORRENT_URL || detected == InputKind.HTTP_URL

    val visibleSourceIds: Set<String> get() = sources.filterNot { it.hidden }.map { it.id }.toSet()

    val results: List<MergedResult> by lazy {
        val visible = visibleSourceIds
        val merged = LinkedHashMap<String, MutableList<SearchResult>>()
        raw.filterKeys { it in visible }.values.flatten().forEach { r ->
            merged.getOrPut(r.infoHash) { mutableListOf() } += r
        }
        val rows = merged.values.map { list ->
            val best = list.maxBy { it.seeders }
            MergedResult(best, listOf(best.source) + list.map { it.source }.filter { it != best.source }.distinct())
        }
        val sorted = when (sort) {
            SortBy.SEEDERS -> rows.sortedByDescending { it.primary.seeders }
            SortBy.SIZE -> rows.sortedByDescending { it.primary.sizeBytes }
            SortBy.AGE -> rows.sortedByDescending { it.primary.added ?: 0 }
            SortBy.NAME -> rows.sortedBy { it.primary.name.lowercase() }
        }
        // zero-seeder rows sink to the bottom
        sorted.filter { it.primary.seeders > 0 } + sorted.filter { it.primary.seeders == 0 }
    }

    val allCount: Int get() = results.size
    fun countFor(c: Category): Int? = if (submitted.isEmpty()) null else
        raw.values.flatten().filter { it.category == c }.distinctBy { it.infoHash }.size

    val selectedResults: List<MergedResult> get() = results.filter { it.key in selected }
    val selectedBytes: Long get() = selectedResults.sumOf { it.primary.sizeBytes }
    val notEnoughSpace: Boolean get() = selectedBytes > freeBytes
    val failedSources: List<SourceChip> get() = sources.filter { it.status == SourceStatus.FAILED }
    val finished: Boolean get() = submitted.isNotEmpty() && !loading
}

sealed interface SearchMessage {
    data class Added(val count: Int) : SearchMessage
    data class Error(val text: String) : SearchMessage
    data class OpenAdd(val text: String) : SearchMessage
}

class SearchViewModel(
    private val repo: TorustRepository,
    private val prefs: AppPrefs,
    /** Keeps query, category, sort and selection across process death; the search re-runs on restore. */
    private val saved: SavedStateHandle? = null,
    private val freeBytes: () -> Long = { Long.MAX_VALUE },
) : ViewModel() {
    private val _state = MutableStateFlow(SearchUiState(recent = prefs.value.recentSearches))
    val state: StateFlow<SearchUiState> = _state.asStateFlow()
    private val _messages = MutableSharedFlow<SearchMessage>(extraBufferCapacity = 8)
    val messages: SharedFlow<SearchMessage> = _messages.asSharedFlow()
    private var job: Job? = null
    private var allSources: List<SourceInfo> = emptyList()

    init {
        saved?.let { h ->
            val restored = h.get<String>(KEY_SUBMITTED).orEmpty()
            _state.update { s ->
                s.copy(
                    query = h.get<String>(KEY_QUERY).orEmpty(),
                    category = h.get<String>(KEY_CATEGORY)?.let { c -> Category.entries.firstOrNull { it.name == c } },
                    sort = h.get<String>(KEY_SORT)?.let { c -> SortBy.entries.firstOrNull { it.name == c } } ?: s.sort,
                )
            }
            if (restored.isNotEmpty()) {
                run(restored, onlySource = null)
                val sel = h.get<ArrayList<String>>(KEY_SELECTED).orEmpty().toSet()
                if (sel.isNotEmpty()) _state.update { it.copy(selected = sel) }
            }
            viewModelScope.launch {
                _state.collect { s ->
                    h[KEY_QUERY] = s.query
                    h[KEY_SUBMITTED] = s.submitted
                    h[KEY_CATEGORY] = s.category?.name
                    h[KEY_SORT] = s.sort.name
                    h[KEY_SELECTED] = ArrayList(s.selected)
                }
            }
        }
        viewModelScope.launch {
            allSources = repo.sources()
            _state.update { it.copy(noSources = allSources.isEmpty()) }
            applySources()
        }
        viewModelScope.launch {
            prefs.state.collect { p ->
                _state.update { it.copy(recent = p.recentSearches) }
                applySources()
            }
        }
    }

    private fun applySources() {
        val disabled = prefs.value.disabledSources
        val enabled = allSources.filter { it.id !in disabled }
        _state.update { s ->
            val previous = s.sources.associateBy { it.id }
            s.copy(
                categories = Category.entries.filter { c -> enabled.any { c in it.groups } },
                sources = enabled.filter { s.category == null || s.category in it.groups }
                    .map { previous[it.id] ?: SourceChip(it.id, it.label) }
                    .let(::orderChips),
            )
        }
    }

    /** Offline chips sort to just after the first two so they're never scrolled out of sight. */
    private fun orderChips(chips: List<SourceChip>): List<SourceChip> {
        val failed = chips.filter { it.status == SourceStatus.FAILED }
        if (failed.isEmpty()) return chips
        val ok = chips.filterNot { it.status == SourceStatus.FAILED }
        return ok.take(2) + failed + ok.drop(2)
    }

    fun onQueryChange(q: String) = _state.update { it.copy(query = q) }

    fun clearQuery() = _state.update {
        job?.cancel()
        it.copy(query = "", submitted = "", raw = emptyMap(), selected = emptySet(), loading = false,
            sources = it.sources.map { c -> c.copy(status = SourceStatus.IDLE, count = 0, error = null) })
    }

    fun submit(query: String = _state.value.query) {
        val q = query.trim()
        if (q.isEmpty()) return
        if (_state.value.copy(query = q).isLink) {
            _messages.tryEmit(SearchMessage.OpenAdd(q))
            return
        }
        _state.update { it.copy(query = q) }
        run(q, onlySource = null)
    }

    fun setCategory(c: Category?) {
        _state.update { it.copy(category = c, selected = emptySet()) }
        applySources()
        val q = _state.value.submitted
        if (q.isNotEmpty()) run(q, null)
    }

    fun refresh() {
        val q = _state.value.submitted
        if (q.isEmpty()) return
        _state.update { it.copy(refreshing = true) }
        run(q, null)
    }

    fun retrySource(id: String) {
        val q = _state.value.submitted
        if (q.isNotEmpty()) run(q, onlySource = id)
    }

    fun toggleSourceFilter(id: String) = _state.update { s ->
        s.copy(sources = s.sources.map { if (it.id == id) it.copy(hidden = !it.hidden) else it })
    }

    fun setSort(sort: SortBy) = _state.update { it.copy(sort = sort) }

    private fun run(q: String, onlySource: String?) {
        job?.cancel()
        val previous = if (onlySource != null) _state.value.raw else emptyMap()
        _state.update { s ->
            s.copy(
                submitted = q,
                loading = true,
                selected = if (onlySource == null) emptySet() else s.selected,
                raw = previous,
                freeBytes = freeBytes(),
                sources = s.sources.map {
                    if (onlySource == null || it.id == onlySource) it.copy(status = SourceStatus.LOADING, count = 0, error = null) else it
                },
            )
        }
        job = viewModelScope.launch {
            repo.search(q, _state.value.category).collect { e ->
                when (e) {
                    is SearchEvent.Results -> if (onlySource == null || e.source == onlySource) _state.update { s ->
                        s.copy(raw = s.raw + (e.source to (s.raw[e.source].orEmpty() + e.results)))
                    }
                    is SearchEvent.SourceDone -> if (onlySource == null || e.id == onlySource) _state.update { s ->
                        s.copy(
                            sources = orderChips(
                                s.sources.map {
                                    if (it.id == e.id) it.copy(
                                        status = if (e.ok) SourceStatus.DONE else SourceStatus.FAILED,
                                        count = s.raw[e.id]?.size ?: 0,
                                        error = e.error,
                                    ) else it
                                },
                            ),
                        )
                    }
                    SearchEvent.Finished -> {
                        _state.update { s ->
                            s.copy(loading = false, refreshing = false, sources = s.sources.map {
                                if (it.status == SourceStatus.LOADING) it.copy(status = SourceStatus.FAILED, error = "timeout") else it
                            })
                        }
                        if (onlySource == null) prefs.addRecentSearch(q, _state.value.results.size)
                    }
                }
            }
        }
    }

    // ---- selection --------------------------------------------------------------------

    fun toggleSelect(key: String) = _state.update { s ->
        s.copy(selected = if (key in s.selected) s.selected - key else s.selected + key, freeBytes = freeBytes())
    }

    fun clearSelection() = _state.update { it.copy(selected = emptySet()) }

    fun downloadSelected() {
        val picks = _state.value.selectedResults
        if (picks.isEmpty() || _state.value.notEnoughSpace) return
        viewModelScope.launch {
            var added = 0
            picks.forEach { r -> if (repo.add(r.primary.magnet) is AddResult.Added) added++ }
            _state.update { it.copy(selected = emptySet()) }
            _messages.emit(SearchMessage.Added(added))
        }
    }

    fun download(r: MergedResult) {
        viewModelScope.launch {
            when (val res = repo.add(r.primary.magnet)) {
                is AddResult.Added -> _messages.emit(SearchMessage.Added(1))
                is AddResult.Duplicate -> _messages.emit(SearchMessage.Error("Already in Downloads"))
                is AddResult.Invalid -> _messages.emit(SearchMessage.Error(res.reason))
            }
        }
    }

    fun clearRecent() = prefs.update { it.copy(recentSearches = emptyList()) }

    private companion object {
        const val KEY_QUERY = "search.query"
        const val KEY_SUBMITTED = "search.submitted"
        const val KEY_CATEGORY = "search.category"
        const val KEY_SORT = "search.sort"
        const val KEY_SELECTED = "search.selected"
    }
}
