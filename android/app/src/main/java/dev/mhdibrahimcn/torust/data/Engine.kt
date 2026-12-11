package dev.mhdibrahimcn.torust.data

import dev.mhdibrahimcn.torust.DownloadStatus
import dev.mhdibrahimcn.torust.SeedStatus
import dev.mhdibrahimcn.torust.Settings
import dev.mhdibrahimcn.torust.TorustRepository
import kotlin.math.sin
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** Engine settings as a flow (the contract exposes them as suspend get/set). */
class EngineSettings(private val repo: TorustRepository, scope: CoroutineScope) {
    private val _state = MutableStateFlow<Settings?>(null)
    val state: StateFlow<Settings?> = _state.asStateFlow()

    init {
        scope.launch { _state.value = repo.settings() }
    }

    suspend fun current(): Settings = _state.value ?: repo.settings().also { _state.value = it }

    /** Applies [transform]; the in-memory value changes only after the engine saved it (throws otherwise). */
    suspend fun update(transform: (Settings) -> Settings) {
        val next = transform(current())
        repo.updateSettings(next)
        _state.value = next
    }
}

/** Network and power state. Android implementation lives in [dev.mhdibrahimcn.torust.service.AndroidDeviceConditions]. */
interface DeviceConditions {
    val online: StateFlow<Boolean>
    val metered: StateFlow<Boolean>
    val batteryPercent: StateFlow<Int>
    val charging: StateFlow<Boolean>
}

class FixedDeviceConditions(
    online: Boolean = true,
    metered: Boolean = false,
    battery: Int = 80,
    charging: Boolean = false,
) : DeviceConditions {
    override val online = MutableStateFlow(online)
    override val metered = MutableStateFlow(metered)
    override val batteryPercent = MutableStateFlow(battery)
    override val charging = MutableStateFlow(charging)
}

enum class RuleReason(val banner: String, val notification: String) {
    METERED("Paused on mobile data. Wi-Fi only is on.", "Paused: waiting for Wi-Fi"),
    BATTERY("Paused while the battery is low.", "Paused: battery low"),
}

/**
 * Enforces Wi-Fi only, low-battery pause, seed-only-while-charging and the seed ratio goal
 * by calling pause/resume on the repository. Items it paused are resumed when the rule clears.
 */
