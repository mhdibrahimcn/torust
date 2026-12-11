package dev.mhdibrahimcn.torust

import android.Manifest
import android.content.ContentUris
import android.content.Intent
import android.os.Build
import android.os.SystemClock
import android.provider.MediaStore
import android.util.Log
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.rule.GrantPermissionRule
import dev.mhdibrahimcn.torust.service.Exporter
import java.io.File
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeFalse
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.rules.TestRule
import org.junit.runner.RunWith

/**
 * Direct HTTP downloads on the real Rust engine (needs network; skipped on demo builds):
 * a 100 MB file over several connections, pause (bytes kept), resume, finish, size check,
 * Export to Downloads; and an http(s) link shared from another app opening the Add sheet.
 *
 * The URL can be overridden: `-e httpUrl https://... -e httpSize <bytes>`.
 */
@RunWith(AndroidJUnit4::class)
class HttpDownloadE2ETest {
    private val compose = createAndroidComposeRule<MainActivity>()

    @get:Rule
    val rules: TestRule = RuleChain
        .outerRule(
            if (Build.VERSION.SDK_INT >= 33) GrantPermissionRule.grant(Manifest.permission.POST_NOTIFICATIONS)
            else GrantPermissionRule.grant(),
        )
        .around(compose)

    private val repo get() = compose.activity.container.repository
    private val args get() = InstrumentationRegistry.getArguments()
    private val url get() = args.getString("httpUrl") ?: URL
    private val size get() = args.getString("httpSize")?.toLong() ?: SIZE

    @Before
    fun realEngineOnly() {
        assumeFalse("real engine only", BuildConfig.USE_FAKE_REPOSITORY)
        // The emulator network may look metered; keep Wi-Fi-only from pausing the test.
        runBlocking { compose.activity.container.engineSettings.update { it.copy(wifiOnly = false, httpConnections = 16) } }
    }

    private fun row(id: String) = repo.downloads.value.firstOrNull { it.id == id }

    private fun log(msg: String) {
        Log.i(TAG, msg)
        println("$TAG: $msg")
    }

    @Test
    fun downloadsInSegmentsPausesResumesFinishesAndExports() = runBlocking {
        repo.downloads.value.filter { it.http?.url == url }.forEach { repo.remove(it.id, deleteFiles = true) }
        // The Add sheet's probe: size, ranges and the server's name, nothing queued.
        val probe = repo.probeLink(url)
        log("probe: $probe")
        assertEquals(LinkProbe(url.substringAfterLast('/'), size, true, null), probe)
        assertTrue(repo.downloads.value.none { it.http?.url == url })
        val res = repo.addLink(url)
        assertTrue("added: $res", res is AddResult.Added)
        val id = (res as AddResult.Added).id
        assertTrue(id.startsWith(DownloadItem.LINK_KEY))
        compose.onNodeWithTag("tab:downloads").performClick()

        // Several connections, real bytes.
        var maxConns = 0
        var peak = 0L
        val t0 = SystemClock.elapsedRealtime()
        compose.waitUntil(180_000) {
            val d = row(id) ?: return@waitUntil false
            maxConns = maxOf(maxConns, d.http?.connections ?: 0)
            peak = maxOf(peak, d.speedBps)
            d.downloadedBytes > 12L * MB && maxConns > 1
        }
        compose.onNodeWithTag("download:${row(id)!!.name}").assertExists()
        val d1 = row(id)!!
        log("running: ${d1.downloadedBytes} B after ${(SystemClock.elapsedRealtime() - t0) / 1000}s, ${d1.http?.connections} conn (max $maxConns), ${d1.speedBps} B/s, size known ${d1.http?.sizeKnown}")
        assertEquals(DownloadStatus.DOWNLOADING, d1.status)
        assertEquals(size, d1.totalBytes)
        assertTrue("several connections: $maxConns", maxConns > 1)

        // Pause keeps the bytes.
        repo.pause(id)
        compose.waitUntil(10_000) { row(id)?.status == DownloadStatus.PAUSED }
        SystemClock.sleep(2_000)
        val kept = row(id)!!.downloadedBytes
        SystemClock.sleep(2_000)
        val p = row(id)!!
        log("paused: kept $kept B, resumable ${p.http?.resumable}, conn ${p.http?.connections}")
        assertEquals("no progress while paused", kept, p.downloadedBytes)
        assertTrue("resumable", p.http!!.resumable)
        assertEquals(0, p.http!!.connections)

        // Resume continues from there.
        repo.resume(id)
        compose.waitUntil(30_000) { row(id)?.let { it.status == DownloadStatus.DOWNLOADING && it.downloadedBytes > 0 } == true }
        val back = row(id)!!.downloadedBytes
        log("resumed at $back B (kept $kept B)")
        assertTrue("resumed from the kept bytes ($back vs $kept)", back >= kept * 9 / 10)

        compose.waitUntil(30 * 60_000L) {
            val d = row(id) ?: return@waitUntil false
            maxConns = maxOf(maxConns, d.http?.connections ?: 0)
            peak = maxOf(peak, d.speedBps)
            d.status == DownloadStatus.COMPLETED || d.status == DownloadStatus.FAILED
        }
        val done = row(id)!!
        val secs = (SystemClock.elapsedRealtime() - t0) / 1000.0
        log("finished: ${done.status} ${done.error ?: ""} in ${"%.1f".format(secs)}s incl. pause, avg ${(size / secs / MB).let { "%.2f".format(it) }} MB/s, peak ${peak / 1024} KB/s, max $maxConns conn")
        assertEquals(done.error, DownloadStatus.COMPLETED, done.status)
        val file = File(done.http!!.savedPath!!)
        assertEquals(size, file.length())

        // Export to Downloads/torust through MediaStore.
        val ctx = compose.activity
        deleteExported(file.name)
        assertEquals(1, Exporter.exportToDownloads(ctx, file.parent!!, file.name))
        val exported = exportedSize(file.name)
        log("exported ${file.name}: $exported B")
        assertEquals(size, exported)
        if (args.getString("keep") == null) {
            deleteExported(file.name)
            repo.remove(id, deleteFiles = true)
        }
    }

