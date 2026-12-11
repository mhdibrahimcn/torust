package dev.mhdibrahimcn.torust.ui.add

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.mhdibrahimcn.torust.AddRequest
import dev.mhdibrahimcn.torust.AddResult
import dev.mhdibrahimcn.torust.DownloadItem
import dev.mhdibrahimcn.torust.DownloadStatus
import dev.mhdibrahimcn.torust.LinkOrigin
import dev.mhdibrahimcn.torust.LinkProbe
import dev.mhdibrahimcn.torust.Settings
import dev.mhdibrahimcn.torust.TorustRepository
import dev.mhdibrahimcn.torust.data.InputKind
import dev.mhdibrahimcn.torust.data.InputParser
import dev.mhdibrahimcn.torust.data.ParsedInput
import dev.mhdibrahimcn.torust.data.TorrentInfo
import dev.mhdibrahimcn.torust.data.TorrentMeta
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

private const val PROBE_DEBOUNCE_MS = 350L

const val INVALID_INPUT = "That isn't a magnet, .torrent or link"

data class AddUiState(
    val text: String = "",
    val torrentName: String? = null,
    val torrentBytes: ByteArray? = null,
    val torrentInfo: TorrentInfo? = null,
    val error: String? = null,
    val busy: Boolean = false,
    val duplicate: DownloadItem? = null,
    val dir: String = "",
    val freeBytes: Long = Long.MAX_VALUE,
    /** Tags a direct download: typed / pasted (LINK) or shared from another app (SHARED). */
    val origin: LinkOrigin = LinkOrigin.LINK,
    /** Connections a direct download will use (Settings > Direct downloads). */
    val connections: Int = Settings.DEFAULT_HTTP_CONNECTIONS,
    /** What the server said about the link ([probeFor] = the text it was asked for). */
    val probe: LinkProbe? = null,
    val probeFor: String? = null,
) {
    val parsed: ParsedInput get() = InputParser.parse(text)
    val hasFile get() = torrentBytes != null
    val isEmpty get() = text.isBlank() && !hasFile
    /** The probe of the link as typed now (a stale one is ignored). */
    val linkProbe: LinkProbe? get() = probe?.takeIf { isHttp && probeFor == text.trim() }
    val probing: Boolean get() = isHttp && linkProbe == null
    val knownSize: Long? get() = torrentInfo?.totalBytes ?: linkProbe?.size
    val notEnoughSpace get() = knownSize != null && knownSize!! > freeBytes
    val isHttp get() = !hasFile && parsed.kind == InputKind.HTTP_URL
    val canSubmit get() = !isEmpty && !busy && !notEnoughSpace && duplicate == null
    /** The file name a direct download starts with (the server may still name it). */
    val linkFileName: String? get() = if (isHttp) parsed.name else null
    /** Preview title: the server's name once probed, else the link's last segment, else the host. */
    val linkTitle: String get() = linkProbe?.takeIf { it.error == null }?.name?.ifBlank { null } ?: linkFileName ?: parsed.host ?: "Download"
    val displayName: String?
        get() = torrentInfo?.name ?: torrentName?.removeSuffix(".torrent") ?: parsed.name

    override fun equals(other: Any?): Boolean = other is AddUiState && text == other.text &&
        torrentName == other.torrentName && torrentBytes.contentEqualsNullable(other.torrentBytes) &&
        error == other.error && busy == other.busy && duplicate == other.duplicate && dir == other.dir &&
        freeBytes == other.freeBytes && origin == other.origin && connections == other.connections &&
        probe == other.probe && probeFor == other.probeFor

    override fun hashCode(): Int = text.hashCode() * 31 + (torrentName?.hashCode() ?: 0)
}

private fun ByteArray?.contentEqualsNullable(o: ByteArray?) = if (this == null) o == null else o != null && contentEquals(o)

sealed interface AddOutcome {
    data class Added(val name: String, val paused: Boolean) : AddOutcome
    data class Open(val id: String) : AddOutcome
}

