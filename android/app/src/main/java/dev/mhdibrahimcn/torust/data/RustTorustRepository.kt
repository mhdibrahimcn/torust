package dev.mhdibrahimcn.torust.data

import android.util.Log
import dev.mhdibrahimcn.torust.AddResult
import dev.mhdibrahimcn.torust.Category
import dev.mhdibrahimcn.torust.DownloadItem
import dev.mhdibrahimcn.torust.DownloadStatus
import dev.mhdibrahimcn.torust.HistoryItem
import dev.mhdibrahimcn.torust.HttpInfo
import dev.mhdibrahimcn.torust.LinkOrigin
import dev.mhdibrahimcn.torust.SearchEvent
import dev.mhdibrahimcn.torust.SearchResult
import dev.mhdibrahimcn.torust.SeedItem
import dev.mhdibrahimcn.torust.SeedStatus
import dev.mhdibrahimcn.torust.Settings
import dev.mhdibrahimcn.torust.SourceInfo
import dev.mhdibrahimcn.torust.TorustRepository
import dev.mhdibrahimcn.torust.ffi.TorustEngine
import dev.mhdibrahimcn.torust.ffi.TorustException
import dev.mhdibrahimcn.torust.ffi.Snapshot as FfiSnapshot
import dev.mhdibrahimcn.torust.ffi.SearchEvent as FfiSearchEvent
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.buffer
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.channels.Channel

/**
 * [TorustRepository] over the Rust engine (crate `torust-mobile`, UniFFI). The engine owns its
 * own tokio runtime; snapshots arrive on a Rust thread at most 2x/s and land in the state flows.
 *
 * @param dataDir app-private state (queue, session, config.json), e.g. `filesDir/torust`.
 * @param downloadDir default target when config.json names none, e.g. the external files dir.
 */
class RustTorustRepository(dataDir: String, downloadDir: String) : TorustRepository {
    private val engine = TorustEngine(dataDir, downloadDir)

    private val _downloads = MutableStateFlow<List<DownloadItem>>(emptyList())
    private val _seeds = MutableStateFlow<List<SeedItem>>(emptyList())
    private val _history = MutableStateFlow<List<HistoryItem>>(emptyList())
    override val downloads: StateFlow<List<DownloadItem>> = _downloads.asStateFlow()
    override val seeds: StateFlow<List<SeedItem>> = _seeds.asStateFlow()
    override val history: StateFlow<List<HistoryItem>> = _history.asStateFlow()
    private val _ready = MutableStateFlow(false)
    override val ready: StateFlow<Boolean> = _ready.asStateFlow()

    /** id -> removal time; hides rows a snapshot built before the remove would bring back. */
    private val recentlyRemoved = HashMap<String, Long>()

    /** Engine-reported failures (id, name, error). */
    private val _failures = MutableSharedFlow<Triple<String, String, String>>(extraBufferCapacity = 16)
    val failures: SharedFlow<Triple<String, String, String>> = _failures.asSharedFlow()

    private val subscription = engine.subscribe(object : dev.mhdibrahimcn.torust.ffi.SnapshotListener {
        override fun onSnapshot(snapshot: FfiSnapshot) = publish(snapshot)
        override fun onCompleted(id: String, name: String) {}
        override fun onFailed(id: String, name: String, error: String) {
            Log.w(TAG, "download failed: $name: $error")
            _failures.tryEmit(Triple(id, name, error))
        }
        override fun onHttpCompleted(id: String, name: String, path: String) {}
        override fun onHttpFailed(id: String, name: String, error: String) {
            Log.w(TAG, "direct download failed: $name: $error")
            _failures.tryEmit(Triple(DownloadItem.LINK_KEY + id, name, error))
        }
    })

    init {
        publish(engine.snapshot())
    }

    /**
     * Called from the Rust thread and from [remove] on main, so serialized. Seeds and history are
     * published before downloads: a finishing item is briefly in both lists, never in neither,
     * so an open detail sheet never loses it.
     */
    @Synchronized
    private fun publish(s: FfiSnapshot) {
        val now = System.currentTimeMillis()
        recentlyRemoved.values.removeAll { now - it > REMOVED_GRACE_MS }
        val gone = recentlyRemoved.keys
        _seeds.value = s.seeds.filter { it.id !in gone }.map { it.toApp() }
        _history.value = s.history.map { it.toApp() }
        // Direct downloads share the list with torrents (ids prefixed with LINK_KEY).
        _downloads.value = s.downloads.filter { it.id !in gone }.map { it.toApp() } +
            s.http.map { it.toApp() }.filter { it.id !in gone }
        if (!_ready.value) _ready.value = engine.isReady()
    }

