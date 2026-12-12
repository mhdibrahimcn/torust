package dev.mhdibrahimcn.torust

import dev.mhdibrahimcn.torust.data.InputKind
import dev.mhdibrahimcn.torust.data.InputParser
import dev.mhdibrahimcn.torust.data.RuleReason
import dev.mhdibrahimcn.torust.data.TorrentMeta
import dev.mhdibrahimcn.torust.service.NotificationText
import dev.mhdibrahimcn.torust.ui.Fmt
import dev.mhdibrahimcn.torust.ui.downloads.bytesText
import dev.mhdibrahimcn.torust.ui.downloads.connText
import dev.mhdibrahimcn.torust.ui.downloads.describe
import dev.mhdibrahimcn.torust.ui.downloads.linkTag
import dev.mhdibrahimcn.torust.ui.downloads.originTag
import dev.mhdibrahimcn.torust.ui.detail.averageRate
import dev.mhdibrahimcn.torust.service.openRefusal
import dev.mhdibrahimcn.torust.data.RateSampler
import dev.mhdibrahimcn.torust.ui.downloads.metadataPending
import dev.mhdibrahimcn.torust.ui.downloads.sizeUnknown
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Builds a .torrent for tests. */
object Bencode {
    fun encode(v: Any): ByteArray = when (v) {
        is String -> "${v.toByteArray().size}:$v".toByteArray()
        is Int -> "i${v}e".toByteArray()
        is Long -> "i${v}e".toByteArray()
        is List<*> -> "l".toByteArray() + v.fold(ByteArray(0)) { acc, x -> acc + encode(x!!) } + "e".toByteArray()
        is Map<*, *> -> "d".toByteArray() + v.entries.sortedBy { it.key as String }
            .fold(ByteArray(0)) { acc, e -> acc + encode(e.key as String) + encode(e.value!!) } + "e".toByteArray()
        else -> error("unsupported $v")
    }

    fun sintel(): ByteArray = encode(
        mapOf(
            "announce" to "udp://tracker.opentrackr.org:1337/announce",
            "info" to mapOf(
                "name" to "Sintel",
                "piece length" to 262144,
                "files" to listOf(
                    mapOf("length" to 1_202_590_842L, "path" to listOf("Sintel.2010.1080p.mkv")),
                    mapOf("length" to 49_152, "path" to listOf("Sintel.en.srt")),
                    mapOf("length" to 319_488, "path" to listOf("poster.jpg")),
                ),
            ),
        ),
    )
}

class InputParserTest {
    @Test
    fun classifiesInputs() {
        val m = InputParser.parse("magnet:?xt=urn:btih:88ADA5A7${"0".repeat(32)}&dn=Sintel&tr=udp%3A%2F%2Fa&tr=udp%3A%2F%2Fb")
        assertEquals(InputKind.MAGNET, m.kind)
        assertEquals("88ada5a7" + "0".repeat(32), m.infoHash)
        assertEquals("Sintel", m.name)
        assertEquals(2, m.trackers)
        assertEquals(InputKind.INFO_HASH, InputParser.parse("a".repeat(40)).kind)
        assertEquals(InputKind.TORRENT_URL, InputParser.parse("https://releases.ubuntu.com/26.04/ubuntu.iso.torrent").kind)
        assertEquals(InputKind.HTTP_URL, InputParser.parse("https://download.blender.org/x.tar.xz").kind)
        assertEquals(InputKind.INVALID, InputParser.parse("not a magnet").kind)
        assertEquals(InputKind.INVALID, InputParser.parse("magnet:?dn=nohash").kind)
        assertEquals(InputKind.EMPTY, InputParser.parse("  ").kind)
    }

