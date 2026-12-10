package dev.mhdibrahimcn.torust.ui.add

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.mhdibrahimcn.torust.AddRequest
import dev.mhdibrahimcn.torust.AddResult
import dev.mhdibrahimcn.torust.DownloadItem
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
import kotlinx.coroutines.launch

const val INVALID_INPUT = "That isn't a magnet, .torrent or link"
const val LINKS_SOON = "Direct links are coming soon"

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
) {
    val parsed: ParsedInput get() = InputParser.parse(text)
    val hasFile get() = torrentBytes != null
    val isEmpty get() = text.isBlank() && !hasFile
    val knownSize: Long? get() = torrentInfo?.totalBytes
    val notEnoughSpace get() = knownSize != null && knownSize!! > freeBytes
    val isHttp get() = !hasFile && parsed.kind == InputKind.HTTP_URL
    val canSubmit get() = !isEmpty && !busy && !notEnoughSpace && !isHttp && duplicate == null
    val displayName: String?
        get() = torrentInfo?.name ?: torrentName?.removeSuffix(".torrent") ?: parsed.name

    override fun equals(other: Any?): Boolean = other is AddUiState && text == other.text &&
        torrentName == other.torrentName && torrentBytes.contentEqualsNullable(other.torrentBytes) &&
        error == other.error && busy == other.busy && duplicate == other.duplicate && dir == other.dir &&
        freeBytes == other.freeBytes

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
        )
        viewModelScope.launch {
            val dir = runCatching { downloadDir() }.getOrDefault("")
            _state.update { it.copy(dir = dir) }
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

    private fun checkDuplicate() {
        val hash = _state.value.parsed.infoHash
        val dup = hash?.let { h -> repo.downloads.value.firstOrNull { it.id == h } }
        _state.update { it.copy(duplicate = dup) }
    }

    private fun validate(): Boolean {
        val s = _state.value
        if (s.hasFile) return s.torrentInfo != null
        val err = when (s.parsed.kind) {
            InputKind.EMPTY -> null
            InputKind.INVALID -> INVALID_INPUT
            InputKind.HTTP_URL -> LINKS_SOON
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
            val res = if (s.torrentBytes != null) repo.addTorrentBytes(s.torrentBytes, s.torrentName)
            else repo.add(s.text.trim(), s.dir.ifBlank { null })
            when (res) {
                is AddResult.Added -> {
                    if (paused) repo.pause(res.id)
                    _state.update { it.copy(busy = false) }
                    _outcomes.emit(AddOutcome.Added(res.name, paused))
                }
                is AddResult.Duplicate -> _state.update {
                    it.copy(busy = false, duplicate = repo.downloads.value.firstOrNull { d -> d.id == res.id }
                        ?: DownloadItem(res.id, res.name, null, dev.mhdibrahimcn.torust.DownloadStatus.COMPLETED, res.progress, 0, 0, 0, 0, 0))
                }
                is AddResult.Invalid -> _state.update { it.copy(busy = false, error = res.reason) }
            }
        }
    }

    fun openDuplicate() {
        _state.value.duplicate?.let { _outcomes.tryEmit(AddOutcome.Open(it.id)) }
    }
}