    // ---- search ---------------------------------------------------------------------

    override suspend fun sources(): List<SourceInfo> = guard(emptyList()) {
        engine.sources().map { s -> SourceInfo(s.id, s.label, s.groups.map { it.toApp() }) }
    }

    override fun search(query: String, category: Category?): Flow<SearchEvent> = callbackFlow {
        val sub = engine.search(query, category?.toFfi(), object : dev.mhdibrahimcn.torust.ffi.SearchListener {
            override fun onEvent(event: FfiSearchEvent) {
                val ev = event.toApp()
                trySend(ev)
                if (ev is SearchEvent.Finished) channel.close()
            }
        })
        awaitClose {
            sub.cancel()
            sub.close()
        }
    }.buffer(Channel.UNLIMITED)

    // ---- queue ----------------------------------------------------------------------

    override suspend fun add(input: String, dir: String?): AddResult = addResult {
        engine.add(input.trim(), dir?.takeIf { it.isNotBlank() })
    }

    override suspend fun addTorrentBytes(bytes: ByteArray, name: String?): AddResult = addResult {
        engine.addTorrentBytes(bytes, name)
    }

    override suspend fun addLink(url: String, fileName: String?, referrer: String?, origin: LinkOrigin): AddResult {
        val r = addResult(DownloadItem.LINK_KEY) {
            engine.addHttp(url.trim(), fileName?.takeIf { it.isNotBlank() }, referrer?.takeIf { it.isNotBlank() }, origin.tag)
        }
        // Show the new row at once instead of on the next push.
        if (r is AddResult.Added) publish(engine.snapshot())
        return r
    }

    override suspend fun probeLink(url: String): dev.mhdibrahimcn.torust.LinkProbe? = guard(null) {
        engine.probeHttp(url.trim(), 6_000uL).let {
            dev.mhdibrahimcn.torust.LinkProbe(it.name, it.size?.clampToLong(), it.resumable, it.error)
        }
    }

    /** [prefix]: what the app puts before the engine's id ([DownloadItem.LINK_KEY] for direct downloads). */
    private inline fun addResult(prefix: String = "", block: () -> dev.mhdibrahimcn.torust.ffi.AddResult): AddResult = try {
        when (val r = block()) {
            is dev.mhdibrahimcn.torust.ffi.AddResult.Added -> {
                synchronized(this) { recentlyRemoved.remove(prefix + r.id) }
                AddResult.Added(prefix + r.id, r.name)
            }
            is dev.mhdibrahimcn.torust.ffi.AddResult.Invalid -> AddResult.Invalid(r.reason)
            is dev.mhdibrahimcn.torust.ffi.AddResult.Duplicate -> {
                val id = prefix + r.id
                val d = downloads.value.firstOrNull { it.id == id }
                val name = d?.name ?: seeds.value.firstOrNull { it.id == id }?.name
                    ?: history.value.firstOrNull { it.id == id }?.name ?: id
                AddResult.Duplicate(id, name, d?.progress ?: 1.0)
            }
        }
    } catch (e: TorustException) {
        AddResult.Invalid(e.describe())
    }

    /** The engine id of a direct download row, or null for torrents. */
    private fun httpId(id: String) = if (id.startsWith(DownloadItem.LINK_KEY)) id.removePrefix(DownloadItem.LINK_KEY) else null

    /** Seeds have no pause in the core: pausing one stops seeding, resuming starts it again. */
    private fun isSeed(id: String) = seeds.value.any { it.id == id } && downloads.value.none { it.id == id }

    override suspend fun pause(id: String) = guard(Unit) {
        trace("pause", id)
        val h = httpId(id)
        when {
            h != null -> { engine.httpPause(h); publish(engine.snapshot()) }
            isSeed(id) -> engine.stopSeeding(id)
            else -> engine.pause(id)
        }
    }

