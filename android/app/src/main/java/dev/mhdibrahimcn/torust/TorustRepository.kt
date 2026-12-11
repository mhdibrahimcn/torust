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

    suspend fun pause(id: String)
    suspend fun resume(id: String)
    suspend fun retry(id: String)
    suspend fun remove(id: String, deleteFiles: Boolean)
    suspend fun stopSeeding(id: String)

    suspend fun settings(): Settings
    /** Throws when the engine could not apply or persist [s]. */
    suspend fun updateSettings(s: Settings)
}

/** `SourceGroup` in Rust. Order = `SourceGroup::ORDER`. */
enum class Category(val label: String) {
    GAMES("Games"), MOVIES("Movies"), TV("TV"), ANIME("Anime");
}

/** `DownloadStatus` in Rust. */
enum class DownloadStatus { DOWNLOADING, QUEUED, PAUSED, COMPLETED, FAILED }

/** `SeedStatus` in Rust. */
enum class SeedStatus { SEEDING, PAUSED, MISSING }

/** `QueueItem` in Rust. Rows whose [id] starts with [LINK_KEY] are direct HTTP downloads. */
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
) {
    val isLink: Boolean get() = id.startsWith(LINK_KEY)

    companion object {
        const val LINK_KEY = "link:"
    }
}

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
)

sealed interface AddResult {
    data class Added(val id: String, val name: String) : AddResult
    data class Duplicate(val id: String, val name: String, val progress: Double) : AddResult
    data class Invalid(val reason: String) : AddResult
}
