package dev.mhdibrahimcn.torust

import android.app.Application
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.captureScreenRoboImage
import dev.mhdibrahimcn.torust.data.AppPrefs
import dev.mhdibrahimcn.torust.data.FakeTorustRepository
import dev.mhdibrahimcn.torust.data.FixedDeviceConditions
import dev.mhdibrahimcn.torust.data.InMemoryStore
import dev.mhdibrahimcn.torust.ui.Tab
import dev.mhdibrahimcn.torust.ui.TorustAppUi
import dev.mhdibrahimcn.torust.ui.theme.TorustTheme
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Roborazzi screenshots of every main screen, rendered with the demo repository (frozen). */
@OptIn(ExperimentalRoborazziApi::class)
@RunWith(AndroidJUnit4::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [36], qualifiers = "w412dp-h915dp-xxhdpi", application = Application::class)
class ScreenshotTest {
    companion object {
        const val LAND = "w915dp-h412dp-land-xxhdpi"
        const val NARROW = "w360dp-h800dp-xxhdpi"
    }

    @get:Rule
    val rule = createComposeRule()

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val app: Application = ApplicationProvider.getApplicationContext()
    private val repo = FakeTorustRepository(
        scope, InMemoryStore(), defaultDir = "/storage/emulated/0/Android/data/dev.mhdibrahimcn.torust/files/Download/torust", simulate = false, searchDelayMs = 0,
    )
    private val container = AppContainer(app, repo, AppPrefs(InMemoryStore()), FixedDeviceConditions(), scope, freeBytesOverride = { 218L * 1024 * 1024 * 1024 }).also {
        it.sampler.prefillDemo()
    }

    @After
    fun tearDown() = scope.cancel()

    private fun show(tab: Tab = Tab.SEARCH) {
        rule.setContent { TorustTheme { TorustAppUi(container, startTab = tab) } }
        rule.waitForIdle()
    }

    private fun shot(name: String) {
        rule.waitForIdle()
        captureScreenRoboImage("screenshots/$name.png")
    }

