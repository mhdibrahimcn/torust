package dev.mhdibrahimcn.torust

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.core.content.ContextCompat
import androidx.lifecycle.lifecycleScope
import dev.mhdibrahimcn.torust.data.InputParser
import dev.mhdibrahimcn.torust.ui.TorustAppUi
import dev.mhdibrahimcn.torust.ui.add.readTorrentUri
import dev.mhdibrahimcn.torust.ui.theme.TorustTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class MainActivity : ComponentActivity() {
    private val notificationPermission =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { /* the service checks before notifying */ }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT),
        )
        super.onCreate(savedInstanceState)
        val c = container
        setContent {
            TorustTheme {
                // Test tags double as resource ids so adb/uiautomator can find nodes.
                Box(Modifier.fillMaxSize().semantics { testTagsAsResourceId = true }) { TorustAppUi(c) }
            }
        }
        if (savedInstanceState == null) handleIntent(intent)
        askForNotifications()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIntent(intent)
    }

    private fun askForNotifications() {
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
    }

    /**
     * magnet: links, .torrent files (content://) and text shared from a browser open the Add sheet.
     * There is deliberately no VIEW filter for http(s): the browser keeps its links; a link reaches
     * us only when the user shares it (ACTION_SEND text/plain).
     */
    private fun handleIntent(intent: Intent?) {
        intent ?: return
        // Reopened from Recents: Android re-delivers the task's original VIEW/SEND intent. Ignore it.
        if (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
        if (intent.action != Intent.ACTION_VIEW && intent.action != Intent.ACTION_SEND) return
        // Consume it so a recreation (process death, locale change) doesn't add it again.
        setIntent(Intent(this, MainActivity::class.java).setAction(Intent.ACTION_MAIN))
        val requests = container.addRequests
        when (intent.action) {
            Intent.ACTION_VIEW -> {
                val data = intent.data ?: return
                when (data.scheme?.lowercase()) {
                    "magnet" -> requests.value = AddRequest(text = data.toString())
                    "http", "https" -> requests.value = AddRequest(text = data.toString())
                    "content", "file" -> lifecycleScope.launch {
                        val (name, bytes) = withContext(Dispatchers.IO) { readTorrentUri(this@MainActivity, data) }
                        if (bytes != null) {
                            requests.value = AddRequest(torrentName = name ?: data.lastPathSegment, torrentBytes = bytes)
                        } else {
                            container.notices.tryEmit("Couldn't open ${name ?: "that file"}. Not readable, or over 10 MB.")
                        }
                    }
                }
            }
            Intent.ACTION_SEND -> {
                val text = intent.getStringExtra(Intent.EXTRA_TEXT) ?: return
                // An http(s) link shared from Chrome & co. opens the Add sheet as a direct download.
                requests.value = AddRequest(text = InputParser.extractLink(text) ?: text.trim(), origin = LinkOrigin.SHARED)
            }
        }
    }
}
