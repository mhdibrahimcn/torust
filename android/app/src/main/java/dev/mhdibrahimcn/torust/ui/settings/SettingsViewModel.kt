package dev.mhdibrahimcn.torust.ui.settings

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.mhdibrahimcn.torust.HistoryItem
import dev.mhdibrahimcn.torust.Settings
import dev.mhdibrahimcn.torust.SourceInfo
import dev.mhdibrahimcn.torust.TorustRepository
import dev.mhdibrahimcn.torust.data.AppPrefs
import dev.mhdibrahimcn.torust.data.EngineSettings
import dev.mhdibrahimcn.torust.data.RecentSearch
import dev.mhdibrahimcn.torust.data.UiSettings
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class SettingsUiState(
    val engine: Settings? = null,
    val ui: UiSettings = UiSettings(),
    val sources: List<SourceInfo> = emptyList(),
    val freeBytes: Long = 0,
)

class SettingsViewModel(
    private val repo: TorustRepository,
    private val engine: EngineSettings,
    private val prefs: AppPrefs,
    private val freeBytes: () -> Long = { 0 },
) : ViewModel() {
    private val sources = MutableStateFlow<List<SourceInfo>>(emptyList())

    val state: StateFlow<SettingsUiState> = combine(engine.state, prefs.state, sources) { e, u, s ->
        SettingsUiState(e, u, s, freeBytes())
    }.stateIn(viewModelScope, SharingStarted.Eagerly, SettingsUiState(ui = prefs.value))

    init {
        viewModelScope.launch { sources.value = repo.sources() }
    }

    private val _errors = MutableSharedFlow<String>(extraBufferCapacity = 4)
    /** Engine settings that could not be saved (the switch snaps back). */
    val errors: SharedFlow<String> = _errors.asSharedFlow()

    private fun engine(transform: (Settings) -> Settings) = viewModelScope.launch {
        runCatching { engine.update(transform) }.onFailure { _errors.tryEmit("Setting not saved: ${it.message ?: "engine error"}") }
    }
    private fun ui(transform: (UiSettings) -> UiSettings) = prefs.update(transform)

    fun setWifiOnly(on: Boolean) = engine { it.copy(wifiOnly = on) }
    fun setMaxDownloads(n: Int) = engine { it.copy(maxDownloads = n.coerceIn(0, 20)) }
    fun setSeedMinutes(m: Int) = engine { it.copy(seedMinutes = m) }
    fun setDownloadDir(dir: String) = engine { it.copy(downloadDir = dir) }
    fun setHttpConnections(n: Int) = engine { it.copy(httpConnections = n.coerceIn(1, Settings.MAX_HTTP_CONNECTIONS)) }
    /** Bytes per second for all direct downloads together; 0 = no limit. */
    fun setHttpSpeedLimit(bps: Long) = engine { it.copy(httpSpeedLimit = bps.coerceAtLeast(0)) }

    fun setPauseOnLowBattery(on: Boolean) = ui { it.copy(pauseOnLowBattery = on) }
    fun setBatteryThreshold(t: Int) = ui { it.copy(batteryThreshold = t) }
    fun setSeedOnlyWhileCharging(on: Boolean) = ui { it.copy(seedOnlyWhileCharging = on) }
    fun setRunInBackground(on: Boolean) = ui { it.copy(runInBackground = on) }
    fun setSkipAddSheet(on: Boolean) = ui { it.copy(skipAddSheet = on) }
    fun setWatchClipboard(on: Boolean) = ui { it.copy(watchClipboard = on) }
    fun setStopAtRatio(r: Double) = ui { it.copy(stopAtRatio = r) }
    fun setLimits(downKbps: Int, upKbps: Int) = ui { it.copy(downLimitKbps = downKbps, upLimitKbps = upKbps) }
    fun toggleSource(id: String) = ui {
        it.copy(disabledSources = if (id in it.disabledSources) it.disabledSources - id else it.disabledSources + id)
    }
    fun setRequireEncryption(on: Boolean) = ui { it.copy(requireEncryption = on) }
    fun setDht(on: Boolean) = ui { it.copy(dht = on) }
    fun setVpnOnly(on: Boolean) = ui { it.copy(vpnOnly = on) }
    fun setTheme(t: String) = ui { it.copy(theme = t) }
}

sealed interface HistoryRow {
    val key: String
    val at: Long

    data class Finished(val item: HistoryItem) : HistoryRow {
        override val key get() = "f:" + item.id
        override val at get() = item.completedAt
    }

    data class Search(val search: RecentSearch) : HistoryRow {
        override val key get() = "s:" + search.query
        override val at get() = search.at
    }
}

data class HistoryGroup(val label: String, val rows: List<HistoryRow>)

class HistoryViewModel(
    repo: TorustRepository,
    private val prefs: AppPrefs,
    private val now: () -> Long = System::currentTimeMillis,
) : ViewModel() {
    private val hidden = MutableStateFlow<Set<String>>(emptySet())

    val groups: StateFlow<List<HistoryGroup>> = combine(repo.history, prefs.state, hidden) { h, p, hid ->
        val rows = h.filter { it.completedAt > p.historyClearedAt }.map { HistoryRow.Finished(it) } +
            p.recentSearches.filter { it.at > p.historyClearedAt }.map { HistoryRow.Search(it) }
        rows.filterNot { it.key in hid }
            .sortedByDescending { it.at }
            .groupBy { dayLabel(it.at) }
            .map { (label, list) -> HistoryGroup(label, list) }
    }.stateIn(viewModelScope, SharingStarted.Eagerly, emptyList())

    fun remove(key: String) = hidden.update { it + key }

    fun clear() = prefs.update { it.copy(historyClearedAt = now(), recentSearches = emptyList()) }

    private fun dayLabel(ms: Long): String {
        val today = Calendar.getInstance().apply { timeInMillis = now(); set(Calendar.HOUR_OF_DAY, 0); set(Calendar.MINUTE, 0); set(Calendar.SECOND, 0); set(Calendar.MILLISECOND, 0) }.timeInMillis
        return when {
            ms >= today -> "Today"
            ms >= today - 86_400_000L -> "Yesterday"
            else -> SimpleDateFormat("EEE d MMM", Locale.getDefault()).format(Date(ms))
        }
    }
}