    @Test
    fun extractsLinkFromSharedText() {
        val shared = "Grab this: magnet:?xt=urn:btih:${"c".repeat(40)} enjoy"
        assertEquals("magnet:?xt=urn:btih:${"c".repeat(40)}", InputParser.extractLink(shared))
        assertNull(InputParser.extractLink("just words"))
        // Chrome shares "title\nurl"; other apps wrap links in sentences.
        assertEquals("https://ash-speed.hetzner.com/100MB.bin", InputParser.extractLink("Hetzner speed test\nhttps://ash-speed.hetzner.com/100MB.bin"))
        assertEquals("https://x.org/a.iso", InputParser.extractLink("get it (https://x.org/a.iso)."))
        assertEquals("https://en.wikipedia.org/wiki/Foo_(bar)", InputParser.extractLink("see https://en.wikipedia.org/wiki/Foo_(bar)"))
        assertEquals("https://en.wikipedia.org/wiki/Foo_(bar)", InputParser.extractLink("(https://en.wikipedia.org/wiki/Foo_(bar)),"))
        assertTrue(InputParser.sameLink("https://x.org/a.iso#sha256=ab", " https://x.org/a.iso"))
        val p = InputParser.parse("https://www.example.com/dl/My%20File.iso?token=1")
        assertEquals(InputKind.HTTP_URL, p.kind)
        assertEquals("My File.iso", p.name)
        assertEquals("example.com", p.host)
        // '+' in a path is a plus, and a path is decoded once.
        assertEquals("c++-guide.pdf", InputParser.parse("https://x.org/c++-guide.pdf").name)
        assertEquals("a+b.pdf", InputParser.parse("https://x.org/a%2Bb.pdf").name)
        assertEquals("50%20off.pdf", InputParser.parse("https://x.org/50%2520off.pdf").name)
    }
}

class TorrentMetaTest {
    @Test
    fun readsNameAndFiles() {
        val info = TorrentMeta.parse(Bencode.sintel())!!
        assertEquals("Sintel", info.name)
        assertEquals(3, info.files.size)
        assertEquals(1_202_590_842L + 49_152 + 319_488, info.totalBytes)
        assertNull(TorrentMeta.parse("garbage".toByteArray()))
    }
}

class FormatAndNotificationTest {
    @Test
    fun formats() {
        assertEquals("3.78 of 5.91 GB", Fmt.bytesOf((3.78 * 1024 * 1024 * 1024).toLong(), (5.91 * 1024 * 1024 * 1024).toLong()))
        val gb = 1024.0 * 1024 * 1024
        assertEquals("218 GB", Fmt.bytes((218.0 * gb).toLong()))
        assertEquals("41.2 GB", Fmt.bytes((41.2 * gb).toLong()))
        assertEquals("1.98 GB", Fmt.bytes((1.98 * gb).toLong()))
        assertEquals("12.00 of 218.00 GB", Fmt.bytesOf((12.0 * gb).toLong(), (218.0 * gb).toLong()))
        assertEquals("18" to "MB/s", Fmt.rateParts(18L * 1024 * 1024))
        assertEquals("6.2" to "MB/s", Fmt.rateParts((6.2 * 1024 * 1024).toLong()))
        assertEquals("2m 1s", Fmt.eta(121))
        assertEquals("64%", Fmt.percent(0.64))
        assertEquals("1,204", Fmt.count(1204))
    }

    @Test
    fun notificationText() {
        val d = listOf(
            DownloadItem("a", "ubuntu-26.04-desktop-amd64.iso", "custom:archive", DownloadStatus.DOWNLOADING, 0.5, 1000, 500, 100, 10, 5, 5),
            DownloadItem("b", "Sintel", "custom:films", DownloadStatus.DOWNLOADING, 0.9, 1000, 900, 100, 10, 5, 1),
        )
        val c = NotificationText.ongoing(d, emptyList(), null)
        assertEquals("2 downloading · 70%", c.title)
        assertEquals("ubuntu-26.04-desktop-amd64.iso and 1 more", c.expandedTitle)
        assertTrue(c.downloading)
        val paused = NotificationText.ongoing(d, emptyList(), RuleReason.METERED)
        assertEquals("Paused: waiting for Wi-Fi", paused.text)
        val seeding = NotificationText.ongoing(emptyList(), listOf(SeedItem("s", "Sintel", null, 10, SeedStatus.SEEDING, 2048, 5, 3)), null)
        assertEquals("Seeding 1", seeding.title)
    }

    private fun link(status: DownloadStatus, total: Long, done: Long, conns: Int, sizeKnown: Boolean = total > 0, origin: LinkOrigin = LinkOrigin.LINK) = DownloadItem(
        DownloadItem.LINK_KEY + "abc", "100MB.bin", "ash-speed.hetzner.com", status, if (total > 0) done.toDouble() / total else 0.0,
        total, done, 1000, 0, 0, 3,
        http = HttpInfo("https://ash-speed.hetzner.com/100MB.bin", "ash-speed.hetzner.com", origin, conns, resumable = true, sizeKnown = sizeKnown),
    )

