package dev.mhdibrahimcn.torust.data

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
import java.io.File
import java.security.MessageDigest
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.channelFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * Demo engine: open-licence titles only (Linux ISOs, Blender open movies, public-domain
 * films), simulated progress, persisted settings. Pass [simulate] = false for frozen,
 * deterministic data (screenshot tests).
 */
class FakeTorustRepository(
    private val scope: CoroutineScope,
    private val store: KeyValueStore = InMemoryStore(),
    private val defaultDir: String = "/storage/emulated/0/Android/data/dev.mhdibrahimcn.torust/files/Download/torust",
    private val simulate: Boolean = true,
    private val tickMs: Long = 500,
    private val searchDelayMs: Long = 350,
    private val now: () -> Long = System::currentTimeMillis,
) : TorustRepository {

    private val _downloads = MutableStateFlow(demoDownloads())
    private val _seeds = MutableStateFlow(demoSeeds())
    private val _history = MutableStateFlow(demoHistory())
    override val downloads: StateFlow<List<DownloadItem>> = _downloads.asStateFlow()
    override val seeds: StateFlow<List<SeedItem>> = _seeds.asStateFlow()
    override val history: StateFlow<List<HistoryItem>> = _history.asStateFlow()
    override val ready: StateFlow<Boolean> = MutableStateFlow(true)

    private var settings: Settings = loadSettings()
    private val base = mutableMapOf<String, Long>() // base speed per id
    private val metadataTicks = mutableMapOf<String, Int>()
    private val pendingTotals = mutableMapOf<String, Long>()
    private var t = 0

    init {
        _downloads.value.forEach { base[it.id] = max(it.speedBps, 2 * MB) }
        if (simulate) scope.launch {
            while (isActive) {
                delay(tickMs)
                tick(tickMs / 1000.0)
            }
        }
    }

    // ---- search ---------------------------------------------------------------------

    override suspend fun sources(): List<SourceInfo> = SOURCES

    override fun search(query: String, category: Category?): Flow<SearchEvent> = channelFlow {
        val terms = query.lowercase().split(Regex("\\s+")).filter { it.isNotBlank() }
        val active = SOURCES.filter { category == null || category in it.groups }
        // fast sources first
        val order = active.sortedBy { SOURCE_LATENCY[it.id] ?: 3 }
        val jobs = order.map { src ->
            launch {
                delay(searchDelayMs * (SOURCE_LATENCY[src.id] ?: 3))
                if (src.id == "custom:games") {
                    send(SearchEvent.SourceDone(src.id, ok = false, error = "offline"))
                    return@launch
                }
                val hits = CATALOG.filter { c ->
                    src.id in c.sources && (category == null || c.category == category) &&
                        terms.isNotEmpty() && terms.all { c.name.lowercase().contains(it) }
                }.map { it.toResult(src.id) }
                if (hits.isNotEmpty()) send(SearchEvent.Results(src.id, hits))
                send(SearchEvent.SourceDone(src.id, ok = true))
            }
        }
        jobs.forEach { it.join() }
        send(SearchEvent.Finished)
    }

    // ---- queue ----------------------------------------------------------------------

    override suspend fun add(input: String, dir: String?): AddResult {
        val p = InputParser.parse(input)
        val (id, name) = when (p.kind) {
            InputKind.MAGNET, InputKind.INFO_HASH -> {
                val known = CATALOG.firstOrNull { it.hash == p.infoHash }
                p.infoHash!! to (p.name ?: known?.name ?: "Torrent ${p.infoHash.take(8)}")
            }
            InputKind.TORRENT_URL -> sha1(input).let { it to (p.name ?: it.take(8)) }
            InputKind.HTTP_URL -> return addLink(input)
            else -> return AddResult.Invalid("That isn't a magnet, .torrent or link")
        }
        return enqueue(id, name)
    }

    /** Demo probe: "100MB.bin" is 100 MB, anything else 48 MB; ranges always work. */
    override suspend fun probeLink(url: String): dev.mhdibrahimcn.torust.LinkProbe? {
        val p = InputParser.parse(url)
        if (p.kind != InputKind.HTTP_URL) return dev.mhdibrahimcn.torust.LinkProbe("", null, false, "not a link")
        val name = p.name ?: p.host ?: "download"
        val mb = Regex("(\\d+)\\s*MB", RegexOption.IGNORE_CASE).find(name)?.groupValues?.get(1)?.toLongOrNull() ?: 48
        return dev.mhdibrahimcn.torust.LinkProbe(name, mb * MB, true)
    }

    override suspend fun addLink(url: String, fileName: String?, referrer: String?, origin: LinkOrigin): AddResult {
        val p = InputParser.parse(url)
        if (p.kind != InputKind.HTTP_URL && p.kind != InputKind.TORRENT_URL) return AddResult.Invalid("only http and https links can be downloaded")
        val clean = url.trim().substringBefore('#')
        _downloads.value.firstOrNull {
            it.http?.url == clean && it.status != DownloadStatus.COMPLETED && it.status != DownloadStatus.FAILED
        }?.let { return AddResult.Duplicate(it.id, it.name, it.progress) }
        val id = DownloadItem.LINK_KEY + sha1(clean + now()).take(12)
        val name = fileName?.takeIf { it.isNotBlank() } ?: p.name ?: p.host ?: "download"
        val active = _downloads.value.count { it.status == DownloadStatus.DOWNLOADING }
        val canStart = settings.maxDownloads == 0 || active < settings.maxDownloads
        base[id] = 6 * MB + (id.hashCode().toLong() and 0x7) * MB
        metadataTicks[id] = 2
        pendingTotals[id] = 100 * MB + (id.hashCode().toLong() and 0xFFF) * 10_000
        _downloads.update {
            listOf(
                DownloadItem(
                    id = id, name = name, source = p.host,
                    status = if (canStart) DownloadStatus.DOWNLOADING else DownloadStatus.QUEUED,
                    progress = 0.0, totalBytes = 0, downloadedBytes = 0, speedBps = 0, uploadBps = 0, peers = 0,
                    dir = settings.downloadDir,
                    http = HttpInfo(clean, p.host.orEmpty(), origin, 0, resumable = false, sizeKnown = false, savedPath = "${settings.downloadDir}/$name"),
                ),
            ) + it
        }
        return AddResult.Added(id, name)
    }

    override suspend fun addTorrentBytes(bytes: ByteArray, name: String?): AddResult {
        if (bytes.isEmpty() || bytes[0] != 'd'.code.toByte()) {
            return AddResult.Invalid("That file isn't a .torrent")
        }
        val n = (name ?: "torrent").removeSuffix(".torrent")
        return enqueue(sha1(bytes.decodeToString()), n)
    }

    private fun enqueue(id: String, name: String): AddResult {
        _downloads.value.firstOrNull { it.id == id }?.let {
            return AddResult.Duplicate(it.id, it.name, it.progress)
        }
        _seeds.value.firstOrNull { it.id == id }?.let {
            return AddResult.Duplicate(it.id, it.name, 1.0)
        }
        val known = CATALOG.firstOrNull { it.hash == id }
        val active = _downloads.value.count { it.status == DownloadStatus.DOWNLOADING }
        val canStart = settings.maxDownloads == 0 || active < settings.maxDownloads
        val total = known?.size ?: (700 * MB + (id.hashCode().toLong() and 0xFFFF) * 40_000)
        base[id] = 3 * MB + (id.hashCode().toLong() and 0x7) * MB
        metadataTicks[id] = 3
        _downloads.update {
            listOf(
                DownloadItem(
                    id = id, name = name, source = known?.sources?.first(),
                    status = if (canStart) DownloadStatus.DOWNLOADING else DownloadStatus.QUEUED,
                    progress = 0.0, totalBytes = if (canStart) 0 else total, downloadedBytes = 0,
                    speedBps = 0, uploadBps = 0, peers = 0,
                ),
            ) + it
        }
        pendingTotals[id] = total
        return AddResult.Added(id, name)
    }

    override suspend fun pause(id: String) {
        _downloads.update { list ->
            list.map {
                if (it.id == id && (it.status == DownloadStatus.DOWNLOADING || it.status == DownloadStatus.QUEUED)) {
                    it.copy(status = DownloadStatus.PAUSED, speedBps = 0, uploadBps = 0, etaSeconds = null, http = it.http?.copy(connections = 0))
                } else it
            }
        }
        _seeds.update { list ->
            list.map { if (it.id == id) it.copy(status = SeedStatus.PAUSED, uploadBps = 0) else it }
        }
    }

    override suspend fun resume(id: String) {
        val active = _downloads.value.count { it.status == DownloadStatus.DOWNLOADING }
        val canStart = settings.maxDownloads == 0 || active < settings.maxDownloads
        _downloads.update { list ->
            list.map {
                if (it.id == id && it.status == DownloadStatus.PAUSED) {
                    it.copy(status = if (canStart) DownloadStatus.DOWNLOADING else DownloadStatus.QUEUED)
                } else it
            }
        }
        _seeds.update { list ->
            list.map { if (it.id == id && it.status == SeedStatus.PAUSED) it.copy(status = SeedStatus.SEEDING) else it }
        }
    }

    override suspend fun retry(id: String) {
        _downloads.update { list ->
            list.map {
                if (it.id == id && it.status == DownloadStatus.FAILED) {
                    it.copy(status = DownloadStatus.DOWNLOADING, error = null)
                } else it
            }
        }
    }

    override suspend fun remove(id: String, deleteFiles: Boolean) {
        _downloads.update { list -> list.filterNot { it.id == id } }
        _seeds.update { list -> list.filterNot { it.id == id } }
    }

    override suspend fun stopSeeding(id: String) {
        val s = _seeds.value.firstOrNull { it.id == id } ?: return
        _seeds.update { list -> list.filterNot { it.id == id } }
        if (_history.value.none { it.id == id }) {
            _history.update { listOf(HistoryItem(s.id, s.name, s.source, s.sizeBytes, 1, now())) + it }
        }
    }

    // ---- settings -------------------------------------------------------------------

    override suspend fun settings(): Settings = settings

    override suspend fun updateSettings(s: Settings) {
        settings = s
        store.putString("downloadDir", s.downloadDir)
        store.putString("maxDownloads", s.maxDownloads.toString())
        store.putString("seedMinutes", s.seedMinutes.toString())
        store.putString("wifiOnly", s.wifiOnly.toString())
        store.putString("trackers", s.trackers.joinToString("\n"))
        store.putString("httpConnections", s.httpConnections.toString())
        store.putString("httpSpeedLimit", s.httpSpeedLimit.toString())
    }

    private fun loadSettings() = Settings(
        downloadDir = store.getString("downloadDir") ?: defaultDir,
        maxDownloads = store.getString("maxDownloads")?.toIntOrNull() ?: 3,
        seedMinutes = store.getString("seedMinutes")?.toIntOrNull() ?: 0,
        wifiOnly = store.getString("wifiOnly")?.toBooleanStrictOrNull() ?: true,
        trackers = store.getString("trackers")?.split("\n")?.filter { it.isNotBlank() } ?: DEFAULT_TRACKERS,
        httpConnections = store.getString("httpConnections")?.toIntOrNull() ?: Settings.DEFAULT_HTTP_CONNECTIONS,
        httpSpeedLimit = store.getString("httpSpeedLimit")?.toLongOrNull() ?: 0,
    )

    // ---- simulation -----------------------------------------------------------------

    /** Advances the simulation by [dt] seconds. Public for tests. */
    /** Screenshot / test hook: replaces (or adds) the row with [item]'s id. */
    fun put(item: DownloadItem) = _downloads.update { list ->
        if (list.any { it.id == item.id }) list.map { if (it.id == item.id) item else it } else listOf(item) + list
    }

    fun tick(dt: Double) {
        t++
        val finished = mutableListOf<DownloadItem>()
        val finishedLinks = mutableListOf<String>()
        _downloads.update { list ->
            var active = list.count { it.status == DownloadStatus.DOWNLOADING }
            list.map { d ->
                when (d.status) {
                    DownloadStatus.DOWNLOADING -> {
                        val left = metadataTicks[d.id]
                        if (left != null && left > 0) {
                            metadataTicks[d.id] = left - 1
                            if (d.http != null) {
                                // The probe: size and range support arrive, connections open.
                                return@map if (left - 1 == 0) d.copy(
                                    totalBytes = pendingTotals[d.id] ?: d.totalBytes,
                                    http = d.http.copy(sizeKnown = true, resumable = true, connections = settings.httpConnections),
                                ) else d.copy(http = d.http.copy(connections = 1))
                            }
                            if (left - 1 == 0) {
                                return@map d.copy(totalBytes = pendingTotals[d.id] ?: d.totalBytes, peers = 6)
                            }
                            return@map d.copy(peers = 3 - left + 1)
                        }
                        val b = base[d.id] ?: (4 * MB)
                        val wobble = 1.0 + 0.18 * sin(t / 3.0 + d.id.hashCode())
                        val speed = (b * wobble).toLong()
                        val done = min(d.totalBytes, d.downloadedBytes + (speed * dt).toLong())
                        val progress = if (d.totalBytes > 0) done.toDouble() / d.totalBytes else 0.0
                        val nd = d.copy(
                            downloadedBytes = done,
                            progress = progress,
                            speedBps = speed,
                            uploadBps = if (d.http != null) 0 else speed / 12,
                            peers = if (d.http != null) 0 else (d.peers + if (t % 4 == 0) 1 else 0).coerceIn(4, 60),
                            etaSeconds = if (speed > 0) (d.totalBytes - done) / speed else null,
                            http = d.http?.copy(connections = settings.httpConnections),
                        )
                        if (done >= d.totalBytes && d.totalBytes > 0) {
                            // Direct downloads stay in the list, done; torrents move on to seeding.
                            if (d.http != null) {
                                finishedLinks += d.name
                                return@map nd.copy(status = DownloadStatus.COMPLETED, progress = 1.0, speedBps = 0, etaSeconds = null, http = nd.http?.copy(connections = 0))
                            }
                            finished += nd
                        }
                        nd
                    }
                    DownloadStatus.QUEUED -> {
                        if (settings.maxDownloads == 0 || active < settings.maxDownloads) {
                            active++
                            d.copy(status = DownloadStatus.DOWNLOADING)
                        } else d
                    }
                    else -> d
                }
            }.filterNot { f -> finished.any { it.id == f.id } }
        }
        if (finished.isNotEmpty()) {
            _seeds.update { seeds ->
                finished.map {
                    SeedItem(it.id, it.name, it.source, it.totalBytes, SeedStatus.SEEDING, 300 * KB, 0, 4)
                } + seeds
            }
            _history.update { h ->
                finished.map { HistoryItem(it.id, it.name, it.source, it.totalBytes, 1, now()) } + h
            }
            finished.forEach { writeDemoFile(it.name) }
        }
        finishedLinks.forEach { writeDemoFile(it) }
        _seeds.update { seeds ->
            seeds.map { s ->
                if (s.status != SeedStatus.SEEDING) s else {
                    val up = max(64 * KB, (s.uploadBps * (1.0 + 0.1 * sin(t / 4.0 + s.id.hashCode()))).toLong())
                    s.copy(uploadBps = up, uploadedBytes = s.uploadedBytes + (up * dt).toLong())
                }
            }
        }
    }

    private fun writeDemoFile(name: String) {
        runCatching {
            val dir = File(settings.downloadDir).apply { mkdirs() }
            File(dir, name).writeText("torust demo payload for \"$name\".\n")
        }
    }

    // ---- demo data ------------------------------------------------------------------

    private fun demoDownloads(): List<DownloadItem> = listOf(
        dl("ubuntu-26.04-desktop-amd64.iso", "custom:archive", DownloadStatus.DOWNLOADING, 0.64, 5.91 * GB, 18 * MB, 38, 121),
        dl("Big Buck Bunny (2008) 2160p", "custom:films", DownloadStatus.DOWNLOADING, 0.87, 4.23 * GB, 4 * MB, 21, 141),
        DownloadItem(
            id = DownloadItem.LINK_KEY + "blender43",
            name = "blender-4.3.2-linux-x64.tar.xz", source = "download.blender.org",
            status = DownloadStatus.DOWNLOADING, progress = 0.52, totalBytes = 312 * MB,
            downloadedBytes = 164 * MB, speedBps = (6.2 * MB).toLong(), uploadBps = 0, peers = 0, etaSeconds = 24,
            dir = defaultDir,
            http = HttpInfo(
                "https://download.blender.org/release/Blender4.3/blender-4.3.2-linux-x64.tar.xz", "download.blender.org",
                LinkOrigin.LINK, connections = 16, resumable = true, sizeKnown = true, savedPath = "$defaultDir/blender-4.3.2-linux-x64.tar.xz",
            ),
        ),
        dl("debian-13.2.0-amd64-DVD-1.iso", "custom:archive", DownloadStatus.QUEUED, 0.0, 3.98 * GB, 0, 0, null),
        dl("Night of the Living Dead (1968)", "custom:films", DownloadStatus.PAUSED, 0.31, 1.67 * GB, 0, 0, null),
        dl("archlinux-2026.12.01-x86_64.iso", "custom:archive", DownloadStatus.FAILED, 0.88, 1.21 * GB, 0, 0, null)
            .copy(error = "Disk full: 410 MB short"),
    )

    private fun dl(
        name: String, src: String, st: DownloadStatus, p: Double, total: Double, speed: Long, peers: Int, eta: Long?,
    ) = DownloadItem(
        id = hashOf(name), name = name, source = src, status = st, progress = p,
        totalBytes = total.toLong(), downloadedBytes = (total * p).toLong(),
        speedBps = speed, uploadBps = if (speed > 0) speed / 20 else 0, peers = peers, etaSeconds = eta,
    )

    private fun demoSeeds() = listOf(
        SeedItem(hashOf("Sintel (2010) 1080p"), "Sintel (2010) 1080p", "custom:films", (1.12 * GB).toLong(), SeedStatus.SEEDING, (1.1 * MB).toLong(), (1.59 * GB).toLong(), 9),
        SeedItem(hashOf("Fedora-Workstation-Live-43"), "Fedora-Workstation-Live-43", "custom:archive", (2.31 * GB).toLong(), SeedStatus.SEEDING, 820 * KB, (2.03 * GB).toLong(), 14),
        SeedItem(hashOf("Tears of Steel (2012) 4K"), "Tears of Steel (2012) 4K", "custom:films", (6.70 * GB).toLong(), SeedStatus.PAUSED, 0, (3.08 * GB).toLong(), 0),
        SeedItem(hashOf("Cosmos Laundromat (2015)"), "Cosmos Laundromat (2015)", "custom:films", (1.98 * GB).toLong(), SeedStatus.PAUSED, 0, (3.96 * GB).toLong(), 0),
    )

    private fun demoHistory(): List<HistoryItem> {
        val n = now()
        val day = 86_400_000L
        return listOf(
            HistoryItem(hashOf("Cosmos Laundromat (2015)"), "Cosmos Laundromat (2015)", "custom:films", (1.98 * GB).toLong(), 3, n - 2 * 3_600_000),
            HistoryItem(hashOf("Sintel (2010) 1080p"), "Sintel (2010) 1080p", "custom:films", (1.12 * GB).toLong(), 2, n - day - 3_600_000),
            HistoryItem(hashOf("The General (1926)"), "The General (1926)", "custom:films", (1.40 * GB).toLong(), 2, n - day - 5 * 3_600_000),
            HistoryItem(hashOf("Fedora-Workstation-Live-43"), "Fedora-Workstation-Live-43", "custom:archive", (2.31 * GB).toLong(), 1, n - 3 * day),
        )
    }

    companion object {
        const val KB = 1024L
        const val MB = 1024L * 1024
        const val GB = 1024.0 * 1024 * 1024

        val DEFAULT_TRACKERS = listOf(
            "udp://tracker.opentrackr.org:1337/announce",
            "udp://open.demonii.com:1337/announce",
            "udp://tracker.torrent.eu.org:451/announce",
        )

        /** Custom feeds (config.json "indexers") the demo pretends are set up. */
        val SOURCES = listOf(
            SourceInfo("custom:archive", "Archive feed", Category.entries.toList()),
            SourceInfo("custom:anime", "Anime feed", listOf(Category.ANIME)),
            SourceInfo("custom:games", "Games feed", listOf(Category.GAMES)),
            SourceInfo("custom:films", "Film feed", listOf(Category.MOVIES)),
            SourceInfo("custom:shows", "Shows feed", listOf(Category.TV)),
            SourceInfo("custom:toons", "Toons feed", listOf(Category.ANIME)),
            SourceInfo("custom:mirror", "Mirror feed", listOf(Category.MOVIES, Category.TV)),
        )
        private val SOURCE_LATENCY = mapOf("custom:archive" to 1L, "custom:films" to 1L, "custom:anime" to 2L, "custom:shows" to 2L, "custom:games" to 3L, "custom:toons" to 3L, "custom:mirror" to 4L)

        fun hashOf(name: String): String = sha1(name)

        private fun sha1(s: String): String =
            MessageDigest.getInstance("SHA-1").digest(s.toByteArray()).joinToString("") { "%02x".format(it) }

        fun magnetOf(hash: String, name: String) =
            "magnet:?xt=urn:btih:$hash&dn=${java.net.URLEncoder.encode(name, "UTF-8")}&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce"

        private data class Entry(
            val name: String, val size: Long, val seeders: Int, val leechers: Int,
            val ageDays: Int, val category: Category?, val sources: List<String>,
        ) {
            val hash = hashOf(name)
            fun toResult(source: String): SearchResult {
                val share = if (sources.size > 1 && source != sources.first()) 0.15 else 1.0
                return SearchResult(
                    infoHash = hash, name = name, sizeBytes = size,
                    seeders = (seeders * share).toInt(), leechers = (leechers * share).toInt(),
                    source = source, magnet = magnetOf(hash, name), category = category,
                    added = 1_797_000_000L - ageDays * 86_400L,
                )
            }
        }

        private fun gb(x: Double) = (x * GB).toLong()
        private fun mb(x: Int) = x * MB

        private val CATALOG = listOf(
            Entry("ubuntu-26.04-desktop-amd64.iso", gb(5.91), 1204, 88, 2, null, listOf("custom:archive", "custom:anime", "custom:mirror")),
            Entry("ubuntu-24.04.3-desktop-amd64.iso", gb(6.10), 896, 40, 120, null, listOf("custom:archive")),
            Entry("ubuntu-26.04-live-server-amd64.iso", gb(2.14), 311, 12, 2, null, listOf("custom:anime")),
            Entry("kubuntu-26.04-desktop-amd64.iso", gb(4.30), 140, 9, 2, null, listOf("custom:archive")),
            Entry("Free as in Freedom: The Ubuntu Story (2024)", gb(1.21), 46, 7, 365, Category.MOVIES, listOf("custom:films")),
            Entry("Linux Weekly S03E12 Ubuntu 26.04 review 1080p", mb(410), 22, 5, 6, Category.TV, listOf("custom:shows")),
            Entry("ubuntu-18.04-desktop-i386.iso", gb(1.95), 0, 0, 2900, null, listOf("custom:archive")),
            Entry("debian-13.2.0-amd64-DVD-1.iso", gb(3.98), 512, 31, 20, null, listOf("custom:archive")),
            Entry("Fedora-Workstation-Live-43", gb(2.31), 388, 22, 40, null, listOf("custom:archive")),
            Entry("archlinux-2026.12.01-x86_64.iso", gb(1.21), 640, 51, 10, null, listOf("custom:archive")),
            Entry("Sintel (2010) 1080p", gb(1.12), 284, 12, 3000, Category.MOVIES, listOf("custom:films", "custom:archive")),
            Entry("Sintel (2010) 4K", gb(4.40), 61, 5, 3000, Category.MOVIES, listOf("custom:films")),
            Entry("Big Buck Bunny (2008) 2160p", gb(4.23), 402, 19, 3100, Category.MOVIES, listOf("custom:films", "custom:archive")),
            Entry("Tears of Steel (2012) 4K", gb(6.70), 93, 8, 2800, Category.MOVIES, listOf("custom:films")),
            Entry("Elephants Dream (2006)", mb(815), 57, 3, 3400, Category.MOVIES, listOf("custom:films", "custom:mirror")),
            Entry("Cosmos Laundromat (2015)", gb(1.98), 77, 6, 2600, Category.MOVIES, listOf("custom:films")),
            Entry("Spring (2019) Blender open movie", mb(920), 66, 4, 2000, Category.MOVIES, listOf("custom:films")),
            Entry("Night of the Living Dead (1968)", gb(1.67), 133, 10, 1500, Category.MOVIES, listOf("custom:films", "custom:mirror")),
            Entry("The General (1926)", gb(1.40), 48, 2, 1200, Category.MOVIES, listOf("custom:films")),
            Entry("Nosferatu (1922) restored", gb(1.05), 71, 4, 900, Category.MOVIES, listOf("custom:films")),
            Entry("Charade (1963)", gb(1.62), 39, 3, 800, Category.MOVIES, listOf("custom:mirror")),
            Entry("The Cabinet of Dr. Caligari (1920)", mb(980), 28, 1, 1300, Category.MOVIES, listOf("custom:films")),
            Entry("Pioneer One S01E01 720p", mb(350), 18, 2, 3500, Category.TV, listOf("custom:shows")),
            Entry("0 A.D. Alpha 27 Agni", gb(2.60), 84, 9, 200, Category.GAMES, listOf("custom:archive")),
            Entry("SuperTuxKart 1.5 Linux", mb(780), 52, 3, 300, Category.GAMES, listOf("custom:archive")),
            Entry("Xonotic 0.8.6", gb(1.10), 35, 2, 700, Category.GAMES, listOf("custom:archive")),
            Entry("Pepper and Carrot Motion Comic Ep01", mb(220), 25, 1, 1500, Category.ANIME, listOf("custom:anime", "custom:toons")),
        )
    }
}