    override suspend fun resume(id: String) = guard(Unit) {
        trace("resume", id)
        val h = httpId(id)
        when {
            h != null -> { engine.httpResume(h); publish(engine.snapshot()) }
            isSeed(id) -> engine.startSeeding(id)
            else -> engine.resume(id)
        }
    }

    override suspend fun retry(id: String) = guard(Unit) {
        val h = httpId(id)
        if (h != null) {
            engine.httpRetry(h)
            publish(engine.snapshot())
        } else {
            engine.retry(id)
        }
    }

    override suspend fun remove(id: String, deleteFiles: Boolean) = guard(Unit) {
        val h = httpId(id)
        if (h != null) engine.httpRemove(h, deleteFiles) else engine.remove(id, deleteFiles)
        synchronized(this) { recentlyRemoved[id] = System.currentTimeMillis() }
        publish(engine.snapshot())
    }

    override suspend fun stopSeeding(id: String) = guard(Unit) { engine.stopSeeding(id) }

    // ---- settings -------------------------------------------------------------------

    override suspend fun settings(): Settings = engine.settings().let {
        Settings(
            it.downloadDir, it.maxDownloads.toInt(), it.seedMinutes.toInt(), it.wifiOnly, it.trackers,
            httpConnections = it.httpConnections.toInt(), httpSpeedLimit = it.httpSpeedLimit.clampToLong(),
        )
    }

    /** Not guarded: callers must learn that the change was not saved. */
    override suspend fun updateSettings(s: Settings) = try {
        engine.updateSettings(
            dev.mhdibrahimcn.torust.ffi.Settings(
                downloadDir = s.downloadDir,
                maxDownloads = s.maxDownloads.coerceAtLeast(0).toUInt(),
                seedMinutes = s.seedMinutes.coerceAtLeast(0).toUInt(),
                wifiOnly = s.wifiOnly,
                trackers = s.trackers,
                httpConnections = s.httpConnections.coerceIn(1, Settings.MAX_HTTP_CONNECTIONS).toUInt(),
                httpSpeedLimit = s.httpSpeedLimit.coerceAtLeast(0).toULong(),
            ),
        )
    } catch (e: TorustException) {
        Log.w(TAG, "settings not saved: ${e.describe()}")
        throw IllegalStateException(e.describe(), e)
    }

    suspend fun shutdown() {
        subscription.cancel()
        guard(Unit) { engine.shutdown() }
    }

    private fun trace(what: String, id: String) {
        if (dev.mhdibrahimcn.torust.BuildConfig.DEBUG) Log.d(TAG, "$what $id", Throwable("caller"))
    }

    private inline fun <T> guard(fallback: T, block: () -> T): T = try {
        block()
    } catch (e: TorustException) {
        Log.w(TAG, "engine call failed: ${e.describe()}")
        fallback
    }

    companion object {
        private const val TAG = "torust"
        private const val REMOVED_GRACE_MS = 3_000L
    }
}

private fun TorustException.describe(): String = when (this) {
    is TorustException.Invalid -> msg
    is TorustException.Startup -> "Engine failed to start: $msg"
    is TorustException.Io -> msg
    is TorustException.ShutDown -> "Engine is shut down"
}

private fun String.orNullIfBlank() = takeIf { it.isNotBlank() }

private fun dev.mhdibrahimcn.torust.ffi.Category.toApp() = when (this) {
    dev.mhdibrahimcn.torust.ffi.Category.GAMES -> Category.GAMES
    dev.mhdibrahimcn.torust.ffi.Category.MOVIES -> Category.MOVIES
    dev.mhdibrahimcn.torust.ffi.Category.TV -> Category.TV
    dev.mhdibrahimcn.torust.ffi.Category.ANIME -> Category.ANIME
}

private fun Category.toFfi() = when (this) {
    Category.GAMES -> dev.mhdibrahimcn.torust.ffi.Category.GAMES
    Category.MOVIES -> dev.mhdibrahimcn.torust.ffi.Category.MOVIES
    Category.TV -> dev.mhdibrahimcn.torust.ffi.Category.TV
    Category.ANIME -> dev.mhdibrahimcn.torust.ffi.Category.ANIME
}

