package dev.mhdibrahimcn.torust

import android.app.Application
import android.content.Context
import java.io.File
import androidx.lifecycle.ProcessLifecycleOwner
import dev.mhdibrahimcn.torust.data.AppPrefs
import dev.mhdibrahimcn.torust.data.DeviceConditions
import dev.mhdibrahimcn.torust.data.EngineSettings
import dev.mhdibrahimcn.torust.data.FakeTorustRepository
import dev.mhdibrahimcn.torust.data.RateSampler
import dev.mhdibrahimcn.torust.data.RustTorustRepository
import dev.mhdibrahimcn.torust.data.SharedPrefsStore
import dev.mhdibrahimcn.torust.data.TransferRules
import dev.mhdibrahimcn.torust.service.AndroidDeviceConditions
import dev.mhdibrahimcn.torust.service.Exporter
import dev.mhdibrahimcn.torust.service.TransferService
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch

/** Something the user asked to add from outside the Add sheet (share sheet, magnet link, .torrent file). */
data class AddRequest(
    val text: String = "",
    val torrentName: String? = null,
    val torrentBytes: ByteArray? = null,
    /** SHARED when the text came from another app's share sheet (tags a direct download). */
    val origin: LinkOrigin = LinkOrigin.LINK,
    val nonce: Long = System.nanoTime(),
) {
    override fun equals(other: Any?) = other is AddRequest && other.nonce == nonce
    override fun hashCode() = nonce.hashCode()
}

/** Manual DI: one instance per process, owned by [TorustApplication]. */
class AppContainer(
    val context: Context,
    val repository: TorustRepository,
    val prefs: AppPrefs,
    val conditions: DeviceConditions,
    val scope: CoroutineScope,
    private val freeBytesOverride: (() -> Long)? = null,
) {
    val engineSettings = EngineSettings(repository, scope)
    val rules = TransferRules(repository, engineSettings, prefs, conditions, scope)
    val sampler = RateSampler(repository, scope)
    val addRequests = MutableStateFlow<AddRequest?>(null)
    /** A query to run when Search shows (History "search again"). */
    val pendingSearch = MutableStateFlow<String?>(null)
    /** One-off messages for the app snackbar from outside Compose (intents, services). */
    val notices = MutableSharedFlow<String>(extraBufferCapacity = 4)

    fun freeBytes(): Long = freeBytesOverride?.invoke() ?: Exporter.freeBytes(
        engineSettings.state.value?.downloadDir ?: Exporter.defaultDownloadDir(context).absolutePath,
    )

    /** True while any activity of the app is started (set by [TorustApplication]). */
    val foreground = MutableStateFlow(false)

    fun start() {
        rules.start()
        if (repository is FakeTorustRepository) sampler.prefillDemo()
        sampler.start()
        var wasActive = false
        scope.launch {
            // Re-evaluated on every foreground change too, so work that shows up after a cold start
            // (restored queue) or while backgrounded still gets its service once possible.
            combine(repository.downloads, repository.seeds, prefs.state, foreground) { d, s, p, fg ->
                val active = p.runInBackground && (d.any { it.status == DownloadStatus.DOWNLOADING || it.status == DownloadStatus.QUEUED } ||
                    s.any { it.status == SeedStatus.SEEDING })
                active to fg
            }.distinctUntilChanged().collect { (active, fg) ->
                val becameActive = active && !wasActive
                wasActive = active
                // In the background only try when work just appeared (a running service is left alone).
                if (!active || !(fg || becameActive)) return@collect
                if (!TransferService.start(context) && !fg) {
                    TransferService.notifyWaiting(context, "Transfers waiting", "Open Torust to continue.")
                }
            }
        }
    }

    /** Android 15 dataSync time limit hit: pause what runs and remember it for [resumeAfterBackgroundLimit]. */
    suspend fun pauseForBackgroundLimit() {
        val ids = repository.downloads.value.filter { it.status == DownloadStatus.DOWNLOADING || it.status == DownloadStatus.QUEUED }.map { it.id } +
            repository.seeds.value.filter { it.status == SeedStatus.SEEDING }.map { it.id }
        prefs.setIdSet(KEY_LIMIT_PAUSED, prefs.idSet(KEY_LIMIT_PAUSED) + ids)
        ids.forEach { repository.pause(it) }
    }

    fun resumeAfterBackgroundLimit() {
        val ids = prefs.idSet(KEY_LIMIT_PAUSED)
        if (ids.isEmpty()) return
        prefs.setIdSet(KEY_LIMIT_PAUSED, emptySet())
        scope.launch { ids.forEach { repository.resume(it) } }
    }

    companion object {
        private const val KEY_LIMIT_PAUSED = "pausedByBackgroundLimit"

        fun create(app: Application): AppContainer {
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
            val dir = Exporter.defaultDownloadDir(app).absolutePath
            val repo: TorustRepository = if (BuildConfig.USE_FAKE_REPOSITORY) {
                // Demo build (-Ptorust.demo=true): canned data, no native engine.
                FakeTorustRepository(scope, SharedPrefsStore(app, "engine"), defaultDir = dir)
            } else {
                // Rust engine (crate torust-mobile): state in filesDir, downloads in the external files dir.
                RustTorustRepository(File(app.filesDir, "torust").absolutePath, dir)
            }
            val prefs = AppPrefs(SharedPrefsStore(app, "ui"), demoRecents = BuildConfig.USE_FAKE_REPOSITORY)
            return AppContainer(app, repo, prefs, AndroidDeviceConditions(app), scope)
        }
    }
}

class TorustApplication : Application() {
    lateinit var container: AppContainer
        private set

    override fun onCreate() {
        super.onCreate()
        container = AppContainer.create(this)
        container.start()
        // Foreground state drives the service collector in AppContainer.start(): work that is active
        // (now or once the restored queue is ready) gets its service when the app is visible.
        ProcessLifecycleOwner.get().lifecycle.addObserver(object : androidx.lifecycle.DefaultLifecycleObserver {
            override fun onStart(owner: androidx.lifecycle.LifecycleOwner) {
                TransferService.cancelWaiting(this@TorustApplication)
                container.resumeAfterBackgroundLimit()
                container.foreground.value = true
            }

            override fun onStop(owner: androidx.lifecycle.LifecycleOwner) {
                container.foreground.value = false
            }
        })
    }
}

val Context.container: AppContainer get() = (applicationContext as TorustApplication).container
