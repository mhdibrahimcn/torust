package dev.mhdibrahimcn.torust.ui

import java.util.Locale
import kotlin.math.roundToInt

/** Human formatting shared by rows, sheets and the notification. Decimal-ish binary units like the desktop app. */
object Fmt {
    private const val K = 1024.0

    /** Precision scales with size: "218 GB", "41.2 GB", "1.98 GB". */
    fun bytes(b: Long): String {
        val v = b.toDouble()
        return when {
            v >= K * K * K * K -> scaled(v / (K * K * K * K), "TB")
            v >= K * K * K -> scaled(v / (K * K * K), "GB")
            v >= K * K -> "${(v / (K * K)).roundToInt()} MB"
            v >= K -> "${(v / K).roundToInt()} KB"
            else -> "$b B"
        }
    }

    private fun scaled(g: Double, unit: String): String = when {
        g >= 100 -> "${g.roundToInt()} $unit"
        g >= 10 -> "%.1f $unit".format(Locale.US, g)
        else -> "%.2f $unit".format(Locale.US, g)
    }

    /** Fixed 2 decimals for GB/TB so "x of y" progress text keeps its width. */
    private fun bytesFixed(b: Long): String {
        val v = b.toDouble()
        return when {
            v >= K * K * K * K -> "%.2f TB".format(Locale.US, v / (K * K * K * K))
            v >= K * K * K -> "%.2f GB".format(Locale.US, v / (K * K * K))
            else -> bytes(b)
        }
    }

    /** "3.78 of 5.91 GB" — shares the larger unit. */
    fun bytesOf(done: Long, total: Long): String {
        val t = bytesFixed(total)
        val unit = t.substringAfter(' ')
        val div = when (unit) {
            "TB" -> K * K * K * K
            "GB" -> K * K * K
            "MB" -> K * K
            "KB" -> K
            else -> 1.0
        }
        val d = done / div
        val ds = if (unit == "GB" || unit == "TB") "%.2f".format(Locale.US, d) else d.roundToInt().toString()
        return "$ds of $t"
    }

    /** Rate split into number and unit, e.g. ("18", "MB/s"). */
    fun rateParts(bps: Long): Pair<String, String> {
        val v = bps.toDouble()
        return when {
            v >= K * K * 10 -> "${(v / (K * K)).roundToInt()}" to "MB/s"
            v >= K * K -> "%.1f".format(Locale.US, v / (K * K)) to "MB/s"
            v >= K -> "${(v / K).roundToInt()}" to "KB/s"
            else -> "$bps" to "B/s"
        }
    }

    fun rate(bps: Long): String = rateParts(bps).let { "${it.first} ${it.second}" }

    fun eta(seconds: Long?): String {
        if (seconds == null || seconds < 0) return ""
        return when {
            seconds < 60 -> "${seconds}s"
            seconds < 3600 -> "${seconds / 60}m ${seconds % 60}s"
            seconds < 86_400 -> "${seconds / 3600}h ${(seconds % 3600) / 60}m"
            else -> "${seconds / 86_400}d ${(seconds % 86_400) / 3600}h"
        }
    }

    fun etaShort(seconds: Long?): String {
        if (seconds == null || seconds < 0) return ""
        return when {
            seconds < 60 -> "${seconds}s left"
            seconds < 3600 -> "${seconds / 60}m left"
            else -> "${seconds / 3600}h ${(seconds % 3600) / 60}m left"
        }
    }

    /** Age from unix seconds: "2d", "4mo", "1y". */
    fun age(unixSeconds: Long?, nowSeconds: Long): String {
        if (unixSeconds == null) return ""
        val d = (nowSeconds - unixSeconds).coerceAtLeast(0) / 86_400
        return when {
            d < 1 -> "today"
            d < 30 -> "${d}d"
            d < 365 -> "${d / 30}mo"
            else -> "${d / 365}y"
        }
    }

    fun percent(p: Double): String = "${(p * 100).toInt().coerceIn(0, 100)}%"

    fun count(n: Int): String = "%,d".format(Locale.US, n)

    fun ratio(r: Double): String = "%.2f".format(Locale.US, r)
}