private fun dev.mhdibrahimcn.torust.ffi.DownloadStatus.toApp() = when (this) {
    dev.mhdibrahimcn.torust.ffi.DownloadStatus.DOWNLOADING -> DownloadStatus.DOWNLOADING
    dev.mhdibrahimcn.torust.ffi.DownloadStatus.QUEUED -> DownloadStatus.QUEUED
    dev.mhdibrahimcn.torust.ffi.DownloadStatus.PAUSED -> DownloadStatus.PAUSED
    dev.mhdibrahimcn.torust.ffi.DownloadStatus.COMPLETED -> DownloadStatus.COMPLETED
    dev.mhdibrahimcn.torust.ffi.DownloadStatus.FAILED -> DownloadStatus.FAILED
}

private fun dev.mhdibrahimcn.torust.ffi.SeedStatus.toApp() = when (this) {
    dev.mhdibrahimcn.torust.ffi.SeedStatus.SEEDING -> SeedStatus.SEEDING
    dev.mhdibrahimcn.torust.ffi.SeedStatus.PAUSED -> SeedStatus.PAUSED
    dev.mhdibrahimcn.torust.ffi.SeedStatus.MISSING -> SeedStatus.MISSING
}

private fun ULong.clampToLong(): Long = if (this > Long.MAX_VALUE.toULong()) Long.MAX_VALUE else toLong()

internal fun dev.mhdibrahimcn.torust.ffi.DownloadItem.toApp() = DownloadItem(
    id = id,
    name = name,
    source = source.orNullIfBlank(),
    status = status.toApp(),
    progress = progress.coerceIn(0.0, 1.0),
    totalBytes = totalBytes.clampToLong(),
    downloadedBytes = downloadedBytes.clampToLong(),
    speedBps = speedBps.clampToLong(),
    uploadBps = uploadBps.clampToLong(),
    peers = peers.toInt(),
    etaSeconds = etaSeconds?.clampToLong(),
    error = error,
    dir = dir.orNullIfBlank(),
)

internal fun dev.mhdibrahimcn.torust.ffi.HttpDownload.toApp(): DownloadItem {
    val total = totalBytes?.clampToLong()?.takeIf { it > 0 }
    val done = downloadedBytes.clampToLong()
    return DownloadItem(
        id = DownloadItem.LINK_KEY + id,
        name = name,
        source = host.orNullIfBlank(),
        status = status.toApp(),
        progress = if (total != null) (done.toDouble() / total).coerceIn(0.0, 1.0) else 0.0,
        totalBytes = total ?: 0,
        downloadedBytes = done,
        speedBps = speedBps.clampToLong(),
        uploadBps = 0,
        peers = 0,
        etaSeconds = etaSeconds?.clampToLong(),
        error = error,
        dir = dir.orNullIfBlank(),
        http = HttpInfo(
            url = url,
            host = host,
            origin = LinkOrigin.of(source),
            connections = connections.toInt(),
            resumable = resumable,
            sizeKnown = total != null,
            savedPath = savedPath,
        ),
    )
}

internal fun dev.mhdibrahimcn.torust.ffi.SeedItem.toApp() = SeedItem(
    id = id,
    name = name,
    source = source.orNullIfBlank(),
    sizeBytes = sizeBytes.clampToLong(),
    status = status.toApp(),
    uploadBps = uploadBps.clampToLong(),
    uploadedBytes = uploadedBytes.clampToLong(),
    peers = peers.toInt(),
    trackerError = trackerError,
    dir = dir.orNullIfBlank(),
)

internal fun dev.mhdibrahimcn.torust.ffi.HistoryItem.toApp() = HistoryItem(
    id = id,
    name = name,
    source = source.orNullIfBlank(),
    sizeBytes = sizeBytes.clampToLong(),
    files = files?.toInt(),
    completedAt = completedAt,
    dir = dir.orNullIfBlank(),
)

internal fun dev.mhdibrahimcn.torust.ffi.SearchResult.toApp() = SearchResult(
    infoHash = infoHash,
    name = name,
    sizeBytes = sizeBytes.clampToLong(),
    seeders = seeders.toInt(),
    leechers = leechers.toInt(),
    source = source,
    magnet = magnet,
    category = category.toApp(),
    added = added,
)

internal fun FfiSearchEvent.toApp(): SearchEvent = when (this) {
    is FfiSearchEvent.Results -> SearchEvent.Results(source, results.map { it.toApp() })
    is FfiSearchEvent.SourceDone -> SearchEvent.SourceDone(id, ok, error)
    FfiSearchEvent.Finished -> SearchEvent.Finished
}
