package dev.mhdibrahimcn.torust

import android.Manifest
import android.os.Build
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performTextClearance
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeRight
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.rule.GrantPermissionRule
import dev.mhdibrahimcn.torust.data.FakeTorustRepository
import dev.mhdibrahimcn.torust.data.SharedPrefsStore
import dev.mhdibrahimcn.torust.ui.add.INVALID_INPUT
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.rules.TestRule
import org.junit.runner.RunWith

@OptIn(ExperimentalTestApi::class)
@RunWith(AndroidJUnit4::class)
class TorustUiTest {
    private val compose = createAndroidComposeRule<MainActivity>()

    @get:Rule
    val rules: TestRule = RuleChain
        .outerRule(
            if (Build.VERSION.SDK_INT >= 33) GrantPermissionRule.grant(Manifest.permission.POST_NOTIFICATIONS)
            else GrantPermissionRule.grant(),
        )
        .around(compose)

    private val container get() = compose.activity.container

    @Before
    fun noNetworkRules() {
        // These tests script the demo data: run them on a `-Ptorust.demo=true` build.
        org.junit.Assume.assumeTrue("demo build only", BuildConfig.USE_FAKE_REPOSITORY)
        // The emulator's network may count as metered; keep Wi-Fi-only from pausing the demo.
        runBlocking { container.engineSettings.update { it.copy(wifiOnly = false) } }
        container.rules.resumeAnyway()
    }

    private fun waitForTag(tag: String, timeout: Long = 15_000) = compose.waitUntil(timeout) {
        compose.onAllNodesWithTag(tag, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()
    }

    private fun tab(route: String) {
        compose.onNodeWithTag("tab:$route").performClick()
        compose.waitForIdle()
    }

    @Test
    fun searchMarkTwoThenBatchDownload() {
        tab("search")
        compose.onNodeWithTag("searchField").performTextInput("ubuntu")
        compose.onNodeWithTag("searchField").performImeAction()
        waitForTag("result:kubuntu-26.04-desktop-amd64.iso")
        compose.onNodeWithTag("result:kubuntu-26.04-desktop-amd64.iso").performTouchInput { longClick() }
        compose.onNodeWithTag("result:ubuntu-26.04-live-server-amd64.iso").performClick()
        waitForTag("batchBar")
        compose.onNodeWithText("2 selected").assertExists()
        compose.onNodeWithTag("batchDownload").performClick()
        compose.waitUntil(10_000) {
            val names = container.repository.downloads.value.map { it.name }
            "kubuntu-26.04-desktop-amd64.iso" in names && "ubuntu-26.04-live-server-amd64.iso" in names
        }
        tab("downloads")
        waitForTag("download:kubuntu-26.04-desktop-amd64.iso")
    }

    @Test
    fun addMagnetSheetValidates() {
        tab("downloads")
        compose.onNodeWithTag("fabAdd").performClick()
        waitForTag("addInput")
        compose.onNodeWithTag("addInput").performTextInput("not a magnet")
        compose.onNodeWithTag("addDownload").performClick()
        compose.onNodeWithTag("addHelper").assertTextEquals(INVALID_INPUT)

        compose.onNodeWithTag("addInput").performTextClearance()
        compose.onNodeWithTag("addInput").performTextInput("magnet:?xt=urn:btih:${"d".repeat(40)}&dn=Pioneer+One+S01E01")
        compose.waitForIdle()
        compose.onNode(hasText(INVALID_INPUT)).assertDoesNotExist()
        compose.onNodeWithTag("addDownload").performClick()
        compose.waitUntil(10_000) { container.repository.downloads.value.any { it.id == "d".repeat(40) } }
        waitForTag("download:Pioneer One S01E01")
    }

    @Test
    fun swipeRightPausesThenResumes() {
        tab("downloads")
        val name = "Big Buck Bunny (2008) 2160p"
        val tag = "download:$name"
        waitForTag(tag)
        fun status() = container.repository.downloads.value.first { it.name == name }.status
        if (status() == DownloadStatus.PAUSED) runBlocking { container.repository.resume(container.repository.downloads.value.first { it.name == name }.id) }

        compose.onNodeWithTag(tag).performTouchInput { swipeRight(durationMillis = 400) }
        compose.waitUntil(10_000) { status() == DownloadStatus.PAUSED }
        compose.waitUntil(5_000) {
            compose.onAllNodesWithTag(tag).fetchSemanticsNodes().any { n ->
                (if (n.config.contains(androidx.compose.ui.semantics.SemanticsProperties.ContentDescription)) n.config[androidx.compose.ui.semantics.SemanticsProperties.ContentDescription] else emptyList<String>()).any { it.contains("Paused") }
            }
        }

        compose.onNodeWithTag(tag).performTouchInput { swipeRight(durationMillis = 400) }
        compose.waitUntil(10_000) { status() != DownloadStatus.PAUSED }
    }

    @Test
    fun settingsPersistAcrossRecreate() {
        tab("search")
        compose.onAllNodesWithContentDescription("Settings").onFirst().performClick()
        waitForTag("wifiOnly")
        compose.onNodeWithTag("wifiOnly").assertIsOff() // @Before turned it off
        compose.onNodeWithTag("wifiOnly").performClick()
        compose.onNodeWithTag("wifiOnly").assertIsOn()
        val before = runBlocking { container.engineSettings.current().maxDownloads }
        compose.onNodeWithContentDescription("Increase").performClick()
        compose.waitUntil(5_000) { runBlocking { container.engineSettings.current().maxDownloads } == before + 1 }

        compose.activityRule.scenario.recreate()
        compose.waitForIdle()
        waitForTag("wifiOnly")
        compose.onNodeWithTag("wifiOnly").assertIsOn()
        compose.onNodeWithContentDescription("Value ${before + 1}").assertExists()

        // And it is on disk, not just in memory.
        val ctx = InstrumentationRegistry.getInstrumentation().targetContext
        val reread = FakeTorustRepository(CoroutineScope(Dispatchers.Default), SharedPrefsStore(ctx, "engine"), simulate = false)
        val s = runBlocking { reread.settings() }
        assertEquals(before + 1, s.maxDownloads)
        assertEquals(true, s.wifiOnly)

        // Leave the box as we found it for the other tests.
        runBlocking { container.engineSettings.update { it.copy(wifiOnly = false, maxDownloads = before) } }
    }
}