class AddViewModel(
    private val repo: TorustRepository,
    private val freeBytes: () -> Long = { Long.MAX_VALUE },
    private val downloadDir: suspend () -> String = { repo.settings().downloadDir },
    private val httpConnections: suspend () -> Int = { repo.settings().httpConnections },
) : ViewModel() {
    private val _state = MutableStateFlow(AddUiState())
    val state: StateFlow<AddUiState> = _state.asStateFlow()
    private val _outcomes = MutableSharedFlow<AddOutcome>(extraBufferCapacity = 4)
    val outcomes: SharedFlow<AddOutcome> = _outcomes.asSharedFlow()

    fun open(request: AddRequest?) {
        _state.value = AddUiState(
            text = request?.text.orEmpty(),
            torrentName = request?.torrentName,
            torrentBytes = request?.torrentBytes,
            torrentInfo = request?.torrentBytes?.let(TorrentMeta::parse),
            freeBytes = freeBytes(),
            origin = request?.origin ?: LinkOrigin.LINK,
        )
        viewModelScope.launch {
            val dir = runCatching { downloadDir() }.getOrDefault("")
            val conns = runCatching { httpConnections() }.getOrDefault(Settings.DEFAULT_HTTP_CONNECTIONS)
            _state.update { it.copy(dir = dir, connections = conns) }
        }
        checkDuplicate()
    }

    fun setText(text: String) {
        _state.update { it.copy(text = text, error = null, torrentBytes = null, torrentName = null, torrentInfo = null) }
        checkDuplicate()
    }

    /** Paste validates immediately (typing waits for submit so a half-typed magnet isn't red). */
    fun paste(text: String) {
        setText(text.trim())
        validate()
    }

    fun setTorrentFile(name: String?, bytes: ByteArray) {
        val info = TorrentMeta.parse(bytes)
        _state.update {
            it.copy(
                text = "", torrentName = name, torrentBytes = bytes, torrentInfo = info,
                error = if (info == null) "That file isn't a .torrent" else null,
            )
        }
    }

    private var probeJob: Job? = null

    /** Asks the server about a direct link (debounced while typing); the card shows size + resumability. */
    private fun probeLink() {
        val s = _state.value
        val url = s.text.trim()
        if (!s.isHttp || (s.probeFor == url && s.probe != null)) return
        probeJob?.cancel()
        probeJob = viewModelScope.launch {
            delay(PROBE_DEBOUNCE_MS)
            val p = try {
                repo.probeLink(url)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                null
            } ?: LinkProbe("", null, false, "not checked")
            _state.update { if (it.text.trim() == url) it.copy(probe = p, probeFor = url) else it }
        }
    }

    private fun checkDuplicate() {
        probeLink()
        val s = _state.value
        val hash = s.parsed.infoHash
        val dup = if (s.isHttp) {
            // The same link still waiting / running / paused. A finished or failed one may be fetched again.
            repo.downloads.value.firstOrNull { d ->
                d.http != null && InputParser.sameLink(d.http.url, s.text) &&
                    d.status != DownloadStatus.COMPLETED && d.status != DownloadStatus.FAILED
            }
        } else {
            hash?.let { h -> repo.downloads.value.firstOrNull { it.id == h } }
        }
        _state.update { it.copy(duplicate = dup) }
    }

    private fun validate(): Boolean {
        val s = _state.value
        if (s.hasFile) return s.torrentInfo != null
        val err = when (s.parsed.kind) {
            InputKind.EMPTY -> null
            InputKind.INVALID -> INVALID_INPUT
            else -> null
        }
        _state.update { it.copy(error = err) }
        return err == null && s.parsed.kind != InputKind.EMPTY
    }

    fun submit(paused: Boolean) {
        if (!validate() || !_state.value.canSubmit) return
        val s = _state.value
        _state.update { it.copy(busy = true) }
        viewModelScope.launch {
            val res = when {
                s.torrentBytes != null -> repo.addTorrentBytes(s.torrentBytes, s.torrentName)
                // No name of our own: the engine picks Content-Disposition, the final redirect URL
                // and the MIME type. linkFileName only labels the preview.
                s.isHttp -> repo.addLink(s.text.trim(), fileName = null, origin = s.origin)
                else -> repo.add(s.text.trim(), s.dir.ifBlank { null })
            }
            when (res) {
                is AddResult.Added -> {
                    if (paused) repo.pause(res.id)
                    _state.update { it.copy(busy = false) }
                    _outcomes.emit(AddOutcome.Added(res.name, paused))
                }
                is AddResult.Duplicate -> _state.update {
                    it.copy(busy = false, duplicate = repo.downloads.value.firstOrNull { d -> d.id == res.id }
                        ?: DownloadItem(res.id, res.name, null, DownloadStatus.COMPLETED, res.progress, 0, 0, 0, 0, 0))
                }
                is AddResult.Invalid -> _state.update { it.copy(busy = false, error = res.reason) }
            }
        }
    }

    fun openDuplicate() {
        _state.value.duplicate?.let { _outcomes.tryEmit(AddOutcome.Open(it.id)) }
    }
}
