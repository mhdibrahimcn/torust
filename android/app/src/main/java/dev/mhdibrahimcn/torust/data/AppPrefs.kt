package dev.mhdibrahimcn.torust.data

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class RecentSearch(val query: String, val at: Long, val results: Int)

/** Phone-only preferences that are not part of the engine [dev.mhdibrahimcn.torust.Settings]. */
data class UiSettings(
    val pauseOnLowBattery: Boolean = true,
    val batteryThreshold: Int = 20,
    val seedOnlyWhileCharging: Boolean = false,
    val runInBackground: Boolean = true,
    val skipAddSheet: Boolean = false,
    val watchClipboard: Boolean = false,
    /** 0 = never stop. */
    val stopAtRatio: Double = 2.0,
    val downLimitKbps: Int = 0,
    val upLimitKbps: Int = 2048,
    val disabledSources: Set<String> = emptySet(),
    val requireEncryption: Boolean = false,
    val dht: Boolean = true,
    val vpnOnly: Boolean = false,
    val theme: String = "Dark",
    val recentSearches: List<RecentSearch> = emptyList(),
    val historyClearedAt: Long = 0,
)

class AppPrefs(private val store: KeyValueStore, private val demoRecents: Boolean = true) {
    private val _state = MutableStateFlow(load())
    val state: StateFlow<UiSettings> = _state.asStateFlow()
    val value: UiSettings get() = _state.value

    fun update(transform: (UiSettings) -> UiSettings) {
        val next = transform(_state.value)
        _state.value = next
        save(next)
    }

    fun addRecentSearch(query: String, results: Int, at: Long = System.currentTimeMillis()) {
        val q = query.trim()
        if (q.isEmpty()) return
        update { s ->
            s.copy(recentSearches = (listOf(RecentSearch(q, at, results)) + s.recentSearches.filterNot { it.query.equals(q, true) }).take(12))
        }
    }

    /** Small persisted id sets (items held by a rule, items paused by the background limit). */
    fun idSet(key: String): Set<String> = store.getString(key)?.split(',')?.filter { it.isNotBlank() }?.toSet().orEmpty()

    fun setIdSet(key: String, ids: Set<String>) = store.putString(key, ids.takeIf { it.isNotEmpty() }?.joinToString(","))

    private fun load(): UiSettings {
        val d = UiSettings()
        fun b(k: String, def: Boolean) = store.getString(k)?.toBooleanStrictOrNull() ?: def
        fun i(k: String, def: Int) = store.getString(k)?.toIntOrNull() ?: def
        return UiSettings(
            pauseOnLowBattery = b("pauseOnLowBattery", d.pauseOnLowBattery),
            batteryThreshold = i("batteryThreshold", d.batteryThreshold),
            seedOnlyWhileCharging = b("seedOnlyWhileCharging", d.seedOnlyWhileCharging),
            runInBackground = b("runInBackground", d.runInBackground),
            skipAddSheet = b("skipAddSheet", d.skipAddSheet),
            watchClipboard = b("watchClipboard", d.watchClipboard),
            stopAtRatio = store.getString("stopAtRatio")?.toDoubleOrNull() ?: d.stopAtRatio,
            downLimitKbps = i("downLimitKbps", d.downLimitKbps),
            upLimitKbps = i("upLimitKbps", d.upLimitKbps),
            disabledSources = store.getString("disabledSources")?.split(',')?.filter { it.isNotBlank() }?.toSet()
                ?: d.disabledSources,
            requireEncryption = b("requireEncryption", d.requireEncryption),
            dht = b("dht", d.dht),
            vpnOnly = b("vpnOnly", d.vpnOnly),
            theme = store.getString("theme") ?: d.theme,
            recentSearches = store.getString("recentSearches")?.lines()?.mapNotNull { line ->
                val p = line.split('\t')
                if (p.size == 3) RecentSearch(p[0], p[1].toLongOrNull() ?: 0, p[2].toIntOrNull() ?: 0) else null
            } ?: defaultRecents(),
            historyClearedAt = store.getString("historyClearedAt")?.toLongOrNull() ?: 0,
        )
    }

    private fun defaultRecents(): List<RecentSearch> {
        if (!demoRecents) return emptyList()
        val n = System.currentTimeMillis()
        return listOf(
            RecentSearch("fedora 43", n - 3_600_000, 12),
            RecentSearch("sintel", n - 90_000_000, 4),
            RecentSearch("debian dvd", n - 95_000_000, 3),
            RecentSearch("public domain noir", n - 200_000_000, 7),
        )
    }

    private fun save(s: UiSettings) {
        store.putString("pauseOnLowBattery", s.pauseOnLowBattery.toString())
        store.putString("batteryThreshold", s.batteryThreshold.toString())
        store.putString("seedOnlyWhileCharging", s.seedOnlyWhileCharging.toString())
        store.putString("runInBackground", s.runInBackground.toString())
        store.putString("skipAddSheet", s.skipAddSheet.toString())
        store.putString("watchClipboard", s.watchClipboard.toString())
        store.putString("stopAtRatio", s.stopAtRatio.toString())
        store.putString("downLimitKbps", s.downLimitKbps.toString())
        store.putString("upLimitKbps", s.upLimitKbps.toString())
        store.putString("disabledSources", s.disabledSources.joinToString(","))
        store.putString("requireEncryption", s.requireEncryption.toString())
        store.putString("dht", s.dht.toString())
        store.putString("vpnOnly", s.vpnOnly.toString())
        store.putString("theme", s.theme)
        store.putString(
            "recentSearches",
            s.recentSearches.joinToString("\n") { "${it.query.replace('\t', ' ')}\t${it.at}\t${it.results}" },
        )
        store.putString("historyClearedAt", s.historyClearedAt.toString())
    }
}
