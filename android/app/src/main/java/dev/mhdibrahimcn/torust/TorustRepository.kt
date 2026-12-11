package dev.mhdibrahimcn.torust

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.StateFlow

/**
 * The single seam between the UI and the engine. `RustTorustRepository` (UniFFI) backs the app;
 * [dev.mhdibrahimcn.torust.data.FakeTorustRepository] backs demo builds (`-Ptorust.demo=true`) and JVM tests.
 * Both
 * implement this interface. Data classes mirror `src/types.rs`.
 */
interface TorustRepository {
    val downloads: StateFlow<List<DownloadItem>>
    val seeds: StateFlow<List<SeedItem>>
    val history: StateFlow<List<HistoryItem>>
    /** False while the engine restores its queue (the lists may still be empty then). */
    val ready: StateFlow<Boolean>

    fun search(query: String, category: Category?): Flow<SearchEvent>
    suspend fun sources(): List<SourceInfo>

    /** magnet, info hash or http(s) .torrent link. content:// uris are read by the caller. */
    suspend fun add(input: String, dir: String? = null): AddResult
    suspend fun addTorrentBytes(bytes: ByteArray, name: String?): AddResult

    /**
     * Direct HTTP/HTTPS download of [url] into the download dir. Shows up in [downloads] with an id
     * starting with [DownloadItem.LINK_KEY] and [DownloadItem.http] set; pause/resume/retry/remove
     * take that id like any other row.
     */
    suspend fun addLink(url: String, fileName: String? = null, referrer: String? = null, origin: LinkOrigin = LinkOrigin.LINK): AddResult

    /**
     * Asks the server about [url] without queueing it (the Add sheet's preview): size, whether
     * pausing keeps the progress, and the name it would be saved as. Null when not supported.
     */
    suspend fun probeLink(url: String): LinkProbe? = null

    suspend fun pause(id: String)
    suspend fun resume(id: String)
    suspend fun retry(id: String)
    suspend fun remove(id: String, deleteFiles: Boolean)
    suspend fun stopSeeding(id: String)

    suspend fun settings(): Settings
    /** Throws when the engine could not apply or persist [s]. */
    suspend fun updateSettings(s: Settings)
}

/** `LinkProbe` in Rust. [error] set = the server couldn't be asked (the link may still be added). */
data class LinkProbe(val name: String, val size: Long?, val resumable: Boolean, val error: String? = null)

/** `SourceGroup` in Rust. Order = `SourceGroup::ORDER`. */
enum class Category(val label: String) {
    GAMES("Games"), MOVIES("Movies"), TV("TV"), ANIME("Anime");
}

/** `DownloadStatus` in Rust. */
enum class DownloadStatus { DOWNLOADING, QUEUED, PAUSED, COMPLETED, FAILED }

/** `SeedStatus` in Rust. */
enum class SeedStatus { SEEDING, PAUSED, MISSING }

/**
 * `QueueItem` (torrent) or `HttpDownload` (direct link) in Rust. Rows whose [id] starts with
 * [LINK_KEY] are direct HTTP downloads and carry [http]; their [source] is the host.
 */
data class DownloadItem(
    val id: String,
    val name: String,
    val source: String?,
    val status: DownloadStatus,
    /** 0.0..1.0 */
    val progress: Double,
    val totalBytes: Long,
    val downloadedBytes: Long,
    val speedBps: Long,
    val uploadBps: Long,
    val peers: Int,
    val etaSeconds: Long? = null,
    val error: String? = null,
    /** Folder the item is saved in (null = the engine's download dir). */
    val dir: String? = null,
    /** Set for direct downloads. */
    val http: HttpInfo? = null,
) {
    val isLink: Boolean get() = id.startsWith(LINK_KEY)

    /**
     * deleteFiles for removing this row. An unfinished direct download always drops its `.part`
     * and sidecar: once the row is gone nothing in the app could resume, export or delete them.
     */
    fun removeDeletes(requested: Boolean): Boolean = requested || (isLink && status != DownloadStatus.COMPLETED)

    companion object {
        const val LINK_KEY = "link:"
    }
}

/** Where a direct link came from: typed or pasted in the app, or shared from another app. */
enum class LinkOrigin(val tag: String) {
    LINK("link"), SHARED("shared");

    companion object {
        fun of(tag: String?): LinkOrigin = entries.firstOrNull { it.tag.equals(tag, ignoreCase = true) } ?: LINK
    }
}

/** The direct-download half of `HttpDownload` in Rust. */
data class HttpInfo(
    val url: String,
    /** Host without "www.". */
    val host: String,
    val origin: LinkOrigin,
    /** Connections open now (0 unless downloading). */
    val connections: Int,
    /** Server takes ranges: pausing keeps the bytes. */
    val resumable: Boolean,
    /** False until the server reported a size ([DownloadItem.totalBytes] is 0 then). */
    val sizeKnown: Boolean,
    /** The finished file, or where it lands once the name is known. */
    val savedPath: String? = null,
)

/** `SeedItem` in Rust. */
data class SeedItem(
    val id: String,
    val name: String,
    val source: String?,
    val sizeBytes: Long,
    val status: SeedStatus,
    val uploadBps: Long,
    val uploadedBytes: Long,
    val peers: Int,
    val trackerError: String? = null,
    /** Folder the item is saved in (null = the engine's download dir). */
    val dir: String? = null,
) {
    val ratio: Double get() = if (sizeBytes > 0) uploadedBytes.toDouble() / sizeBytes else 0.0
}

/** `HistoryItem` in Rust: a finished download. */
data class HistoryItem(
    val id: String,
    val name: String,
    val source: String?,
    val sizeBytes: Long,
    val files: Int? = null,
    /** unix ms */
    val completedAt: Long,
    /** Folder the item was saved in (null = the engine's download dir). */
    val dir: String? = null,
)

/** `TorrentResult` in Rust. */
data class SearchResult(
    val infoHash: String,
    val name: String,
    val sizeBytes: Long,
    val seeders: Int,
    val leechers: Int,
    val source: String,
    val magnet: String,
    val category: Category?,
    /** unix seconds */
    val added: Long? = null,
)

sealed interface SearchEvent {
    data class Results(val source: String, val results: List<SearchResult>) : SearchEvent
    data class SourceDone(val id: String, val ok: Boolean, val error: String? = null) : SearchEvent
    data object Finished : SearchEvent
}

data class SourceInfo(val id: String, val label: String, val groups: List<Category>)

data class Settings(
    val downloadDir: String,
    val maxDownloads: Int,
    /** 0 = seed until removed. */
    val seedMinutes: Int,
    val wifiOnly: Boolean,
    val trackers: List<String>,
    /** Connections per direct download, 1..32. */
    val httpConnections: Int = DEFAULT_HTTP_CONNECTIONS,
    /** Direct downloads together, bytes per second; 0 = no limit. */
    val httpSpeedLimit: Long = 0,
) {
    companion object {
        const val DEFAULT_HTTP_CONNECTIONS = 16
        const val MAX_HTTP_CONNECTIONS = 32
    }
}

sealed interface AddResult {
    data class Added(val id: String, val name: String) : AddResult
    data class Duplicate(val id: String, val name: String, val progress: Double) : AddResult
    data class Invalid(val reason: String) : AddResult
}
