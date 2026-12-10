package dev.mhdibrahimcn.torust.data

data class TorrentFile(val path: String, val size: Long)
data class TorrentInfo(val name: String, val files: List<TorrentFile>) {
    val totalBytes: Long get() = files.sumOf { it.size }
}

/** Minimal bencode reader: enough to preview a .torrent's name and file list in the Add sheet. */
object TorrentMeta {
    fun parse(bytes: ByteArray): TorrentInfo? = runCatching {
        val root = Reader(bytes).value() as? Map<*, *> ?: return null
        val info = root["info"] as? Map<*, *> ?: return null
        val name = (info["name.utf-8"] ?: info["name"]).asString() ?: "torrent"
        val files = (info["files"] as? List<*>)?.mapNotNull { f ->
            val m = f as? Map<*, *> ?: return@mapNotNull null
            val path = ((m["path.utf-8"] ?: m["path"]) as? List<*>)?.mapNotNull { it.asString() }?.joinToString("/")
            val len = m["length"] as? Long
            if (path != null && len != null) TorrentFile(path, len) else null
        } ?: listOf(TorrentFile(name, info["length"] as? Long ?: 0))
        TorrentInfo(name, files)
    }.getOrNull()

    private fun Any?.asString(): String? = (this as? ByteArray)?.decodeToString()

    private class Reader(val b: ByteArray) {
        var i = 0
        fun value(): Any = when (b[i].toInt().toChar()) {
            'd' -> { i++; val m = LinkedHashMap<String, Any>(); while (b[i] != 'e'.code.toByte()) { val k = (value() as ByteArray).decodeToString(); m[k] = value() }; i++; m }
            'l' -> { i++; val l = ArrayList<Any>(); while (b[i] != 'e'.code.toByte()) l += value(); i++; l }
            'i' -> { i++; val start = i; while (b[i] != 'e'.code.toByte()) i++; val n = String(b, start, i - start).toLong(); i++; n }
            in '0'..'9' -> {
                val start = i
                while (b[i] != ':'.code.toByte()) i++
                val len = String(b, start, i - start).toInt()
                i++
                val out = b.copyOfRange(i, i + len)
                i += len
                out
            }
            else -> error("bad bencode at $i")
        }
    }
}
