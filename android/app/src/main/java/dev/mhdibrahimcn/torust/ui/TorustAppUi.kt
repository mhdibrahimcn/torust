package dev.mhdibrahimcn.torust.ui

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import androidx.lifecycle.createSavedStateHandle
import android.widget.Toast
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.NavigationRailItemDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.NavGraph.Companion.findStartDestination
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import dev.mhdibrahimcn.torust.AddRequest
import dev.mhdibrahimcn.torust.AddResult
import dev.mhdibrahimcn.torust.AppContainer
import dev.mhdibrahimcn.torust.DownloadStatus
import dev.mhdibrahimcn.torust.data.InputKind
import dev.mhdibrahimcn.torust.data.InputParser
import dev.mhdibrahimcn.torust.service.Exporter
import dev.mhdibrahimcn.torust.ui.add.AddOutcome
import dev.mhdibrahimcn.torust.ui.add.AddSheetContent
import dev.mhdibrahimcn.torust.ui.add.AddViewModel
import dev.mhdibrahimcn.torust.ui.detail.DetailActions
import dev.mhdibrahimcn.torust.ui.detail.DetailItem
import dev.mhdibrahimcn.torust.ui.detail.DetailSheetContent
import dev.mhdibrahimcn.torust.ui.downloads.DownloadsScreen
import dev.mhdibrahimcn.torust.ui.downloads.DownloadsViewModel
import dev.mhdibrahimcn.torust.ui.downloads.SeedingScreen
import dev.mhdibrahimcn.torust.ui.downloads.SeedingViewModel
import dev.mhdibrahimcn.torust.ui.icons.Lucide
import dev.mhdibrahimcn.torust.ui.search.SearchMessage
import dev.mhdibrahimcn.torust.ui.search.SearchScreen
import dev.mhdibrahimcn.torust.ui.search.SearchViewModel
import dev.mhdibrahimcn.torust.ui.settings.HistoryScreen
import dev.mhdibrahimcn.torust.ui.settings.HistoryViewModel
import dev.mhdibrahimcn.torust.ui.settings.SettingsScreen
import dev.mhdibrahimcn.torust.ui.settings.SettingsViewModel
import dev.mhdibrahimcn.torust.ui.theme.TColors
import dev.mhdibrahimcn.torust.ui.theme.TShapes
import dev.mhdibrahimcn.torust.ui.theme.TType
import kotlinx.coroutines.launch
import java.io.File

enum class Tab(val route: String, val label: String, val icon: ImageVector) {
    SEARCH("search", "Search", Lucide.Search),
    DOWNLOADS("downloads", "Downloads", Lucide.DownloadLine),
    SEEDING("seeding", "Seeding", Lucide.UploadLine),
    HISTORY("history", "History", Lucide.History),
}

private const val SETTINGS = "settings"