class TransferRules(
    private val repo: TorustRepository,
    private val settings: EngineSettings,
    private val prefs: AppPrefs,
    private val conditions: DeviceConditions,
    private val scope: CoroutineScope,
) {
    private val _reason = MutableStateFlow<RuleReason?>(null)
    val reason: StateFlow<RuleReason?> = _reason.asStateFlow()
    private val override = MutableStateFlow(false)
    // Persisted: the engine saves a rule pause as a plain PAUSED, so after a process restart these
    // sets are the only record of what to resume when the rule clears.
    private val pausedByRule = prefs.idSet(KEY_HELD).toMutableSet()
    private val seedsPausedByRule = prefs.idSet(KEY_HELD_SEEDS).toMutableSet()
    private val lock = Mutex()

    fun start() {
        val inputs = combine(
            conditions.online, conditions.metered, conditions.batteryPercent, conditions.charging, settings.state,
        ) { online, metered, battery, charging, s -> Inputs(online, metered, battery, charging, s?.wifiOnly ?: true) }
        scope.launch {
            combine(inputs, prefs.state, override, repo.downloads, repo.seeds) { i, p, o, _, _ -> Triple(i, p, o) }
                .collect { (i, p, o) -> lock.withLock { apply(i, p, o) } }
        }
    }

    fun resumeAnyway() {
        override.value = true
    }

    private data class Inputs(val online: Boolean, val metered: Boolean, val battery: Int, val charging: Boolean, val wifiOnly: Boolean)

    private suspend fun apply(i: Inputs, p: UiSettings, overridden: Boolean) {
        val before = pausedByRule.toSet() to seedsPausedByRule.toSet()
        applyRules(i, p, overridden)
        if (before != (pausedByRule.toSet() to seedsPausedByRule.toSet())) {
            prefs.setIdSet(KEY_HELD, pausedByRule)
            prefs.setIdSet(KEY_HELD_SEEDS, seedsPausedByRule)
        }
    }

    private suspend fun applyRules(i: Inputs, p: UiSettings, overridden: Boolean) {
        val raw = when {
            i.wifiOnly && i.online && i.metered -> RuleReason.METERED
            p.pauseOnLowBattery && !i.charging && i.battery < p.batteryThreshold -> RuleReason.BATTERY
            else -> null
        }
        if (raw == null && overridden) override.value = false
        val r = if (overridden) null else raw
        _reason.value = r
        if (r != null) {
            repo.downloads.value
                .filter { it.status == DownloadStatus.DOWNLOADING || it.status == DownloadStatus.QUEUED }
                .forEach { pausedByRule += it.id; repo.pause(it.id) }
            repo.seeds.value.filter { it.status == SeedStatus.SEEDING }
                .forEach { pausedByRule += it.id; repo.pause(it.id) }
        } else if (pausedByRule.isNotEmpty()) {
            val ids = pausedByRule.toList()
            pausedByRule.clear()
            ids.forEach { repo.resume(it) }
        }
        // Seed only while charging.
        if (r == null) {
            if (p.seedOnlyWhileCharging && !i.charging) {
                repo.seeds.value.filter { it.status == SeedStatus.SEEDING }
                    .forEach { seedsPausedByRule += it.id; repo.pause(it.id) }
            } else if (seedsPausedByRule.isNotEmpty()) {
                val ids = seedsPausedByRule.toList()
                seedsPausedByRule.clear()
                ids.forEach { repo.resume(it) }
            }
        }
        // Ratio goal.
        if (p.stopAtRatio > 0) {
            repo.seeds.value.filter { it.status == SeedStatus.SEEDING && it.ratio >= p.stopAtRatio }
                .forEach { repo.pause(it.id) }
        }
    }

    /** Ids currently held back by a rule (for "paused on mobile data" meta lines). */
    fun isHeldByRule(id: String) = id in pausedByRule || id in seedsPausedByRule

    companion object {
        const val KEY_HELD = "heldByRule"
        const val KEY_HELD_SEEDS = "seedsHeldByRule"
    }
}

/** 1 Hz rate history per item for the Speed tab. */
class RateSampler(private val repo: TorustRepository, private val scope: CoroutineScope) {
    data class Sample(val down: Long, val up: Long)

    private val buffers = HashMap<String, ArrayDeque<Sample>>()
    private val _version = MutableStateFlow(0)
    val version: StateFlow<Int> = _version.asStateFlow()

    fun start() {
        scope.launch {
            while (isActive) {
                record()
                delay(1000)
            }
        }
    }

    @Synchronized
    fun record() {
        repo.downloads.value.forEach { push(it.id, Sample(it.speedBps, it.uploadBps)) }
        repo.seeds.value.forEach { push(it.id, Sample(0, it.uploadBps)) }
        _version.value++
    }

    private fun push(id: String, s: Sample) {
        val b = buffers.getOrPut(id) { ArrayDeque() }
        b.addLast(s)
        while (b.size > MAX) b.removeFirst()
    }

    @Synchronized
    fun samples(id: String): List<Sample> = buffers[id]?.toList().orEmpty()

    /** Demo only: fills 10 minutes of plausible history so the graph isn't empty on first open. */
    @Synchronized
    fun prefillDemo() {
        repo.downloads.value.filter { it.speedBps > 0 }.forEach { d ->
            val b = ArrayDeque<Sample>()
            for (i in 0 until 600) {
                val ramp = (i / 120.0).coerceAtMost(1.0)
                val w = 0.75 + 0.18 * sin(i / 9.0) + 0.12 * sin(i / 2.3 + d.id.length) + 0.1 * ramp
                b.addLast(Sample((d.speedBps * ramp * w).toLong(), (d.uploadBps * (0.6 + 0.4 * sin(i / 17.0)).coerceAtLeast(0.2)).toLong()))
            }
            buffers[d.id] = b
        }
    }

    companion object {
        const val MAX = 3600
    }
}