    private fun waitForTag(tag: String) = rule.waitUntil(10_000) {
        rule.onAllNodesWithTag(tag, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()
    }

    @Test
    fun search_selection() {
        show()
        rule.onNodeWithTag("searchField").performTextInput("ubuntu")
        rule.onNodeWithTag("searchField").performImeAction()
        waitForTag("result:ubuntu-24.04.3-desktop-amd64.iso")
        rule.onNodeWithTag("result:ubuntu-26.04-desktop-amd64.iso").performTouchInput { longClick() }
        rule.onNodeWithTag("result:ubuntu-24.04.3-desktop-amd64.iso").performClick()
        waitForTag("batchBar")
        shot("01_search")
    }

    @Test
    fun search_idle() {
        show()
        shot("01b_search_idle")
    }

    @Test
    fun search_no_results() {
        show()
        rule.onNodeWithTag("searchField").performTextInput("sintel 8k")
        rule.onNodeWithTag("searchField").performImeAction()
        rule.waitForIdle()
        shot("01c_search_no_results")
    }

    @Test
    fun downloads() {
        show(Tab.DOWNLOADS)
        shot("02_downloads")
    }

    @Test
    fun downloads_empty() {
        runBlocking { repo.downloads.value.forEach { repo.remove(it.id, false) } }
        show(Tab.DOWNLOADS)
        shot("02b_downloads_empty")
    }

    @Test
    fun detail_sheet() {
        show(Tab.DOWNLOADS)
        rule.onNodeWithTag("download:ubuntu-26.04-desktop-amd64.iso").performClick()
        waitForTag("speedCard")
        shot("03_detail_sheet")
    }

    @Test
    fun add_sheet() {
        show(Tab.DOWNLOADS)
        container.addRequests.value = AddRequest(torrentName = "Sintel.torrent", torrentBytes = Bencode.sintel())
        waitForTag("addSheet")
        shot("04_add_sheet")
    }

    @Test
    fun add_sheet_invalid() {
        show(Tab.DOWNLOADS)
        container.addRequests.value = AddRequest(text = "not a magnet")
        waitForTag("addDownload")
        rule.onNodeWithTag("addDownload").performClick()
        shot("04b_add_sheet_invalid")
    }

    private fun openLinkSheet() {
        show(Tab.DOWNLOADS)
        container.addRequests.value = AddRequest(text = "https://ash-speed.hetzner.com/100MB.bin", origin = LinkOrigin.SHARED)
        waitForTag("linkCard")
        rule.waitUntil(10_000) { rule.onAllNodesWithText("Resumable").fetchSemanticsNodes().isNotEmpty() }
    }

    @Test
    fun add_sheet_link() {
        openLinkSheet()
        shot("04c_add_sheet_link")
    }

    @Test
    @Config(qualifiers = LAND)
    fun add_sheet_link_land() {
        openLinkSheet()
        shot("04d_add_sheet_link_land")
    }

    private fun openBlender() {
        show(Tab.DOWNLOADS)
        rule.onNodeWithTag("download:blender-4.3.2-linux-x64.tar.xz").performClick()
        waitForTag("httpDetail")
    }

    @Test
    fun http_detail_sheet() {
        openBlender()
        shot("03b_http_detail_sheet")
    }

    @Test
    @Config(qualifiers = LAND)
    fun http_detail_sheet_land() {
        openBlender()
        shot("03c_http_detail_sheet_land")
    }

    @Test
    fun http_detail_done() {
        repeat(80) { repo.tick(1.0) }
        openBlender()
        shot("03e_http_detail_done")
    }

    /** A server without Content-Length, 123.4 MB in. */
    private fun openSizeUnknown() {
        val url = "https://cdn.example.org/live/stream-capture.ts"
        repo.put(
            DownloadItem(
                DownloadItem.LINK_KEY + "nolength", "stream-capture.ts", "cdn.example.org", DownloadStatus.DOWNLOADING, 0.0,
                0, (123.4 * 1024 * 1024).toLong(), (2.1 * 1024 * 1024).toLong(), 0, 0,
                http = HttpInfo(url, "cdn.example.org", LinkOrigin.LINK, 8, resumable = false, sizeKnown = false),
            ),
        )
        show(Tab.DOWNLOADS)
        rule.onNodeWithTag("download:stream-capture.ts").performClick()
        waitForTag("httpSoFar")
    }

    @Test
    @Config(qualifiers = NARROW)
    fun http_detail_size_unknown_w360() {
        openSizeUnknown()
        shot("03d_http_detail_size_unknown_w360")
    }

    @Test
    @Config(qualifiers = LAND)
    fun http_detail_size_unknown_land() {
        openSizeUnknown()
        shot("03f_http_detail_size_unknown_land")
    }

    @Test
    @Config(qualifiers = LAND)
    fun downloads_land() {
        show(Tab.DOWNLOADS)
        shot("02c_downloads_land")
    }

    @Test
    @Config(qualifiers = NARROW)
    fun downloads_w360() {
        show(Tab.DOWNLOADS)
        shot("02d_downloads_w360")
    }

    @Test
    fun downloads_with_done_link() {
        repeat(80) { repo.tick(1.0) }
        show(Tab.DOWNLOADS)
        shot("02e_downloads_done_link")
    }

    @Test
    @Config(qualifiers = "w412dp-h1400dp-xxhdpi")
    fun settings_direct_downloads() {
        show()
        rule.onAllNodesWithContentDescription("Settings").onFirst().performClick()
        waitForTag("httpConnections")
        rule.onNodeWithText("Direct link speed").performScrollTo()
        shot("06b_settings_direct_downloads")
    }

    @Test
    fun seeding() {
        show(Tab.SEEDING)
        shot("05_seeding")
    }

    @Test
    fun settings() {
        show()
        rule.onAllNodesWithContentDescription("Settings").onFirst().performClick()
        waitForTag("wifiOnly")
        shot("06_settings")
    }

    @Test
    fun history() {
        show(Tab.HISTORY)
        shot("07_history")
    }
}