@Composable
fun TorustAppUi(container: AppContainer, startTab: Tab = Tab.SEARCH) {
    val nav = rememberNavController()
    val entry by nav.currentBackStackEntryAsState()
    val route = entry?.destination?.route ?: startTab.route
    val snackbar = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val clipboard = LocalClipboardManager.current
    val wide = LocalConfiguration.current.screenWidthDp >= 600
    val repo = container.repository

    val downloads by repo.downloads.collectAsStateWithLifecycle()
    val seeds by repo.seeds.collectAsStateWithLifecycle()
    val engine by container.engineSettings.state.collectAsStateWithLifecycle()
    val prefs by container.prefs.state.collectAsStateWithLifecycle()
    val badge = downloads.count { it.status == DownloadStatus.DOWNLOADING || it.status == DownloadStatus.QUEUED }
    var seenSeeds by rememberSaveable { mutableStateOf(seeds.map { it.id }.toSet().joinToString(",")) }
    val newSeeds = seeds.any { it.id !in seenSeeds.split(',') }

    // Saveable: a shared magnet or picked .torrent survives process death / recreation.
    var addRequest by rememberSaveable(stateSaver = AddRequestSaver) { mutableStateOf<AddRequest?>(null) }
    var detailId by rememberSaveable { mutableStateOf<String?>(null) }

    val addVm: AddViewModel = viewModel { AddViewModel(repo, container::freeBytes) }
    val pending by container.addRequests.collectAsStateWithLifecycle()
    LaunchedEffect(pending) {
        val r = pending ?: return@LaunchedEffect
        container.addRequests.value = null
        val kind = InputParser.parse(r.text).kind
        if (prefs.skipAddSheet && r.torrentBytes == null && kind in setOf(InputKind.MAGNET, InputKind.INFO_HASH, InputKind.TORRENT_URL)) {
            snackbar.showSnackbar(
                when (val res = repo.add(r.text)) {
                    is AddResult.Added -> "Added to Downloads"
                    is AddResult.Duplicate -> "Already in Downloads"
                    is AddResult.Invalid -> res.reason
                },
            )
        } else {
            addRequest = r
        }
    }
    LaunchedEffect(Unit) {
        addVm.outcomes.collect { o ->
            when (o) {
                is AddOutcome.Added -> {
                    addRequest = null
                    navigateTab(nav, Tab.DOWNLOADS)
                    snackbar.showSnackbar(if (o.paused) "Added ${o.name}, paused" else "Downloading ${o.name}")
                }
                is AddOutcome.Open -> {
                    addRequest = null
                    detailId = o.id
                }
            }
        }
    }

    LaunchedEffect(Unit) { container.notices.collect { snackbar.showSnackbar(it) } }

    // Export to Downloads. API 26-28 need WRITE_EXTERNAL_STORAGE first.
    var pendingExport by remember { mutableStateOf<Pair<String, String>?>(null) }
    fun runExport(dir: String, name: String) {
        scope.launch {
            val msg = runCatching { Exporter.exportToDownloads(context, dir, name) }
                .fold({ "Exported $name to Downloads/torust" }, { it.message ?: "Export failed" })
            snackbar.showSnackbar(msg)
        }
    }
    val storagePermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        val p = pendingExport
        pendingExport = null
        if (p == null) return@rememberLauncherForActivityResult
        if (granted) runExport(p.first, p.second)
        else scope.launch { snackbar.showSnackbar("Storage permission is needed to export on this Android version") }
    }
    fun export(itemDir: String?, name: String) {
        scope.launch {
            val dir = itemDir ?: container.engineSettings.current().downloadDir
            if (Exporter.needsStoragePermission &&
                ContextCompat.checkSelfPermission(context, Manifest.permission.WRITE_EXTERNAL_STORAGE) != PackageManager.PERMISSION_GRANTED
            ) {
                pendingExport = dir to name
                storagePermission.launch(Manifest.permission.WRITE_EXTERNAL_STORAGE)
            } else {
                runExport(dir, name)
            }
        }
    }

    fun openAdd(text: String?) {
        container.addRequests.value = AddRequest(text = text.orEmpty())
    }

    val navColors = NavigationBarItemDefaults.colors(
        selectedIconColor = TColors.orangeText,
        selectedTextColor = TColors.text1,
        indicatorColor = TColors.orangeContainer,
        unselectedIconColor = TColors.text2,
        unselectedTextColor = TColors.text2,
    )
    val showNav = route != SETTINGS

    Scaffold(
        containerColor = TColors.bg,
        // The phone NavigationBar consumes the bottom inset; the rail layout and Settings have to pad for it.
        contentWindowInsets = if (showNav && !wide) WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal)
        else WindowInsets.safeDrawing,
        snackbarHost = {
            SnackbarHost(snackbar) { data ->
                Snackbar(
                    data,
                    modifier = Modifier.padding(horizontal = 12.dp),
                    shape = RoundedCornerShape(16.dp),
                    containerColor = TColors.inverseSurface,
                    contentColor = TColors.bg,
                    actionColor = TColors.inversePrimary,
                )
            }
        },
        bottomBar = {
            if (showNav && !wide) {
                NavigationBar(containerColor = TColors.navBar, modifier = Modifier.testTag("navBar")) {
                    Tab.entries.forEach { tab ->
                        val on = route == tab.route
                        NavigationBarItem(
                            selected = on,
                            onClick = {
                                if (tab == Tab.SEEDING) seenSeeds = seeds.joinToString(",") { it.id }
                                navigateTab(nav, tab)
                            },
                            icon = { TabIcon(tab, badge, newSeeds && !on) },
                            label = { Text(tab.label, style = TType.labelSmall.copy(fontWeight = if (on) FontWeight.Bold else FontWeight.Medium)) },
                            colors = navColors,
                            modifier = Modifier.testTag("tab:${tab.route}"),
                        )
                    }
                }
            }
        },
    ) { padding ->
        Row(Modifier.fillMaxSize().padding(padding)) {
            if (showNav && wide) {
                NavigationRail(containerColor = TColors.navBar, modifier = Modifier.fillMaxHeight()) {
                    Spacer(Modifier.height(12.dp))
                    Tab.entries.forEach { tab ->
                        val on = route == tab.route
                        NavigationRailItem(
                            selected = on,
                            onClick = { navigateTab(nav, tab) },
                            icon = { TabIcon(tab, badge, false) },
                            label = { Text(tab.label, style = TType.labelSmall) },
                            colors = NavigationRailItemDefaults.colors(
                                selectedIconColor = TColors.orangeText, selectedTextColor = TColors.text1,
                                indicatorColor = TColors.orangeContainer, unselectedIconColor = TColors.text2, unselectedTextColor = TColors.text2,
                            ),
                            modifier = Modifier.testTag("tab:${tab.route}"),
                        )
                    }
                }
            }
            Box(Modifier.weight(1f).fillMaxHeight(), contentAlignment = Alignment.TopCenter) {
                NavHost(nav, startDestination = startTab.route, modifier = Modifier.widthIn(max = 760.dp).fillMaxSize()) {
                    composable(Tab.SEARCH.route) {
                        val vm: SearchViewModel = viewModel { SearchViewModel(repo, container.prefs, createSavedStateHandle(), container::freeBytes) }
                        LaunchedEffect(vm) {
                            vm.messages.collect { m ->
                                when (m) {
                                    is SearchMessage.Added -> snackbar.showSnackbar(
                                        if (m.count == 1) "Added to Downloads" else "${m.count} downloads added",
                                        actionLabel = "View",
                                    ).let { if (it == androidx.compose.material3.SnackbarResult.ActionPerformed) navigateTab(nav, Tab.DOWNLOADS) }
                                    is SearchMessage.Error -> snackbar.showSnackbar(m.text)
                                    is SearchMessage.OpenAdd -> openAdd(m.text)
                                }
                            }
                        }
                        LaunchedEffect(vm) {
                            container.pendingSearch.collect { q ->
                                if (q != null) {
                                    container.pendingSearch.value = null
                                    vm.onQueryChange(q)
                                    vm.submit(q)
                                }
                            }
                        }
                        SearchScreen(vm, onSettings = { nav.navigate(SETTINGS) }, onOpenAdd = ::openAdd)
                    }
                    composable(Tab.DOWNLOADS.route) {
                        val vm: DownloadsViewModel = viewModel {
                            DownloadsViewModel(repo, container.rules.reason, container.rules::resumeAnyway)
                        }
                        DownloadsScreen(
                            vm, snackbar,
                            onSettings = { nav.navigate(SETTINGS) },
                            onAdd = ::openAdd,
                            onOpen = { detailId = it },
                            onSearch = { navigateTab(nav, Tab.SEARCH) },
                            isHeld = container.rules::isHeldByRule,
                        )
                    }
                    composable(Tab.SEEDING.route) {
                        val vm: SeedingViewModel = viewModel { SeedingViewModel(repo, container.prefs, container.rules.reason) }
                        SeedingScreen(vm, snackbar, onSettings = { nav.navigate(SETTINGS) }, onOpen = { detailId = it }, isHeld = container.rules::isHeldByRule)
                    }
                    composable(Tab.HISTORY.route) {
                        val vm: HistoryViewModel = viewModel { HistoryViewModel(repo, container.prefs) }
                        HistoryScreen(
                            vm,
                            onSettings = { nav.navigate(SETTINGS) },
                            onRerun = { q ->
                                navigateTab(nav, Tab.SEARCH)
                                container.pendingSearch.value = q
                            },
                            onOpenFinished = { item -> export(item.dir, item.name) },
                        )
                    }
                    composable(SETTINGS) {
                        val vm: SettingsViewModel = viewModel {
                            SettingsViewModel(repo, container.engineSettings, container.prefs, container::freeBytes)
                        }
                        LaunchedEffect(vm) { vm.errors.collect { snackbar.showSnackbar(it) } }
                        SettingsScreen(vm, onBack = { nav.popBackStack() })
                    }
                }
            }
        }
    }

    // Add sheet
    if (addRequest != null) {
        val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = false)
        LaunchedEffect(addRequest) { addVm.open(addRequest) }
        ModalBottomSheet(
            onDismissRequest = { addRequest = null },
            sheetState = sheet,
            shape = TShapes.sheet,
            containerColor = TColors.surface1,
            scrimColor = TColors.scrim,
            dragHandle = { BottomSheetDefaults.DragHandle(color = TColors.text3, width = 36.dp, height = 4.dp) },
        ) {
            AddSheetContent(addVm, Modifier.testTag("addSheet"))
        }
    }

    // Detail sheet
    val detail: DetailItem? = detailId?.let { id ->
        downloads.firstOrNull { it.id == id }?.let { DetailItem.Download(it) }
            ?: seeds.firstOrNull { it.id == id }?.let { DetailItem.Seed(it, prefs.stopAtRatio) }
    }
    if (detail != null) {
        val sheet = rememberModalBottomSheetState()
        val version by container.sampler.version.collectAsStateWithLifecycle()
        val samples = remember(version, detail.id) { container.sampler.samples(detail.id) }
        val magnet = "magnet:?xt=urn:btih:${detail.id}&dn=${java.net.URLEncoder.encode(detail.name, "UTF-8")}"
        ModalBottomSheet(
            onDismissRequest = { detailId = null },
            sheetState = sheet,
            shape = TShapes.sheet,
            containerColor = TColors.surface1,
            scrimColor = TColors.scrim,
            dragHandle = { BottomSheetDefaults.DragHandle(color = TColors.text3, width = 36.dp, height = 4.dp) },
        ) {
            DetailSheetContent(
                detail, samples, engine?.trackers.orEmpty(),
                DetailActions(
                    togglePause = {
                        scope.launch {
                            when (detail) {
                                is DetailItem.Download -> if (detail.d.status == DownloadStatus.PAUSED) repo.resume(detail.id) else repo.pause(detail.id)
                                is DetailItem.Seed -> if (detail.s.status == dev.mhdibrahimcn.torust.SeedStatus.SEEDING) repo.pause(detail.id) else repo.resume(detail.id)
                            }
                        }
                    },
                    retry = { scope.launch { repo.retry(detail.id) } },
                    remove = { delete ->
                        detailId = null
                        scope.launch {
                            when {
                                detail is DetailItem.Seed && !delete -> repo.stopSeeding(detail.id)
                                detail is DetailItem.Download -> repo.remove(detail.id, detail.d.removeDeletes(delete))
                                else -> repo.remove(detail.id, delete)
                            }
                            snackbar.showSnackbar("Removed ${detail.name}")
                        }
                    },
                    copyMagnet = {
                        clipboard.setText(AnnotatedString(magnet))
                        Toast.makeText(context, "Magnet copied", Toast.LENGTH_SHORT).show()
                    },
                    shareMagnet = {
                        context.startActivity(
                            Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, magnet), "Share magnet"),
                        )
                    },
                    export = {
                        val saved = (detail as? DetailItem.Download)?.d?.http?.savedPath?.let(::File)
                        if (saved != null) {
                            // A direct download: the finished file itself.
                            export(saved.parent, saved.name)
                        } else {
                            val itemDir = when (detail) {
                                is DetailItem.Download -> detail.d.dir
                                is DetailItem.Seed -> detail.s.dir
                            }
                            export(itemDir, detail.name)
                        }
                    },
                    copyLink = {
                        (detail as? DetailItem.Download)?.d?.http?.url?.let {
                            clipboard.setText(AnnotatedString(it))
                            Toast.makeText(context, "Link copied", Toast.LENGTH_SHORT).show()
                        }
                    },
                    open = {
                        val path = (detail as? DetailItem.Download)?.d?.http?.savedPath
                        val msg = if (path == null) "Nothing on disk yet" else Exporter.open(context, File(path))
                        if (msg != null) scope.launch { snackbar.showSnackbar(msg) }
                    },
                ),
            )
        }
    }

}

