package dev.mhdibrahimcn.torust

import android.Manifest
import android.os.Build
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.test.rule.GrantPermissionRule
import org.junit.rules.RuleChain
import org.junit.rules.TestRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.test.ext.junit.runners.AndroidJUnit4
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeFalse
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Real-engine end-to-end (needs network): live search, add the Big Buck Bunny magnet, see bytes
 * arrive, pause and resume. Skipped on demo builds (`-Ptorust.demo=true`).
 */
@RunWith(AndroidJUnit4::class)
class RustEngineE2ETest {
    private val compose = createAndroidComposeRule<MainActivity>()

    // Without it the notification prompt covers the activity on a fresh install (API 33+).
    @get:Rule
    val rules: TestRule = RuleChain
        .outerRule(
            if (Build.VERSION.SDK_INT >= 33) GrantPermissionRule.grant(Manifest.permission.POST_NOTIFICATIONS)
            else GrantPermissionRule.grant(),
        )
        .around(compose)

    private val repo get() = compose.activity.container.repository

    @Before
    fun realEngineOnly() {
        assumeFalse("real engine only", BuildConfig.USE_FAKE_REPOSITORY)
        // The emulator network may look metered; keep Wi-Fi-only from pausing the test.
        runBlocking { compose.activity.container.engineSettings.update { it.copy(wifiOnly = false) } }
    }

    @Test
    fun liveSearchReturnsResults() = runBlocking {
        val events = withTimeout(90_000) { repo.search("big buck bunny", null).toList() }
        val results = events.filterIsInstance<SearchEvent.Results>().sumOf { it.results.size }
        val done = events.filterIsInstance<SearchEvent.SourceDone>()
        println("sources: " + done.joinToString { "${it.id}=${if (it.ok) "ok" else it.error}" })
        assertTrue("finished", events.last() is SearchEvent.Finished)
        assertTrue("some source answered with results ($results)", results > 0)
    }

    @Test
    fun magnetDownloadsPausesAndResumes() = runBlocking {
        val id = "dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c"
        // Clear any earlier download / seed / history row for it.
        repeat(3) { repo.remove(id, deleteFiles = true) }
        val res = repo.add(MAGNET)
        assertTrue("added: $res", res is AddResult.Added)
        compose.onNodeWithTag("tab:downloads").performClick()

        compose.waitUntil(60_000) {
            repo.downloads.value.firstOrNull { it.id == id }?.let { it.downloadedBytes > 0 } == true ||
                repo.seeds.value.any { it.id == id }
        }
        if (repo.downloads.value.any { it.id == id && it.status == DownloadStatus.DOWNLOADING }) {
            repo.pause(id)
            compose.waitUntil(5_000) { repo.downloads.value.first { it.id == id }.status == DownloadStatus.PAUSED }
            repo.resume(id)
            compose.waitUntil(5_000) {
                repo.downloads.value.firstOrNull { it.id == id }?.status.let { it == DownloadStatus.DOWNLOADING || it == DownloadStatus.QUEUED } ||
                    repo.seeds.value.any { it.id == id }
            }
        }
        repo.remove(id, deleteFiles = true)
    }

    companion object {
        const val MAGNET = "magnet:?xt=urn:btih:dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c&dn=Big+Buck+Bunny" +
            "&tr=udp%3A%2F%2Fexplodie.org%3A6969&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce" +
            "&tr=wss%3A%2F%2Ftracker.webtorrent.dev"
    }
}
