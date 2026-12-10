package dev.mhdibrahimcn.torust

import android.app.Application
import android.content.Context
import java.io.File
import androidx.lifecycle.Lifecycle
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
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch

/** Something the user asked to add from outside the Add sheet (share sheet, magnet link, .torrent file). */
data class AddRequest(
    val text: String = "",
    val torrentName: String? = null,
    val torrentBytes: ByteArray? = null,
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

    fun freeBytes(): Long = freeBytesOverride?.invoke() ?: Exporter.freeBytes(
        engineSettings.state.value?.downloadDir ?: Exporter.defaultDownloadDir(context).absolutePath,
    )

    fun start() {
        rules.start()
        if (repository is FakeTorustRepository) sampler.prefillDemo()
        sampler.start()
        scope.launch {
            combine(repository.downloads, repository.seeds, prefs.state) { d, s, p ->
                p.runInBackground && (d.any { it.status == DownloadStatus.DOWNLOADING || it.status == DownloadStatus.QUEUED } ||
                    s.any { it.status == SeedStatus.SEEDING })
            }.distinctUntilChanged().collect { active ->
                if (active && ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) {
                    TransferService.start(context)
                }
            }
        }
    }

    companion object {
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
        // Process comes to the foreground with work pending -> make sure the service runs.
        ProcessLifecycleOwner.get().lifecycle.addObserver(object : androidx.lifecycle.DefaultLifecycleObserver {
            override fun onStart(owner: androidx.lifecycle.LifecycleOwner) {
                val r = container.repository
                val active = r.downloads.value.any { it.status == DownloadStatus.DOWNLOADING || it.status == DownloadStatus.QUEUED } ||
                    r.seeds.value.any { it.status == SeedStatus.SEEDING }
                if (active && container.prefs.value.runInBackground) TransferService.start(this@TorustApplication)
            }
        })
    }
}

val Context.container: AppContainer get() = (applicationContext as TorustApplication).container