    @Test
    fun sharedLinkOpensTheAddSheet() = runBlocking {
        val shared = "Speed test file\n$url"
        repo.downloads.value.filter { it.http?.url == url }.forEach { repo.remove(it.id, deleteFiles = true) }
        // What Chrome's share sheet delivers to the running (singleTask) activity.
        val send = Intent(Intent.ACTION_SEND).setClassName(compose.activity, MainActivity::class.java.name)
            .setType("text/plain").putExtra(Intent.EXTRA_TEXT, shared)
        val launch = compose.activity.intent
        compose.runOnUiThread { InstrumentationRegistry.getInstrumentation().callActivityOnNewIntent(compose.activity, send) }
        compose.waitUntil(10_000) { compose.onAllNodesWithTag("linkPreview", useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("linkPreview", useUnmergedTree = true).assertTextContains("Direct download · 16 connections")
        compose.waitUntil(15_000) { compose.onAllNodesWithText("Resumable", useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty() }
        compose.onAllNodesWithText("100 MB", useUnmergedTree = true).fetchSemanticsNodes().let { assertTrue("size shown", it.isNotEmpty()) }
        compose.onNodeWithTag("addPaused").performClick()
        compose.waitUntil(10_000) { repo.downloads.value.any { it.http?.url == url } }
        val d = repo.downloads.value.first { it.http?.url == url }
        log("shared: ${d.name} ${d.status} origin ${d.http?.origin}")
        assertEquals(LinkOrigin.SHARED, d.http!!.origin)
        assertEquals(DownloadStatus.PAUSED, d.status)
        repo.remove(d.id, deleteFiles = true)
        // MainActivity consumes a handled intent (setIntent); ActivityScenario finds its activity
        // by the launch intent, so hand that back for the teardown.
        compose.runOnUiThread { compose.activity.intent = launch }
    }

    private fun deleteExported(name: String) {
        if (Build.VERSION.SDK_INT < 29) return
        val r = InstrumentationRegistry.getInstrumentation().targetContext.contentResolver
        r.query(MediaStore.Downloads.EXTERNAL_CONTENT_URI, arrayOf(MediaStore.Downloads._ID), "${MediaStore.Downloads.DISPLAY_NAME} LIKE ?", arrayOf(name.substringBeforeLast('.') + "%"), null)?.use { c ->
            while (c.moveToNext()) r.delete(ContentUris.withAppendedId(MediaStore.Downloads.EXTERNAL_CONTENT_URI, c.getLong(0)), null, null)
        }
    }

    private fun exportedSize(name: String): Long {
        val r = InstrumentationRegistry.getInstrumentation().targetContext.contentResolver
        return r.query(
            MediaStore.Downloads.EXTERNAL_CONTENT_URI, arrayOf(MediaStore.Downloads.SIZE, MediaStore.Downloads.RELATIVE_PATH),
            "${MediaStore.Downloads.DISPLAY_NAME} = ?", arrayOf(name), null,
        )?.use { c ->
            if (c.moveToFirst()) {
                log("exported to ${c.getString(1)}")
                c.getLong(0)
            } else -1L
        } ?: -1L
    }

    companion object {
        const val TAG = "torust-e2e"
        const val MB = 1024L * 1024
        const val URL = "https://ash-speed.hetzner.com/100MB.bin"
        const val SIZE = 100L * MB
    }
}
