package dev.mhdibrahimcn.torust

import dev.mhdibrahimcn.torust.data.AppPrefs
import dev.mhdibrahimcn.torust.data.EngineSettings
import dev.mhdibrahimcn.torust.data.FakeTorustRepository
import dev.mhdibrahimcn.torust.data.FixedDeviceConditions
import dev.mhdibrahimcn.torust.data.InMemoryStore
import dev.mhdibrahimcn.torust.data.RuleReason
import dev.mhdibrahimcn.torust.data.TransferRules
import dev.mhdibrahimcn.torust.ui.add.AddOutcome
import dev.mhdibrahimcn.torust.ui.add.AddViewModel
import dev.mhdibrahimcn.torust.ui.add.INVALID_INPUT
import dev.mhdibrahimcn.torust.ui.downloads.DownloadFilter
import dev.mhdibrahimcn.torust.ui.downloads.DownloadsViewModel
import dev.mhdibrahimcn.torust.ui.downloads.SeedingViewModel
import dev.mhdibrahimcn.torust.ui.search.SearchMessage
import dev.mhdibrahimcn.torust.ui.search.SearchViewModel
import dev.mhdibrahimcn.torust.ui.search.SourceStatus
import dev.mhdibrahimcn.torust.ui.settings.HistoryRow
import dev.mhdibrahimcn.torust.ui.settings.HistoryViewModel
import dev.mhdibrahimcn.torust.ui.settings.SettingsViewModel
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** Passes everything to [inner] and records the arguments of addLink / remove. */
class RecordingRepo(private val inner: TorustRepository) : TorustRepository by inner {
    val addLinkNames = mutableListOf<String?>()
    val removes = mutableListOf<Pair<String, Boolean>>()
    override suspend fun addLink(url: String, fileName: String?, referrer: String?, origin: LinkOrigin): AddResult {
        addLinkNames += fileName
        return inner.addLink(url, fileName, referrer, origin)
    }
    override suspend fun remove(id: String, deleteFiles: Boolean) {
        removes += id to deleteFiles
        inner.remove(id, deleteFiles)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
abstract class VmTest {
    protected val dispatcher = StandardTestDispatcher()
    protected lateinit var repoScope: CoroutineScope
    protected lateinit var store: InMemoryStore
    protected lateinit var repo: FakeTorustRepository
    protected lateinit var prefs: AppPrefs

    @Before
    fun setUp() {
        Dispatchers.setMain(dispatcher)
        repoScope = CoroutineScope(SupervisorJob() + dispatcher)
        store = InMemoryStore()
        repo = FakeTorustRepository(repoScope, store, defaultDir = java.io.File("build/test-files").absolutePath, simulate = false, searchDelayMs = 10)
        prefs = AppPrefs(InMemoryStore())
    }

    @After
    fun tearDown() {
        repoScope.cancel()
        Dispatchers.resetMain()
    }

    protected fun test(block: suspend TestScope.() -> Unit) = runTest(dispatcher) { block() }
}

@OptIn(ExperimentalCoroutinesApi::class)
class SearchViewModelTest : VmTest() {
    @Test
    fun mergesDuplicatesSortsBySeedersAndKeepsOfflineChipVisible() = test {
        val vm = SearchViewModel(repo, prefs) { 200L * 1024 * 1024 * 1024 }
        advanceUntilIdle()
        vm.onQueryChange("ubuntu")
        vm.submit()
        advanceUntilIdle()
        val s = vm.state.value
        assertFalse(s.loading)
        val top = s.results.first()
        assertEquals("ubuntu-26.04-desktop-amd64.iso", top.primary.name)
        assertEquals(3, top.sources.size) // Archive feed +2
        assertEquals(1, s.results.count { it.primary.name == top.primary.name })
        assertEquals(0, s.results.last().primary.seeders) // zero seeders sink
        assertTrue(s.results.dropLast(1).zipWithNext().all { (a, b) -> a.primary.seeders >= b.primary.seeders })
        val fit = s.sources.indexOfFirst { it.id == "custom:games" }
        assertEquals(SourceStatus.FAILED, s.sources[fit].status)
        assertEquals(2, fit) // right after the first two chips
        assertEquals("ubuntu", prefs.value.recentSearches.first().query)
    }

    @Test
    fun restoresQueryCategoryAndResultsFromSavedState() = test {
        val handle = androidx.lifecycle.SavedStateHandle()
        val first = SearchViewModel(repo, prefs, saved = handle)
        advanceUntilIdle()
        first.onQueryChange("ubuntu")
        first.submit()
        advanceUntilIdle()
        val key = first.state.value.results.first().key
        first.toggleSelect(key)
        advanceUntilIdle()
        // Process death: a new ViewModel gets the same saved state and re-runs the search.
        val restored = SearchViewModel(repo, prefs, saved = androidx.lifecycle.SavedStateHandle(handle.keys().associateWith { handle.get<Any?>(it) }))
        advanceUntilIdle()
        val s = restored.state.value
        assertEquals("ubuntu", s.query)
        assertEquals("ubuntu", s.submitted)
        assertTrue(s.results.isNotEmpty())
        assertEquals(setOf(key), s.selected)
    }

    @Test
    fun markTwoAndBatchDownload() = test {
        val vm = SearchViewModel(repo, prefs) { Long.MAX_VALUE }
        val messages = mutableListOf<SearchMessage>()
        val job = launch { vm.messages.collect { messages += it } }
        advanceUntilIdle()
        vm.submit("ubuntu")
        advanceUntilIdle()
        val picks = vm.state.value.results.filter { it.primary.name.startsWith("kubuntu") || it.primary.name.contains("live-server") }
        picks.forEach { vm.toggleSelect(it.key) }
        assertEquals(2, vm.state.value.selected.size)
        vm.downloadSelected()
        advanceUntilIdle()
        assertTrue(vm.state.value.selected.isEmpty())
        val names = repo.downloads.value.map { it.name }
        assertTrue(names.contains("kubuntu-26.04-desktop-amd64.iso"))
        assertTrue(names.contains("ubuntu-26.04-live-server-amd64.iso"))
        assertEquals(SearchMessage.Added(2), messages.last())
        job.cancel()
    }

    @Test
    fun notEnoughSpaceBlocksBatch() = test {
        val vm = SearchViewModel(repo, prefs) { 1024L }
        advanceUntilIdle()
        vm.submit("ubuntu")
        advanceUntilIdle()
        vm.toggleSelect(vm.state.value.results.first().key)
        assertTrue(vm.state.value.notEnoughSpace)
        val before = repo.downloads.value.size
        vm.downloadSelected()
        advanceUntilIdle()
        assertEquals(before, repo.downloads.value.size)
    }

    @Test
    fun magnetInSearchFieldOpensAddSheet() = test {
        val vm = SearchViewModel(repo, prefs)
        val messages = mutableListOf<SearchMessage>()
        val job = launch { vm.messages.collect { messages += it } }
        advanceUntilIdle()
        vm.onQueryChange("magnet:?xt=urn:btih:" + "a".repeat(40))
        assertTrue(vm.state.value.isLink)
        vm.submit()
        advanceUntilIdle()
        assertTrue(messages.single() is SearchMessage.OpenAdd)
        job.cancel()
    }

    @Test
    fun noResultsAndRetrySource() = test {
        val vm = SearchViewModel(repo, prefs)
        advanceUntilIdle()
        vm.submit("sintel 8k")
        advanceUntilIdle()
        assertTrue(vm.state.value.finished)
        assertTrue(vm.state.value.results.isEmpty())
        assertEquals(listOf("custom:games"), vm.state.value.failedSources.map { it.id })
        vm.retrySource("custom:games")
        advanceUntilIdle()
        assertEquals(SourceStatus.FAILED, vm.state.value.sources.first { it.id == "custom:games" }.status)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class DownloadsViewModelTest : VmTest() {
    @Test
    fun ordersActiveQueuedPausedFailedAndCounts() = test {
        val vm = DownloadsViewModel(repo)
        advanceUntilIdle()
        val s = vm.state.value
        assertEquals(6, s.count(DownloadFilter.ALL))
        assertEquals(3, s.activeCount)
        assertEquals(listOf(DownloadStatus.DOWNLOADING, DownloadStatus.DOWNLOADING, DownloadStatus.DOWNLOADING, DownloadStatus.QUEUED, DownloadStatus.PAUSED, DownloadStatus.FAILED), s.items.map { it.status })
        assertEquals(4, s.badge)
        vm.setFilter(DownloadFilter.PAUSED)
        advanceUntilIdle()
        assertEquals(listOf("Night of the Living Dead (1968)"), vm.state.value.items.map { it.name })
    }

    @Test
    fun pauseAndResumeToggle() = test {
        val vm = DownloadsViewModel(repo)
        advanceUntilIdle()
        val id = repo.downloads.value.first { it.name.startsWith("Big Buck") }.id
        vm.togglePause(id)
        advanceUntilIdle()
        assertEquals(DownloadStatus.PAUSED, repo.downloads.value.first { it.id == id }.status)
        vm.togglePause(id)
        advanceUntilIdle()
        assertEquals(DownloadStatus.DOWNLOADING, repo.downloads.value.first { it.id == id }.status)
    }

    @Test
    fun removeHidesThenUndoOrCommit() = test {
        val vm = DownloadsViewModel(repo)
        advanceUntilIdle()
        val id = repo.downloads.value.first { it.status == DownloadStatus.QUEUED }.id
        vm.remove(id)
        advanceUntilIdle()
        assertTrue(vm.state.value.all.none { it.id == id })
        assertTrue(repo.downloads.value.any { it.id == id })
        vm.undoRemove(id)
        advanceUntilIdle()
        assertTrue(vm.state.value.all.any { it.id == id })
        vm.remove(id)
        vm.commitRemove(id)
        advanceUntilIdle()
        assertTrue(repo.downloads.value.none { it.id == id })
    }

    @Test
    fun retryFailed() = test {
        val vm = DownloadsViewModel(repo)
        advanceUntilIdle()
        val id = repo.downloads.value.first { it.status == DownloadStatus.FAILED }.id
        vm.retry(id)
        advanceUntilIdle()
        val d = repo.downloads.value.first { it.id == id }
        assertEquals(DownloadStatus.DOWNLOADING, d.status)
        assertNull(d.error)
    }

    @Test
    fun simulationCompletesIntoSeedingAndHistory() = test {
        val name = "Big Buck Bunny (2008) 2160p"
        repeat(200) { repo.tick(1.0) }
        assertTrue(repo.downloads.value.none { it.name == name })
        assertTrue(repo.seeds.value.any { it.name == name })
        assertTrue(repo.history.value.any { it.name == name })
    }

    @Test
    fun directDownloadFinishesInTheList() = test {
        val name = "blender-4.3.2-linux-x64.tar.xz"
        repeat(80) { repo.tick(1.0) }
        val d = repo.downloads.value.single { it.name == name }
        assertEquals(DownloadStatus.COMPLETED, d.status)
        assertEquals(0, d.http!!.connections)
        assertTrue(repo.seeds.value.none { it.name == name } && repo.history.value.none { it.name == name })
        // Done rows rank last and don't count toward the badge.
        val vm = DownloadsViewModel(repo)
        advanceUntilIdle()
        assertEquals(d.id, vm.state.value.items.last().id)
        assertTrue(vm.state.value.all.none { it.id == d.id && it.status == DownloadStatus.DOWNLOADING })
    }

    @Test
    fun directDownloadPausesAndResumesBySwipe() = test {
        val vm = DownloadsViewModel(repo)
        advanceUntilIdle()
        val link = repo.downloads.value.first { it.isLink }
        assertEquals(16, link.http!!.connections)
        vm.togglePause(link.id)
        advanceUntilIdle()
        val paused = repo.downloads.value.first { it.id == link.id }
        assertEquals(DownloadStatus.PAUSED, paused.status)
        assertEquals(0, paused.http!!.connections)
        assertEquals(link.downloadedBytes, paused.downloadedBytes)
        vm.togglePause(link.id)
        advanceUntilIdle()
        assertEquals(DownloadStatus.DOWNLOADING, repo.downloads.value.first { it.id == link.id }.status)
        vm.remove(link.id)
        vm.commitRemove(link.id, deleteFiles = true)
        advanceUntilIdle()
        assertTrue(repo.downloads.value.none { it.id == link.id })
    }

    @Test
    fun swipeRemovingUnfinishedLinkDeletesItsPartialData() = test {
        val rec = RecordingRepo(repo)
        val vm = DownloadsViewModel(rec)
        advanceUntilIdle()
        val link = repo.downloads.value.first { it.isLink }
        val torrent = repo.downloads.value.first { !it.isLink && it.status == DownloadStatus.PAUSED }
        vm.togglePause(link.id)
        advanceUntilIdle()
        vm.remove(link.id)
        vm.commitRemove(link.id)
        vm.remove(torrent.id)
        vm.commitRemove(torrent.id)
        advanceUntilIdle()
        assertEquals(listOf(link.id to true, torrent.id to false), rec.removes)
    }

    @Test
    fun finishedLinksHaveADoneSegment() = test {
        val vm = DownloadsViewModel(repo)
        advanceUntilIdle()
        assertEquals(0, vm.state.value.doneCount)
        repeat(80) { repo.tick(1.0) }
        advanceUntilIdle()
        val s = vm.state.value
        assertEquals(1, s.doneCount)
        vm.setFilter(DownloadFilter.DONE)
        advanceUntilIdle()
        assertEquals(listOf("blender-4.3.2-linux-x64.tar.xz"), vm.state.value.items.map { it.name })
        assertFalse(DownloadFilter.DONE.always)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class SeedingAndHistoryViewModelTest : VmTest() {
    @Test
    fun seedingTotalsAndGoal() = test {
        val vm = SeedingViewModel(repo, prefs)
        advanceUntilIdle()
        val s = vm.state.value
        assertEquals(4, s.items.size)
        assertEquals(2, s.seedingCount)
        assertTrue(s.isDone(s.items.first { it.name.startsWith("Cosmos") }))
        assertTrue(s.overallRatio > 0.8 && s.overallRatio < 1.2)
    }

    @Test
    fun historyGroupsAndClear() = test {
        val vm = HistoryViewModel(repo, prefs)
        advanceUntilIdle()
        val groups = vm.groups.value
        assertTrue(groups.first().label in setOf("Today", "Yesterday"))
        assertTrue(groups.flatMap { it.rows }.any { it is HistoryRow.Search })
        vm.clear()
        advanceUntilIdle()
        assertTrue(vm.groups.value.isEmpty())
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class AddViewModelTest : VmTest() {
    @Test
    fun invalidInputShowsError() = test {
        val vm = AddViewModel(repo)
        vm.open(null)
        advanceUntilIdle()
        assertFalse(vm.state.value.canSubmit)
        vm.setText("not a magnet")
        assertNull(vm.state.value.error) // no red while typing
        vm.submit(paused = false)
        advanceUntilIdle()
        assertEquals(INVALID_INPUT, vm.state.value.error)
    }

    @Test
    fun directHttpLinkAddsAsLinkDownload() = test {
        val vm = AddViewModel(repo)
        val outcomes = mutableListOf<AddOutcome>()
        val job = launch { vm.outcomes.collect { outcomes += it } }
        vm.open(null)
        advanceUntilIdle()
        vm.paste("https://ash-speed.hetzner.com/100MB.bin")
        val s = vm.state.value
        assertNull(s.error)
        assertTrue(s.isHttp && s.canSubmit)
        assertEquals("100MB.bin", s.linkFileName)
        assertEquals(16, s.connections)
        assertEquals(LinkOrigin.LINK, s.origin)
        vm.submit(paused = false)
        advanceUntilIdle()
        assertEquals(AddOutcome.Added("100MB.bin", false), outcomes.single())
        val d = repo.downloads.value.first { it.name == "100MB.bin" }
        assertTrue(d.isLink)
        assertEquals("ash-speed.hetzner.com", d.http!!.host)
        assertEquals(LinkOrigin.LINK, d.http!!.origin)
        // Three downloads already run (max 3): it waits its turn like a torrent would.
        assertEquals(DownloadStatus.QUEUED, d.status)
        job.cancel()
    }

    @Test
    fun linkIsAddedWithoutANameSoTheServerNamesIt() = test {
        val rec = RecordingRepo(repo)
        val vm = AddViewModel(rec)
        vm.open(null)
        advanceUntilIdle()
        vm.paste("https://example.com/download.php?id=42")
        advanceUntilIdle()
        assertEquals("download.php", vm.state.value.linkFileName)
        vm.submit(paused = false)
        advanceUntilIdle()
        assertEquals(listOf<String?>(null), rec.addLinkNames)
    }

    @Test
    fun linkPreviewShowsProbedSizeAndBlocksWhenItDoesNotFit() = test {
        val vm = AddViewModel(repo, freeBytes = { 50L * 1024 * 1024 })
        vm.open(null)
        advanceUntilIdle()
        vm.paste("https://ash-speed.hetzner.com/100MB.bin")
        assertTrue("probing first", vm.state.value.probing)
        advanceUntilIdle()
        val s = vm.state.value
        assertEquals(100L * 1024 * 1024, s.linkProbe?.size)
        assertTrue(s.linkProbe!!.resumable)
        assertTrue(s.notEnoughSpace)
        assertFalse(s.canSubmit)
        // A different link drops the old probe at once.
        vm.setText("https://ash-speed.hetzner.com/10MB.bin")
        assertNull(vm.state.value.linkProbe)
        assertFalse(vm.state.value.notEnoughSpace)
        advanceUntilIdle()
        assertEquals(10L * 1024 * 1024, vm.state.value.linkProbe?.size)
        assertTrue(vm.state.value.canSubmit)
    }

    @Test
    fun sharedLinkIsTaggedAndDuplicateDetected() = test {
        val url = "https://proof.ovh.net/files/100Mb.dat"
        val vm = AddViewModel(repo)
        vm.open(dev.mhdibrahimcn.torust.AddRequest(text = url, origin = LinkOrigin.SHARED))
        advanceUntilIdle()
        vm.submit(paused = true)
        advanceUntilIdle()
        val d = repo.downloads.value.first { it.http?.url == url }
        assertEquals(LinkOrigin.SHARED, d.http!!.origin)
        assertEquals(DownloadStatus.PAUSED, d.status)
        // Same link again (even with a #fragment): already in Downloads.
        vm.open(dev.mhdibrahimcn.torust.AddRequest(text = "$url#x"))
        advanceUntilIdle()
        assertEquals(d.id, vm.state.value.duplicate?.id)
        assertFalse(vm.state.value.canSubmit)
    }

    @Test
    fun connectionsFromSettingsShowInPreview() = test {
        repo.updateSettings(repo.settings().copy(httpConnections = 8))
        val vm = AddViewModel(repo)
        vm.open(dev.mhdibrahimcn.torust.AddRequest(text = "https://example.com/"))
        advanceUntilIdle()
        assertEquals(8, vm.state.value.connections)
        assertNull("no file name in the link", vm.state.value.linkFileName)
    }

    @Test
    fun validMagnetAddsPaused() = test {
        val vm = AddViewModel(repo)
        val outcomes = mutableListOf<AddOutcome>()
        val job = launch { vm.outcomes.collect { outcomes += it } }
        vm.open(dev.mhdibrahimcn.torust.AddRequest(text = "magnet:?xt=urn:btih:${"b".repeat(40)}&dn=Pioneer+One+S01E01"))
        advanceUntilIdle()
        assertTrue(vm.state.value.canSubmit)
        vm.submit(paused = true)
        advanceUntilIdle()
        assertEquals(AddOutcome.Added("Pioneer One S01E01", true), outcomes.single())
        assertEquals(DownloadStatus.PAUSED, repo.downloads.value.first { it.id == "b".repeat(40) }.status)
        job.cancel()
    }

    @Test
    fun duplicateIsDetected() = test {
        val vm = AddViewModel(repo)
        val existing = repo.downloads.value.first { it.name.startsWith("ubuntu") }
        vm.open(dev.mhdibrahimcn.torust.AddRequest(text = FakeTorustRepository.magnetOf(existing.id, existing.name)))
        advanceUntilIdle()
        assertNotNull(vm.state.value.duplicate)
        assertFalse(vm.state.value.canSubmit)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class SettingsViewModelTest : VmTest() {
    @Test
    fun engineSettingsPersistAcrossRepositories() = test {
        val engine = EngineSettings(repo, repoScope)
        val vm = SettingsViewModel(repo, engine, prefs)
        advanceUntilIdle()
        assertTrue(vm.state.value.engine!!.wifiOnly)
        vm.setWifiOnly(false)
        vm.setMaxDownloads(5)
        vm.setSeedOnlyWhileCharging(true)
        advanceUntilIdle()
        assertFalse(vm.state.value.engine!!.wifiOnly)
        val reopened = FakeTorustRepository(repoScope, store, simulate = false)
        assertEquals(5, reopened.settings().maxDownloads)
        assertFalse(reopened.settings().wifiOnly)
        assertTrue(vm.state.value.ui.seedOnlyWhileCharging)
    }

    @Test
    fun directDownloadSettingsClampAndPersist() = test {
        val engine = EngineSettings(repo, repoScope)
        val vm = SettingsViewModel(repo, engine, prefs)
        advanceUntilIdle()
        assertEquals(16, vm.state.value.engine!!.httpConnections)
        assertEquals(0L, vm.state.value.engine!!.httpSpeedLimit)
        vm.setHttpConnections(99)
        advanceUntilIdle()
        assertEquals(32, vm.state.value.engine!!.httpConnections)
        vm.setHttpConnections(0)
        vm.setHttpSpeedLimit(10L * 1024 * 1024)
        advanceUntilIdle()
        val reopened = FakeTorustRepository(repoScope, store, simulate = false)
        assertEquals(1, reopened.settings().httpConnections)
        assertEquals(10L * 1024 * 1024, reopened.settings().httpSpeedLimit)
    }

    @Test
    fun sourceToggleHidesChipInSearch() = test {
        val engine = EngineSettings(repo, repoScope)
        val vm = SettingsViewModel(repo, engine, prefs)
        val search = SearchViewModel(repo, prefs)
        advanceUntilIdle()
        vm.toggleSource("custom:games")
        advanceUntilIdle()
        assertTrue(search.state.value.sources.none { it.id == "custom:games" })
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class TransferRulesTest : VmTest() {
    @Test
    fun wifiOnlyPausesOnMeteredAndResumesAfter() = test {
        val conditions = FixedDeviceConditions(metered = false)
        val engine = EngineSettings(repo, repoScope)
        val rules = TransferRules(repo, engine, prefs, conditions, repoScope)
        rules.start()
        advanceUntilIdle()
        assertNull(rules.reason.value)
        conditions.metered.value = true
        advanceUntilIdle()
        assertEquals(RuleReason.METERED, rules.reason.value)
        assertTrue(repo.downloads.value.none { it.status == DownloadStatus.DOWNLOADING })
        conditions.metered.value = false
        advanceUntilIdle()
        assertNull(rules.reason.value)
        assertEquals(3, repo.downloads.value.count { it.status == DownloadStatus.DOWNLOADING })
        // still paused by the user
        assertEquals(DownloadStatus.PAUSED, repo.downloads.value.first { it.name.startsWith("Night") }.status)
    }

    @Test
    fun resumeAnywayOverridesUntilRuleClears() = test {
        val conditions = FixedDeviceConditions(metered = true)
        val engine = EngineSettings(repo, repoScope)
        val rules = TransferRules(repo, engine, prefs, conditions, repoScope)
        rules.start()
        advanceUntilIdle()
        assertEquals(RuleReason.METERED, rules.reason.value)
        rules.resumeAnyway()
        advanceUntilIdle()
        assertNull(rules.reason.value)
        assertTrue(repo.downloads.value.any { it.status == DownloadStatus.DOWNLOADING })
    }

    @Test
    fun ruleHoldsSurviveAProcessRestart() = test {
        val conditions = FixedDeviceConditions(metered = true)
        val firstRun = CoroutineScope(SupervisorJob() + dispatcher)
        TransferRules(repo, EngineSettings(repo, firstRun), prefs, conditions, firstRun).start()
        advanceUntilIdle()
        val held = repo.downloads.value.filter { it.status == DownloadStatus.PAUSED }.map { it.id }.toSet()
        assertTrue(held.size >= 3)
        firstRun.cancel() // process killed: in-memory state is gone, the engine keeps PAUSED
        // Relaunch on Wi-Fi: a fresh TransferRules must resume what the rule paused, not the user's pause.
        conditions.metered.value = false
        val rules = TransferRules(repo, EngineSettings(repo, repoScope), prefs, conditions, repoScope)
        assertTrue(repo.downloads.value.filter { it.status == DownloadStatus.PAUSED }.all { rules.isHeldByRule(it.id) || it.name.startsWith("Night") })
        rules.start()
        advanceUntilIdle()
        assertEquals(3, repo.downloads.value.count { it.status == DownloadStatus.DOWNLOADING })
        assertEquals(DownloadStatus.PAUSED, repo.downloads.value.first { it.name.startsWith("Night") }.status)
        assertTrue(prefs.idSet(TransferRules.KEY_HELD).isEmpty())
    }

    @Test
    fun wifiOnlyHoldsDirectDownloadsToo() = test {
        val conditions = FixedDeviceConditions(metered = false)
        val rules = TransferRules(repo, EngineSettings(repo, repoScope), prefs, conditions, repoScope)
        rules.start()
        advanceUntilIdle()
        val link = repo.downloads.value.first { it.isLink }
        assertEquals(DownloadStatus.DOWNLOADING, link.status)
        conditions.metered.value = true
        advanceUntilIdle()
        assertEquals(DownloadStatus.PAUSED, repo.downloads.value.first { it.id == link.id }.status)
        assertTrue(rules.isHeldByRule(link.id))
        assertTrue(prefs.idSet(TransferRules.KEY_HELD).contains(link.id))
        conditions.metered.value = false
        advanceUntilIdle()
        assertEquals(DownloadStatus.DOWNLOADING, repo.downloads.value.first { it.id == link.id }.status)
    }

    @Test
    fun lowBatteryPauses() = test {
        val conditions = FixedDeviceConditions(battery = 12, charging = false)
        val rules = TransferRules(repo, EngineSettings(repo, repoScope), prefs, conditions, repoScope)
        rules.start()
        advanceUntilIdle()
        assertEquals(RuleReason.BATTERY, rules.reason.value)
        conditions.charging.value = true
        advanceUntilIdle()
        assertNull(rules.reason.value)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class EngineSettingsFailureTest : VmTest() {
    @Test
    fun failedSaveKeepsOldValueAndReportsIt() = test {
        val failing = object : TorustRepository by repo {
            override suspend fun updateSettings(s: Settings) = throw IllegalStateException("config.json: read-only")
        }
        val engine = EngineSettings(failing, repoScope)
        val vm = SettingsViewModel(failing, engine, prefs)
        val errors = mutableListOf<String>()
        val job = launch { vm.errors.collect { errors += it } }
        advanceUntilIdle()
        val before = engine.state.value!!.wifiOnly
        vm.setWifiOnly(!before)
        advanceUntilIdle()
        assertEquals(before, engine.state.value!!.wifiOnly)
        assertTrue(errors.single().contains("read-only"))
        job.cancel()
    }
}

@Suppress("unused")
private suspend fun <T> kotlinx.coroutines.flow.Flow<T>.firstValue() = first()
