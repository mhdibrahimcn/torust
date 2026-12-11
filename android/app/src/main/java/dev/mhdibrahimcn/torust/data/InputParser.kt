package dev.mhdibrahimcn.torust.data

import java.net.URI
import java.net.URLDecoder

enum class InputKind { EMPTY, MAGNET, INFO_HASH, TORRENT_URL, HTTP_URL, INVALID }

data class ParsedInput(
    val kind: InputKind,
    val infoHash: String? = null,
    val name: String? = null,
    val host: String? = null,
    val trackers: Int = 0,
)

/** Classifies what the user pasted. Mirrors the desktop app's add rules. */
object InputParser {
    private val hex40 = Regex("^[0-9a-fA-F]{40}$")
    private val base32 = Regex("^[A-Za-z2-7]{32}$")

    fun parse(raw: String): ParsedInput {
        val s = raw.trim()
        if (s.isEmpty()) return ParsedInput(InputKind.EMPTY)
        if (s.startsWith("magnet:?", ignoreCase = true)) return parseMagnet(s)
        if (hex40.matches(s) || base32.matches(s)) {
            return ParsedInput(InputKind.INFO_HASH, infoHash = s.lowercase())
        }
        if (s.startsWith("http://", true) || s.startsWith("https://", true)) {
            val uri = runCatching { URI(s.replace(" ", "%20")) }.getOrNull()
                ?: return ParsedInput(InputKind.INVALID)
            val host = uri.host ?: return ParsedInput(InputKind.INVALID)
            // Path segments are percent-encoded only: '+' is a literal plus there (not a space).
            val file = uri.rawPath.orEmpty().substringAfterLast('/').let { decode(it.replace("+", "%2B")) }
            val isTorrent = file.endsWith(".torrent", ignoreCase = true)
            return ParsedInput(
                kind = if (isTorrent) InputKind.TORRENT_URL else InputKind.HTTP_URL,
                name = file.removeSuffix(".torrent").ifBlank { null },
                host = host.removePrefix("www."),
            )
        }
        return ParsedInput(InputKind.INVALID)
    }

    private fun parseMagnet(s: String): ParsedInput {
        val params = s.substringAfter('?').split('&').mapNotNull {
            val k = it.substringBefore('=', "")
            if (k.isEmpty()) null else k.lowercase() to decode(it.substringAfter('='))
        }
        val xt = params.firstOrNull { it.first == "xt" && it.second.startsWith("urn:btih:", true) }
            ?.second?.substring(9)
        if (xt == null || !(hex40.matches(xt) || base32.matches(xt))) return ParsedInput(InputKind.INVALID)
        return ParsedInput(
            kind = InputKind.MAGNET,
            infoHash = xt.lowercase(),
            name = params.firstOrNull { it.first == "dn" }?.second,
            trackers = params.count { it.first == "tr" },
        )
    }

    private fun decode(s: String): String = runCatching { URLDecoder.decode(s, "UTF-8") }.getOrDefault(s)

    /**
     * Finds a magnet or URL inside shared text ("Check this out: magnet:?xt=...", Chrome's
     * "Page title\nhttps://..."). Sentence punctuation around a link is dropped.
     */
    fun extractLink(text: String): String? {
        val tokens = text.split(Regex("\\s+")).map { trimLinkEnd(it.trimStart('(', '<', '"', '\'', '[')) }
        return tokens.firstOrNull { it.startsWith("magnet:?", true) }
            ?: tokens.firstOrNull { it.startsWith("http://", true) || it.startsWith("https://", true) }
            ?: text.trim().takeIf { parse(it).kind == InputKind.INFO_HASH }
    }

    private val TRAILING = charArrayOf('.', ',', ';', ':', '!', '?', '>', '"', '\'')

    /** Drops sentence punctuation after a link; a ')' or ']' only when the link has no '(' / '[' for it. */
    private fun trimLinkEnd(token: String): String {
        var s = token
        while (s.isNotEmpty()) {
            val c = s.last()
            val unmatched = when (c) {
                ')' -> s.count { it == '(' } < s.count { it == ')' }
                ']' -> s.count { it == '[' } < s.count { it == ']' }
                else -> c in TRAILING
            }
            if (!unmatched) return s
            s = s.dropLast(1)
        }
        return s
    }

    /** The link without its #fragment, for duplicate checks. */
    fun sameLink(a: String, b: String): Boolean = a.trim().substringBefore('#') == b.trim().substringBefore('#')
}