/** Saves an [AddRequest]; .torrent bytes only when small enough for the saved-state Bundle. */
private val AddRequestSaver = androidx.compose.runtime.saveable.Saver<AddRequest?, Any>(
    save = { r ->
        r?.let { arrayListOf<Any?>(it.text, it.torrentName, it.torrentBytes?.takeIf { b -> b.size <= 256 * 1024 }, it.origin.tag) }
    },
    restore = { v ->
        @Suppress("UNCHECKED_CAST")
        val l = v as List<Any?>
        val bytes = l[2] as ByteArray?
        val text = l[0] as String
        if (bytes == null && text.isEmpty() && l[1] != null) null // large .torrent: can't restore it
        else AddRequest(text = text, torrentName = l[1] as String?, torrentBytes = bytes, origin = dev.mhdibrahimcn.torust.LinkOrigin.of(l.getOrNull(3) as String?))
    },
)

@Composable
private fun TabIcon(tab: Tab, badge: Int, dot: Boolean) {
    BadgedBox(badge = {
        when {
            tab == Tab.DOWNLOADS && badge > 0 -> Badge(containerColor = TColors.orange, contentColor = androidx.compose.ui.graphics.Color.White) {
                Text("$badge", style = TType.badge)
            }
            tab == Tab.SEEDING && dot -> Badge(containerColor = TColors.gold)
        }
    }) {
        Icon(tab.icon, tab.label, modifier = Modifier.size(24.dp))
    }
}

private fun navigateTab(nav: androidx.navigation.NavHostController, tab: Tab) {
    nav.navigate(tab.route) {
        popUpTo(nav.graph.findStartDestination().id) { saveState = true }
        launchSingleTop = true
        restoreState = true
    }
}