    @Test
    fun notificationCoversDirectDownloads() {
        val torrent = DownloadItem("a", "Sintel", "custom:films", DownloadStatus.DOWNLOADING, 0.5, 1000, 500, 100, 10, 5, 5)
        // Unknown size: counts toward speed and connections, not the percentage.
        val c = NotificationText.ongoing(listOf(torrent, link(DownloadStatus.DOWNLOADING, 0, 4000, 16)), emptyList(), null)
        assertEquals("2 downloading · 50%", c.title)
        assertTrue(c.text, c.text.startsWith("↓ ") && c.text.contains(" · ↑ "))
        assertFalse(c.text, c.text.contains("conn"))
        assertEquals(0.5, c.progress!!, 1e-9)
        val known = NotificationText.ongoing(listOf(link(DownloadStatus.DOWNLOADING, 1000, 250, 8)), emptyList(), null)
        assertEquals("1 downloading · 25%", known.title)
        // Links only: no meaningless "↑ 0 B/s".
        assertFalse(known.text, known.text.contains("↑"))
        assertEquals(listOf(DownloadItem.LINK_KEY + "abc"), NotificationText.finishedLinks(listOf(torrent, link(DownloadStatus.COMPLETED, 10, 10, 0))))
        assertTrue(NotificationText.finishedLinks(listOf(link(DownloadStatus.PAUSED, 10, 5, 0))).isEmpty())
    }

    @Test
    fun directDownloadRowTexts() {
        val running = link(DownloadStatus.DOWNLOADING, 100L * 1024 * 1024, 42L * 1024 * 1024, 16)
        assertEquals("16 conn", running.connText())
        assertEquals("Link", running.linkTag)
        assertEquals("42/100 MB", running.bytesText())
        assertFalse(running.metadataPending)
        val probing = link(DownloadStatus.DOWNLOADING, 0, 3L * 1024 * 1024, 0, origin = LinkOrigin.SHARED)
        assertTrue(probing.sizeUnknown)
        assertEquals("3 MB", probing.bytesText())
        assertEquals("0 conn", probing.connText())
        assertEquals("connecting", probing.copy(downloadedBytes = 0).connText())
        // Rows always say what it is; where it came from shows in the sheets only.
        assertEquals("Link", probing.linkTag)
        assertEquals("Shared", probing.originTag)
        assertEquals("Link", running.originTag)
        assertTrue(probing.describe().contains("3 MB") && probing.describe().contains("0 conn"))
        assertNull(DownloadItem("t", "x", null, DownloadStatus.QUEUED, 0.0, 1, 0, 0, 0, 0).linkTag)
        assertEquals(LinkOrigin.SHARED, LinkOrigin.of("Shared"))
        assertEquals(LinkOrigin.LINK, LinkOrigin.of(null))
    }

    @Test
    fun removingUnfinishedLinkDropsPartialData() {
        val paused = link(DownloadStatus.PAUSED, 100, 60, 0)
        assertTrue("unfinished link: the .part goes too", paused.removeDeletes(false))
        assertTrue(link(DownloadStatus.FAILED, 100, 60, 0).removeDeletes(false))
        assertTrue(link(DownloadStatus.QUEUED, 0, 0, 0).removeDeletes(false))
        assertFalse("finished file stays unless asked", link(DownloadStatus.COMPLETED, 100, 100, 0).removeDeletes(false))
        assertTrue(link(DownloadStatus.COMPLETED, 100, 100, 0).removeDeletes(true))
        val torrent = DownloadItem("a", "Sintel", "custom:films", DownloadStatus.PAUSED, 0.5, 1000, 500, 0, 0, 0)
        assertFalse("torrents keep their pieces", torrent.removeDeletes(false))
    }

    @Test
    fun apkOpenIsRefusedWithAHint() {
        assertNotNull(openRefusal("app-release.apk"))
        assertNotNull(openRefusal("Thing.APK"))
        assertNull(openRefusal("report.pdf"))
        assertNull(openRefusal("noext"))
    }

    @Test
    fun averageRateIgnoresIdleSamples() {
        assertNull(averageRate(emptyList()))
        assertNull(averageRate(listOf(RateSampler.Sample(0, 0))))
        assertEquals(200L, averageRate(listOf(RateSampler.Sample(100, 0), RateSampler.Sample(0, 0), RateSampler.Sample(300, 5))))
    }
}
